//! Ubuntu: receives one monitor's picture from the PipeWire stream the
//! screen-sharing portal opened. PipeWire runs its own loop on a thread
//! here; each new picture is copied out (as BGRA) for the capture loop.

use pipewire as pw;
use pw::spa;
use pw::spa::param::video::VideoFormat;
use pw::spa::pod::Pod;
use std::io;
use std::os::fd::OwnedFd;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// The latest picture, in BGRA, rows packed (stride = width * 4).
#[derive(Default)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
    /// Counts pictures, so a reader can tell a new one from the last.
    pub seq: u64,
    /// Set when the stream ended or failed.
    pub ended: Option<String>,
}

pub type Shared = Arc<(Mutex<Frame>, Condvar)>;

/// A running stream. Stops when dropped.
pub struct Stream {
    pub frame: Shared,
    stop: Option<pw::channel::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Stream {
    fn drop(&mut self) {
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Data {
    format: spa::param::video::VideoInfoRaw,
    frame: Shared,
}

fn end(frame: &Shared, why: String) {
    let (m, cv) = &**frame;
    m.lock().unwrap().ended = Some(why);
    cv.notify_all();
}

/// Copies one picture into `frame` as BGRA.
fn store(frame: &Shared, format: VideoFormat, w: u32, h: u32, stride: usize, src: &[u8]) {
    let row = w as usize * 4;
    if w == 0 || h == 0 || stride < row || src.len() < stride * (h as usize - 1) + row {
        return;
    }
    let swap = matches!(format, VideoFormat::RGBx | VideoFormat::RGBA);
    let opaque = matches!(format, VideoFormat::BGRx | VideoFormat::RGBx);
    let (m, cv) = &**frame;
    let mut f = m.lock().unwrap();
    f.width = w;
    f.height = h;
    f.bgra.resize(row * h as usize, 0);
    for y in 0..h as usize {
        let s = &src[y * stride..y * stride + row];
        let d = &mut f.bgra[y * row..(y + 1) * row];
        d.copy_from_slice(s);
        if swap || opaque {
            for px in d.chunks_exact_mut(4) {
                if swap {
                    px.swap(0, 2);
                }
                if opaque {
                    px[3] = 255;
                }
            }
        }
    }
    f.seq += 1;
    cv.notify_all();
}

fn format_pod() -> Vec<u8> {
    use spa::param::format::{FormatProperties, MediaSubtype, MediaType};
    let obj = spa::pod::object!(
        spa::utils::SpaTypes::ObjectParamFormat,
        spa::param::ParamType::EnumFormat,
        spa::pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
        spa::pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        spa::pod::property!(
            FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            VideoFormat::BGRx,
            VideoFormat::BGRx,
            VideoFormat::BGRA,
            VideoFormat::RGBx,
            VideoFormat::RGBA
        ),
        spa::pod::property!(
            FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            spa::utils::Rectangle {
                width: 1920,
                height: 1080
            },
            spa::utils::Rectangle {
                width: 1,
                height: 1
            },
            spa::utils::Rectangle {
                width: 8192,
                height: 8192
            }
        ),
        spa::pod::property!(
            FormatProperties::VideoFramerate,
            Choice,
            Range,
            Fraction,
            spa::utils::Fraction { num: 60, denom: 1 },
            spa::utils::Fraction { num: 0, denom: 1 },
            spa::utils::Fraction {
                num: 1000,
                denom: 1
            }
        ),
    );
    spa::pod::serialize::PodSerializer::serialize(
        io::Cursor::new(Vec::new()),
        &spa::pod::Value::Object(obj),
    )
    .map(|(c, _)| c.into_inner())
    .unwrap_or_default()
}

fn run(
    fd: OwnedFd,
    node: u32,
    frame: Shared,
    stop: pw::channel::Receiver<()>,
) -> Result<(), String> {
    fn e(what: &'static str) -> impl Fn(pw::Error) -> String {
        move |err| format!("{what}: {err}")
    }
    let mainloop = pw::main_loop::MainLoop::new(None).map_err(e("PipeWire loop"))?;
    let context = pw::context::Context::new(&mainloop).map_err(e("PipeWire"))?;
    let core = context
        .connect_fd(fd, None)
        .map_err(e("PipeWire connection"))?;
    let stream = pw::stream::Stream::new(
        &core,
        "lan-remote",
        pw::properties::properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
        },
    )
    .map_err(e("PipeWire stream"))?;
    let data = Data {
        format: Default::default(),
        frame: frame.clone(),
    };
    let _listener = stream
        .add_local_listener_with_user_data(data)
        .state_changed(|_, d, old, new| {
            eprintln!("screen stream: {old:?} -> {new:?}");
            if let pw::stream::StreamState::Error(why) = new {
                end(&d.frame, format!("screen stream failed: {why}"));
            }
        })
        .param_changed(|_, d, id, param| {
            let Some(param) = param else { return };
            if id != spa::param::ParamType::Format.as_raw() {
                return;
            }
            if d.format.parse(param).is_ok() {
                let s = d.format.size();
                eprintln!(
                    "screen stream: {:?} {}x{}",
                    d.format.format(),
                    s.width,
                    s.height
                );
            }
        })
        .process(|stream, d| {
            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            let datas = buffer.datas_mut();
            let Some(plane) = datas.first_mut() else {
                return;
            };
            let (size, stride, offset) = {
                let c = plane.chunk();
                (c.size() as usize, c.stride(), c.offset() as usize)
            };
            if size == 0 {
                return; // nothing new in the picture (only the pointer moved, say)
            }
            let s = d.format.size();
            let format = d.format.format();
            let stride = if stride > 0 {
                stride as usize
            } else {
                s.width as usize * 4
            };
            if let Some(bytes) = plane.data() {
                let end_at = (offset + size).min(bytes.len());
                if offset < end_at {
                    store(
                        &d.frame,
                        format,
                        s.width,
                        s.height,
                        stride,
                        &bytes[offset..end_at],
                    );
                }
            }
        })
        .register()
        .map_err(e("PipeWire listener"))?;

    let pod = format_pod();
    let mut params = [Pod::from_bytes(&pod).ok_or("PipeWire format")?];
    stream
        .connect(
            spa::utils::Direction::Input,
            Some(node),
            pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
            &mut params,
        )
        .map_err(e("connecting to the screen stream"))?;

    let ml = mainloop.clone();
    let _stop = stop.attach(mainloop.loop_(), move |()| ml.quit());
    mainloop.run();
    Ok(())
}

impl Stream {
    /// Starts receiving monitor `node` over the portal's PipeWire `fd`.
    pub fn start(fd: OwnedFd, node: u32) -> io::Result<Stream> {
        pw::init();
        let frame: Shared = Arc::default();
        let (stop_tx, stop_rx) = pw::channel::channel();
        let f = frame.clone();
        let thread = std::thread::Builder::new()
            .name("pipewire".into())
            .spawn(move || {
                if let Err(why) = run(fd, node, f.clone(), stop_rx) {
                    end(&f, why);
                } else {
                    end(&f, "screen stream ended".into());
                }
            })?;
        Ok(Stream {
            frame,
            stop: Some(stop_tx),
            thread: Some(thread),
        })
    }

    /// Waits up to `timeout` for a picture newer than `seq`. Ok(false) if
    /// none came (the screen didn't change).
    pub fn wait_newer(&self, seq: u64, timeout: Duration) -> io::Result<bool> {
        let (m, cv) = &*self.frame;
        let f = m.lock().unwrap();
        let (f, _) = cv
            .wait_timeout_while(f, timeout, |f| f.seq <= seq && f.ended.is_none())
            .unwrap();
        if f.seq > seq {
            return Ok(true);
        }
        match &f.ended {
            Some(why) => Err(io::Error::other(why.clone())),
            None => Ok(false),
        }
    }
}
