//! The client window: draws the remote screen and forwards mouse, keyboard and clipboard.

use crate::unlock_panel::{draw_password, Unlock};
use lanr_client::{keys, Connection, Event, Sender};
use lanr_proto::clip::ClipSync;
use lanr_proto::tile::Framebuffer;
use lanr_proto::{Button, ClipFormat, Msg, UnlockOutcome};
use std::io;
use std::net::SocketAddr;
use std::num::NonZeroU32;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, ModifiersState, NamedKey, PhysicalKey};
use winit::window::{CustomCursor, Fullscreen, Window, WindowId};

enum UserEvent {
    Redraw,
    /// Shortly after the window opens: make sure it is in front (Mac).
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    BringToFront,
    Clipboard(String),
    /// The connection ended; true if the other computer ended it on purpose.
    Closed(String, bool),
    Shortcut(crate::keyhook::Shortcut),
    Displays {
        current: u8,
        count: u8,
    },
    ScreenLocked {
        locked: bool,
        can_unlock: bool,
    },
    UnlockResult(UnlockOutcome),
    /// Someone at the remote moved its pointer (remote pixels).
    RemotePointer(u16, u16),
    Cursor {
        hot_x: u16,
        hot_y: u16,
        width: u16,
        height: u16,
        rgba: Vec<u8>,
    },
}

/// Opens the window and runs until it is closed or the connection drops.
/// Returns an error message to show the user, if any.
pub fn run(conn: Connection, addr: SocketAddr) -> Result<(), String> {
    // Once winit has run on macOS, its run-loop observers stay installed; a
    // modal NSAlert would spin them with no handler and abort the process.
    // From here on, errors go to the Terminal only.
    #[cfg(target_os = "macos")]
    crate::POPUP_ERRORS.store(false, std::sync::atomic::Ordering::SeqCst);
    let (w, h) = {
        let fb = conn.fb.lock().unwrap();
        (fb.width, fb.height)
    };
    eprintln!("Connected. Remote screen is {w}x{h}. Ctrl+Alt+Enter toggles full screen.");

    let mut builder = EventLoop::<UserEvent>::with_user_event();
    #[cfg(target_os = "macos")]
    {
        // No app menu, so Cmd+Q, Cmd+H, Cmd+W... go to the remote machine.
        use winit::platform::macos::EventLoopBuilderExtMacOS;
        builder.with_default_menu(false);
    }
    let event_loop = builder.build().map_err(|e| e.to_string())?;
    let proxy = event_loop.create_proxy();
    let ui_proxy = proxy.clone();
    let pending = Arc::new(AtomicBool::new(false));
    let sender = conn.sender.clone();
    let fb = conn.fb.clone();

    // Network thread: applies frames to the shared framebuffer, then pokes the UI.
    {
        let pending = pending.clone();
        let mut conn = conn;
        std::thread::spawn(move || loop {
            match conn.next_event() {
                Ok(Event::Redraw) => {
                    if !pending.swap(true, Ordering::AcqRel) {
                        let _ = proxy.send_event(UserEvent::Redraw);
                    }
                }
                Ok(Event::Clipboard(t)) => {
                    let _ = proxy.send_event(UserEvent::Clipboard(t));
                }
                Ok(Event::Pong(_)) => {}
                Ok(Event::ScreenLocked { locked, can_unlock }) => {
                    let _ = proxy.send_event(UserEvent::ScreenLocked { locked, can_unlock });
                }
                Ok(Event::UnlockResult(r)) => {
                    let _ = proxy.send_event(UserEvent::UnlockResult(r));
                }
                Ok(Event::PointerPos(x, y)) => {
                    let _ = proxy.send_event(UserEvent::RemotePointer(x, y));
                }
                Ok(Event::Displays { current, list }) => {
                    let _ = proxy.send_event(UserEvent::Displays {
                        current,
                        count: list.len().min(255) as u8,
                    });
                }
                Ok(Event::Cursor {
                    hot_x,
                    hot_y,
                    width,
                    height,
                    rgba,
                }) => {
                    let _ = proxy.send_event(UserEvent::Cursor {
                        hot_x,
                        hot_y,
                        width,
                        height,
                        rgba,
                    });
                }
                Err(e) => {
                    // A clean close means the other computer ended the
                    // session (its Disconnect or Stop sharing): not an error.
                    let ended = e.kind() == io::ErrorKind::UnexpectedEof;
                    let msg = if ended {
                        "The other computer ended the session.".into()
                    } else {
                        format!("Connection lost: {e}")
                    };
                    let _ = proxy.send_event(UserEvent::Closed(msg, ended));
                    return;
                }
            }
        });
    }

    let mut app = App {
        proxy: ui_proxy,
        hooked: false,
        focused: false,
        occluded: false,
        title: match window_name(addr) {
            Some(n) => format!("lan-remote: {n} ({addr})"),
            None => format!("lan-remote: {addr}"),
        },
        sender,
        fb,
        pending,
        window: None,
        surface: None,
        view: View::default(),
        back: Vec::new(),
        back_size: (0, 0),
        pressed_keys: Vec::new(),
        pressed_buttons: Vec::new(),
        mods: ModifiersState::empty(),
        last_pointer: None,
        wheel_acc: (0.0, 0.0),
        clip: ClipSync::new(),
        exit_msg: None,
        display: (0, 1),
        cursor: None,
        cursor_scale: 0.0,
        remote_locked: false,
        unlock: Unlock::default(),
        remote_pointer: None,
    };
    event_loop.run_app(&mut app).map_err(|e| e.to_string())?;
    let exit_msg = app.exit_msg.take();
    // Close the viewer window before any note. Left open, its last frame
    // stays frozen on screen, and on Windows its unanswered repaints kept
    // the note box from ever showing: a white window that wouldn't close.
    drop(app);
    match exit_msg {
        Some((msg, true)) => {
            eprintln!("{msg}");
            // A note, not an error (Windows only: on the Mac no alert may
            // run after winit, see above).
            #[cfg(any(windows, target_os = "linux"))]
            if crate::POPUP_ERRORS.load(Ordering::SeqCst) {
                crate::connect::show_info(&msg);
            }
            Ok(())
        }
        Some((msg, false)) => Err(msg),
        None => Ok(()),
    }
}

/// Where the remote image sits inside the window.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
struct View {
    ox: u32,
    oy: u32,
    dw: u32,
    dh: u32,
    fw: u32,
    fh: u32,
}

impl View {
    fn compute(ww: u32, wh: u32, fw: u32, fh: u32) -> View {
        // Fit inside the window, never enlarge (keeps text crisp at 1:1).
        let scale = (ww as f64 / fw as f64).min(wh as f64 / fh as f64).min(1.0);
        let dw = ((fw as f64 * scale).round() as u32).clamp(1, ww);
        let dh = ((fh as f64 * scale).round() as u32).clamp(1, wh);
        View {
            ox: (ww - dw) / 2,
            oy: (wh - dh) / 2,
            dw,
            dh,
            fw,
            fh,
        }
    }

    /// Window pixel → remote pixel, clamped to the remote screen.
    fn to_remote(self, x: f64, y: f64) -> (u16, u16) {
        let rx = ((x - self.ox as f64) * self.fw as f64 / self.dw as f64)
            .clamp(0.0, (self.fw - 1) as f64);
        let ry = ((y - self.oy as f64) * self.fh as f64 / self.dh as f64)
            .clamp(0.0, (self.fh - 1) as f64);
        (rx as u16, ry as u16)
    }
}

/// Draws the remote pointer shape `c` at remote position `p` (its hot spot
/// there), scaled like the picture.
fn draw_pointer(buf: &mut [u32], ww: usize, wh: usize, v: &View, p: (u16, u16), c: &RemoteCursor) {
    if c.width == 0 || v.fw == 0 || v.fh == 0 {
        return; // hidden pointer
    }
    let s = v.dw as f64 / v.fw as f64;
    let left = v.ox as f64 + (p.0 as f64 - c.hot_x as f64) * s;
    let top = v.oy as f64 + (p.1 as f64 - c.hot_y as f64) * s;
    let (dw, dh) = (
        (c.width as f64 * s).ceil() as usize,
        (c.height as f64 * s).ceil() as usize,
    );
    for dy in 0..dh {
        let y = top as i64 + dy as i64;
        if y < 0 || y >= wh as i64 {
            continue;
        }
        let sy = ((dy as f64 / s) as usize).min(c.height as usize - 1);
        for dx in 0..dw {
            let x = left as i64 + dx as i64;
            if x < 0 || x >= ww as i64 {
                continue;
            }
            let sx = ((dx as f64 / s) as usize).min(c.width as usize - 1);
            let i = (sy * c.width as usize + sx) * 4;
            let (r, g, b, a) = (
                c.rgba[i] as u32,
                c.rgba[i + 1] as u32,
                c.rgba[i + 2] as u32,
                c.rgba[i + 3] as u32,
            );
            if a == 0 {
                continue;
            }
            let d = &mut buf[y as usize * ww + x as usize];
            let mix = |src: u32, dst: u32| (src * a + dst * (255 - a)) / 255;
            *d = (mix(r, (*d >> 16) & 0xff) << 16)
                | (mix(g, (*d >> 8) & 0xff) << 8)
                | mix(b, *d & 0xff);
        }
    }
}

/// Shows the window (never minimized), in front, with the keyboard focus.
fn bring_to_front(window: &Window) {
    if window.is_minimized() == Some(true) {
        window.set_minimized(false);
    }
    window.set_visible(true);
    #[cfg(target_os = "macos")]
    unsafe {
        use objc2::{class, msg_send, runtime::AnyObject};
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![app, activateIgnoringOtherApps: true];
    }
    window.focus_window();
}

struct App {
    title: String,
    sender: Sender,
    fb: Arc<Mutex<Framebuffer>>,
    pending: Arc<AtomicBool>,
    window: Option<Rc<Window>>,
    surface: Option<softbuffer::Surface<Rc<Window>, Rc<Window>>>,
    view: View,
    /// Window-sized copy of what is on screen, updated incrementally.
    back: Vec<u32>,
    back_size: (u32, u32),
    pressed_keys: Vec<u16>,
    pressed_buttons: Vec<Button>,
    mods: ModifiersState,
    last_pointer: Option<(u16, u16)>,
    wheel_acc: (f64, f64),
    clip: ClipSync,
    /// Why the connection ended, and whether the other side ended it.
    exit_msg: Option<(String, bool)>,
    proxy: winit::event_loop::EventLoopProxy<UserEvent>,
    /// True when the system-wide key hook delivers keys (see `keyhook`).
    hooked: bool,
    /// (shown monitor, number of remote monitors).
    display: (u8, u8),
    /// The remote pointer as received, and the scale it was last shown at.
    cursor: Option<RemoteCursor>,
    cursor_scale: f64,
    /// The window has the keyboard focus, and is not hidden or minimized
    /// (`occluded`). Mouse and keys reach the remote only while both hold.
    focused: bool,
    occluded: bool,
    /// The remote screen is locked; typing won't reach it.
    remote_locked: bool,
    /// Typing the password of a locked remote Mac (see `Unlock`).
    unlock: Unlock,
    /// Where someone at the remote moved its pointer; drawn there until the
    /// local mouse moves again.
    remote_pointer: Option<(u16, u16)>,
}

struct RemoteCursor {
    hot_x: u16,
    hot_y: u16,
    width: u16,
    height: u16,
    rgba: Vec<u8>,
}

impl App {
    fn send(&self, m: Msg) {
        // A failed send means the connection is gone; the network thread reports it.
        let _ = self.sender.send(&m);
    }

    /// Lets go of everything we pressed, so nothing sticks on the server.
    /// Whether the person can see this window and is using it. Input is
    /// sent to the remote only then, never from a hidden window.
    fn input_allowed(&self) -> bool {
        self.focused && !self.occluded
    }

    /// Typing the password of the locked remote Mac: keys stay here until
    /// Return sends it.
    fn typing_password(&self) -> bool {
        self.remote_locked && self.unlock.can
    }

    fn password_key(&mut self, key: &Key, text: Option<&str>) {
        if self.unlock.busy {
            return;
        }
        match key {
            Key::Named(NamedKey::Enter) => {
                if self.unlock.typed.is_empty() {
                    return;
                }
                let password = std::mem::take(&mut self.unlock.typed);
                self.unlock.busy = true;
                self.unlock.result = None;
                self.send(Msg::Unlock { password });
            }
            Key::Named(NamedKey::Backspace) => {
                self.unlock.typed.pop();
            }
            Key::Named(NamedKey::Escape) => self.unlock.typed.clear(),
            _ => {
                if let Some(t) = text {
                    self.unlock
                        .typed
                        .extend(t.chars().filter(|c| !c.is_control()));
                }
            }
        }
        self.update_title();
        self.redraw();
    }

    fn redraw(&self) {
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    fn update_input(&mut self) {
        let ok = self.input_allowed();
        // While a password is typed for a locked remote, keys come to the
        // window (as text) instead of going to the remote through the hook.
        crate::keyhook::set_focused(ok && self.hooked && !self.typing_password());
        if !ok {
            self.release_all();
        }
    }

    fn release_all(&mut self) {
        crate::keyhook::release_all();
        for k in std::mem::take(&mut self.pressed_keys) {
            self.send(Msg::Key {
                hid_usage: k,
                down: false,
            });
        }
        for b in std::mem::take(&mut self.pressed_buttons) {
            self.send(Msg::PointerButton {
                button: b,
                down: false,
            });
        }
    }

    fn draw(&mut self) {
        let (Some(window), Some(surface)) = (self.window.as_ref(), self.surface.as_mut()) else {
            return;
        };
        let size = window.inner_size();
        let (Some(nw), Some(nh)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
        else {
            return;
        };
        let (ww, wh) = (nw.get(), nh.get());
        let mut fb = self.fb.lock().unwrap();
        let (fw, fh) = (fb.width as u32, fb.height as u32);
        let v = View::compute(ww, wh, fw, fh);
        let dirty = fb.take_dirty();

        // Keep our own window-sized image and only re-render what changed;
        // a full 4K rescale every frame is what made weaker Macs struggle.
        let full = self.back_size != (ww, wh) || self.view != v || self.back.is_empty();
        if full {
            self.back = vec![0; ww as usize * wh as usize];
            self.back_size = (ww, wh);
            render(
                &mut self.back,
                ww as usize,
                &fb,
                &v,
                (0, 0, fw as usize, fh as usize),
            );
        } else if let Some(d) = dirty {
            render(&mut self.back, ww as usize, &fb, &v, d);
        }
        // With nothing new, this redraw came from the OS (e.g. un-minimise);
        // re-present the image we already have.
        drop(fb);
        self.view = v;

        if surface.resize(nw, nh).is_err() {
            return;
        }
        let Ok(mut buf) = surface.buffer_mut() else {
            return;
        };
        buf.copy_from_slice(&self.back);
        if let (Some(p), Some(c)) = (self.remote_pointer, &self.cursor) {
            draw_pointer(&mut buf, ww as usize, wh as usize, &v, p, c);
        }
        if self.remote_locked && self.unlock.can {
            draw_password(&mut buf, ww as usize, wh as usize, &self.unlock);
        }
        window.pre_present_notify();
        let _ = buf.present();
    }

    fn toggle_fullscreen(&self) {
        if let Some(w) = &self.window {
            let fs = if w.fullscreen().is_some() {
                None
            } else {
                Some(Fullscreen::Borderless(None))
            };
            w.set_fullscreen(fs);
        }
    }

    fn update_title(&self) {
        if let Some(w) = &self.window {
            let fb = self.fb.lock().unwrap();
            let (cur, n) = self.display;
            let mon = if n > 1 {
                format!(
                    ", monitor {} of {n}, Ctrl+Alt+Left/Right to switch",
                    cur + 1
                )
            } else {
                String::new()
            };
            let lock = if !self.remote_locked {
                String::new()
            } else if self.unlock.can {
                format!(" | {}", self.unlock.prompt())
            } else {
                " | REMOTE COMPUTER IS LOCKED: unlock it at that computer".into()
            };
            w.set_title(&format!(
                "{} ({}x{}{mon}){lock}",
                self.title, fb.width, fb.height
            ));
        }
    }

    /// Shows the remote pointer at the same scale as the remote screen, so a
    /// 4K server's large pointer doesn't look huge in a smaller window.
    fn apply_cursor(&mut self, el: &ActiveEventLoop) {
        let (Some(w), Some(c)) = (&self.window, &self.cursor) else {
            return;
        };
        if c.width == 0 {
            w.set_cursor_visible(false);
            self.cursor_scale = -1.0;
            return;
        }
        let view = if self.view.fw > 0 {
            self.view.dw as f64 / self.view.fw as f64
        } else {
            1.0
        };
        // winit sizes macOS cursors in points, Windows cursors in pixels.
        let os = if cfg!(target_os = "macos") {
            w.scale_factor()
        } else {
            1.0
        };
        let scale = (view / os).min(1.0);
        if (scale - self.cursor_scale).abs() < 0.02 {
            return;
        }
        self.cursor_scale = scale;
        let (img, nw, nh) = scale_rgba(&c.rgba, c.width as usize, c.height as usize, scale);
        let hx = ((c.hot_x as f64 * scale) as u16).min(nw - 1);
        let hy = ((c.hot_y as f64 * scale) as u16).min(nh - 1);
        match CustomCursor::from_rgba(img, nw, nh, hx, hy) {
            Ok(src) => {
                w.set_cursor(el.create_custom_cursor(src));
                w.set_cursor_visible(true);
            }
            Err(e) => eprintln!("ignoring remote cursor: {e}"),
        }
    }

    fn on_shortcut(&mut self, sc: crate::keyhook::Shortcut) {
        use crate::keyhook::Shortcut;
        let (cur, n) = self.display;
        match sc {
            Shortcut::Fullscreen => self.toggle_fullscreen(),
            Shortcut::NextDisplay if n > 1 => self.send(Msg::SelectDisplay {
                index: (cur + 1) % n,
            }),
            Shortcut::PrevDisplay if n > 1 => self.send(Msg::SelectDisplay {
                index: (cur + n - 1) % n,
            }),
            _ => {}
        }
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let (rw, rh) = {
            let fb = self.fb.lock().unwrap();
            (fb.width as u32, fb.height as u32)
        };
        let mut attrs = Window::default_attributes()
            .with_title(&self.title)
            .with_inner_size(PhysicalSize::new(rw, rh));
        // The app's icon (resource 1, embedded by build.rs).
        #[cfg(windows)]
        {
            use winit::platform::windows::IconExtWindows;
            if let Ok(icon) = winit::window::Icon::from_resource(1, None) {
                attrs = attrs.with_window_icon(Some(icon));
            }
        }
        // Linux: ties the window to lan-remote.desktop (its icon and name in
        // the dock), on Wayland and X11.
        #[cfg(target_os = "linux")]
        {
            use winit::platform::wayland::WindowAttributesExtWayland;
            use winit::platform::x11::WindowAttributesExtX11;
            attrs = WindowAttributesExtWayland::with_name(attrs, "lan-remote", "lan-remote");
            attrs = WindowAttributesExtX11::with_name(attrs, "lan-remote", "lan-remote");
        }
        if let Some(m) = el.primary_monitor() {
            let s = m.size();
            if rw + 40 > s.width || rh + 100 > s.height {
                attrs = attrs
                    .with_inner_size(PhysicalSize::new(s.width * 3 / 4, s.height * 3 / 4))
                    .with_maximized(true);
            }
        }
        let window = Rc::new(
            el.create_window(attrs)
                .unwrap_or_else(|e| fatal(&format!("cannot open window: {e}"))),
        );
        // Started from Finder, the window can open behind other apps or
        // minimized: bring it to the front now, and again once the app has
        // settled (macOS can ignore the first try while it is launching).
        bring_to_front(&window);
        #[cfg(target_os = "macos")]
        {
            let proxy = self.proxy.clone();
            std::thread::spawn(move || {
                for ms in [300, 1000] {
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                    let _ = proxy.send_event(UserEvent::BringToFront);
                }
            });
        }
        let context = softbuffer::Context::new(window.clone())
            .unwrap_or_else(|e| fatal(&format!("cannot draw: {e}")));
        let surface = softbuffer::Surface::new(&context, window.clone())
            .unwrap_or_else(|e| fatal(&format!("cannot draw: {e}")));
        let proxy = self.proxy.clone();
        self.hooked = crate::keyhook::install(
            &window,
            self.sender.clone(),
            Box::new(move |sc| {
                let _ = proxy.send_event(UserEvent::Shortcut(sc));
            }),
        );
        if self.hooked {
            eprintln!("System shortcuts (Alt+Tab, Win/Cmd keys) go to the remote while this window is focused.");
        } else {
            eprintln!(
                "Note: system shortcuts stay on this computer (keyboard capture unavailable{}).",
                if cfg!(target_os = "macos") {
                    "; allow Accessibility for the app running the client"
                } else {
                    ""
                }
            );
        }
        self.window = Some(window);
        self.surface = Some(surface);
        self.update_title();
    }

    fn user_event(&mut self, el: &ActiveEventLoop, ev: UserEvent) {
        match ev {
            UserEvent::Redraw => {
                self.pending.store(false, Ordering::Release);
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
            }
            UserEvent::BringToFront => {
                if let Some(w) = &self.window {
                    bring_to_front(w);
                }
            }
            UserEvent::Clipboard(text) => self.clip.set(&text),
            UserEvent::Closed(msg, ended) => {
                self.exit_msg = Some((msg, ended));
                el.exit();
            }
            UserEvent::Shortcut(sc) => self.on_shortcut(sc),
            UserEvent::RemotePointer(x, y) => {
                self.remote_pointer = Some((x, y));
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
            }
            UserEvent::ScreenLocked { locked, can_unlock } => {
                self.remote_locked = locked;
                self.unlock = Unlock {
                    can: locked && can_unlock,
                    ..Unlock::default()
                };
                self.update_input();
                self.update_title();
                self.redraw();
            }
            UserEvent::UnlockResult(r) => {
                self.unlock.busy = false;
                self.unlock.result = Some(r);
                self.update_title();
                self.redraw();
            }
            UserEvent::Displays { current, count } => {
                self.display = (current, count.max(1));
                crate::keyhook::MULTI_DISPLAY.store(count > 1, Ordering::Relaxed);
                self.update_title();
            }
            UserEvent::Cursor {
                hot_x,
                hot_y,
                width,
                height,
                rgba,
            } => {
                self.cursor = Some(RemoteCursor {
                    hot_x,
                    hot_y,
                    width,
                    height,
                    rgba,
                });
                self.cursor_scale = 0.0; // re-apply
                self.apply_cursor(el);
            }
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, ev: WindowEvent) {
        match ev {
            WindowEvent::CloseRequested => {
                self.release_all();
                el.exit();
            }
            WindowEvent::RedrawRequested => {
                let (fw, fh) = (self.view.fw, self.view.fh);
                self.draw();
                if (fw, fh) != (self.view.fw, self.view.fh) {
                    self.update_title();
                }
            }
            WindowEvent::Resized(_) => {
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
            }
            WindowEvent::Focused(f) => {
                self.focused = f;
                self.update_input();
            }
            WindowEvent::Occluded(o) => {
                self.occluded = o;
                self.update_input();
            }
            WindowEvent::CursorMoved { .. }
            | WindowEvent::MouseInput { .. }
            | WindowEvent::MouseWheel { .. }
            | WindowEvent::KeyboardInput { .. }
                if !self.input_allowed() => {}
            WindowEvent::ModifiersChanged(m) => self.mods = m.state(),
            WindowEvent::CursorMoved { position, .. } => {
                if self.view.dw == 0 {
                    return;
                }
                // Our own mouse moved: stop showing where the remote one was.
                if self.remote_pointer.take().is_some() {
                    if let Some(w) = &self.window {
                        w.request_redraw();
                    }
                }
                let p = self.view.to_remote(position.x, position.y);
                if self.last_pointer != Some(p) {
                    self.last_pointer = Some(p);
                    self.send(Msg::PointerMove { x: p.0, y: p.1 });
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let b = match button {
                    MouseButton::Left => Button::Left,
                    MouseButton::Right => Button::Right,
                    MouseButton::Middle => Button::Middle,
                    MouseButton::Back => Button::Back,
                    MouseButton::Forward => Button::Forward,
                    MouseButton::Other(_) => return,
                };
                let down = state == ElementState::Pressed;
                if down {
                    if !self.pressed_buttons.contains(&b) {
                        self.pressed_buttons.push(b);
                    }
                } else {
                    self.pressed_buttons.retain(|&x| x != b);
                }
                self.send(Msg::PointerButton { button: b, down });
            }
            WindowEvent::MouseWheel { delta, .. } => {
                // 120 units = one notch. winit's +x means "scroll left", the wire's +x is right.
                let (x, y) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => (x as f64 * 120.0, y as f64 * 120.0),
                    MouseScrollDelta::PixelDelta(p) => (p.x * 3.0, p.y * 3.0),
                };
                self.wheel_acc.0 += x;
                self.wheel_acc.1 += y;
                let (dx, dy) = (self.wheel_acc.0.trunc(), self.wheel_acc.1.trunc());
                self.wheel_acc.0 -= dx;
                self.wheel_acc.1 -= dy;
                if dx != 0.0 || dy != 0.0 {
                    self.send(Msg::Wheel {
                        dx: (-dx).clamp(-32768.0, 32767.0) as i16,
                        dy: dy.clamp(-32768.0, 32767.0) as i16,
                    });
                }
            }
            // With the hook installed, keys never reach the window; this path
            // is the fallback. While typing the password of a locked remote
            // Mac the hook steps aside, and the keys come here as text.
            WindowEvent::KeyboardInput { .. } if self.hooked && !self.typing_password() => {}
            WindowEvent::KeyboardInput { event, .. } => {
                let PhysicalKey::Code(code) = event.physical_key else {
                    return;
                };
                let down = event.state == ElementState::Pressed;
                let Some(hid) = keys::to_hid(code) else {
                    return;
                };
                if let Some(sc) =
                    crate::keyhook::shortcut(hid, self.mods.control_key(), self.mods.alt_key())
                {
                    if down && !event.repeat {
                        self.on_shortcut(sc);
                    }
                    return;
                }
                if self.typing_password() {
                    if down {
                        self.password_key(&event.logical_key, event.text.as_deref());
                    }
                    return;
                }
                if down {
                    if !self.pressed_keys.contains(&hid) {
                        self.pressed_keys.push(hid);
                    }
                } else if !self.pressed_keys.contains(&hid) {
                    return; // never sent the press (e.g. it was our fullscreen shortcut)
                } else {
                    self.pressed_keys.retain(|&k| k != hid);
                }
                // Auto-repeat arrives as repeated presses; forward them so held keys repeat remotely.
                self.send(Msg::Key {
                    hid_usage: hid,
                    down,
                });
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        // The window or remote screen size may have changed the view scale.
        self.apply_cursor(el);
        if let Some(text) = self.clip.poll() {
            self.send(Msg::Clipboard {
                format: ClipFormat::Text,
                data: text.into_bytes(),
            });
        }
        el.set_control_flow(ControlFlow::WaitUntil(
            Instant::now() + Duration::from_millis(250),
        ));
    }
}

fn fatal(msg: &str) -> ! {
    crate::die(msg)
}

/// Box-filters an RGBA image down by `scale` (≤ 1), weighting colour by alpha.
fn scale_rgba(src: &[u8], w: usize, h: usize, scale: f64) -> (Vec<u8>, u16, u16) {
    let nw = ((w as f64 * scale).round() as usize).clamp(8.min(w), w);
    let nh = ((h as f64 * scale).round() as usize).clamp(8.min(h), h);
    if (nw, nh) == (w, h) {
        return (src.to_vec(), w as u16, h as u16);
    }
    let mut out = vec![0u8; nw * nh * 4];
    for y in 0..nh {
        let (y0, y1) = (y * h / nh, ((y + 1) * h).div_ceil(nh).max(y * h / nh + 1));
        for x in 0..nw {
            let (x0, x1) = (x * w / nw, ((x + 1) * w).div_ceil(nw).max(x * w / nw + 1));
            let (mut r, mut g, mut b, mut a, mut n) = (0u32, 0u32, 0u32, 0u32, 0u32);
            for sy in y0..y1.min(h) {
                for sx in x0..x1.min(w) {
                    let p = &src[(sy * w + sx) * 4..][..4];
                    let pa = p[3] as u32;
                    r += p[0] as u32 * pa;
                    g += p[1] as u32 * pa;
                    b += p[2] as u32 * pa;
                    a += pa;
                    n += 1;
                }
            }
            if a == 0 {
                continue; // fully transparent
            }
            let o = &mut out[(y * nw + x) * 4..][..4];
            o[0] = (r / a) as u8;
            o[1] = (g / a) as u8;
            o[2] = (b / a) as u8;
            o[3] = (a / n.max(1)) as u8;
        }
    }
    (out, nw as u16, nh as u16)
}

/// Draws the remote region `d` = (x0, y0, x1, y1) of `fb` into the window image.
fn render(
    back: &mut [u32],
    ww: usize,
    fb: &Framebuffer,
    v: &View,
    d: (usize, usize, usize, usize),
) {
    let (fw, fh) = (fb.width, fb.height);
    let (ox, oy, dw, dh) = (v.ox as usize, v.oy as usize, v.dw as usize, v.dh as usize);
    if dw == fw && dh == fh {
        for y in d.1..d.3 {
            let src = &fb.pixels[y * fw + d.0..y * fw + d.2];
            back[(oy + y) * ww + ox + d.0..][..d.2 - d.0].copy_from_slice(src);
        }
        return;
    }
    // Downscale: each window pixel averages a 2×2 grid of the remote pixels
    // it covers, so small text stays readable instead of the broken strokes
    // nearest-neighbour gives. Taps are precomputed per column; the average
    // is two shifts, which keeps a full 4K frame cheap.
    let wx0 = d.0 * dw / fw;
    let wx1 = ((d.2 * dw).div_ceil(fw)).min(dw);
    let wy0 = d.1 * dh / fh;
    let wy1 = ((d.3 * dh).div_ceil(fh)).min(dh);
    let xt: Vec<(usize, usize)> = (wx0..wx1).map(|x| taps(x, dw, fw)).collect();
    for y in wy0..wy1 {
        let (y0, y1) = taps(y, dh, fh);
        let r0 = &fb.pixels[y0 * fw..][..fw];
        let r1 = &fb.pixels[y1 * fw..][..fw];
        let row = &mut back[(oy + y) * ww + ox + wx0..][..wx1 - wx0];
        for (out, &(a, b)) in row.iter_mut().zip(&xt) {
            let (p, q, r, s) = (r0[a], r0[b], r1[a], r1[b]);
            let rb = (p & 0xFF_00FF) + (q & 0xFF_00FF) + (r & 0xFF_00FF) + (s & 0xFF_00FF);
            let g = (p & 0xFF00) + (q & 0xFF00) + (r & 0xFF00) + (s & 0xFF00);
            *out = ((rb >> 2) & 0xFF_00FF) | ((g >> 2) & 0xFF00);
        }
    }
}

/// The two remote pixels (along one axis) that window pixel `i` samples:
/// a quarter and three quarters of the way through the span it covers.
fn taps(i: usize, dst: usize, src: usize) -> (usize, usize) {
    let s0 = i * src / dst;
    let span = (((i + 1) * src).div_ceil(dst).min(src))
        .saturating_sub(s0)
        .max(1);
    let a = s0 + span / 4;
    let b = (s0 + (3 * span) / 4).min(src - 1);
    (a, b.max(a))
}

/// The name given to this computer in the Connect form, if any.
fn window_name(addr: SocketAddr) -> Option<String> {
    let (ip, full) = (addr.ip().to_string(), addr.to_string());
    crate::connect::recent_servers()
        .into_iter()
        .find(|e| e.address == ip || e.address == full)
        .map(|e| e.name)
        .filter(|n| !n.is_empty())
}
