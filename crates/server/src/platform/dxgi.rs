//! DXGI Desktop Duplication capture: the GPU tells us when the screen changed,
//! and copying the frame is far cheaper than GDI at 4K. Needs no admin rights.

use crate::{Capturer, Screen};
use std::io;
use windows::core::Interface;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::*;

fn err(e: windows::core::Error) -> io::Error {
    io::Error::other(format!("DXGI: {e}"))
}

pub struct DxgiCapturer {
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    output: IDXGIOutput1,
    dup: Option<IDXGIOutputDuplication>,
    staging: Option<ID3D11Texture2D>,
    w: u32,
    h: u32,
    buf: Vec<u8>,
    cursor: super::win_cursor::WinCursor,
}

// D3D11 devices are free-threaded; the capturer is used from one thread at a time.
unsafe impl Send for DxgiCapturer {}

impl DxgiCapturer {
    /// Captures the monitor whose top-left corner is at (x, y) on the desktop.
    pub fn new(x: i32, y: i32) -> io::Result<Self> {
        unsafe {
            // Find the GPU output for that monitor (it may be on any adapter).
            let factory: IDXGIFactory1 = CreateDXGIFactory1().map_err(err)?;
            let mut found = None;
            let mut ai = 0;
            'adapters: while let Ok(adapter) = factory.EnumAdapters1(ai) {
                let mut oi = 0;
                while let Ok(o) = adapter.EnumOutputs(oi) {
                    let d = o.GetDesc().map_err(err)?;
                    if d.DesktopCoordinates.left == x && d.DesktopCoordinates.top == y {
                        found = Some((adapter.clone(), o));
                        break 'adapters;
                    }
                    oi += 1;
                }
                ai += 1;
            }
            let (adapter, output) =
                found.ok_or_else(|| io::Error::other(format!("no GPU output at {x},{y}")))?;
            let output: IDXGIOutput1 = output.cast().map_err(err)?;

            let mut device = None;
            let mut ctx = None;
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut ctx),
            )
            .map_err(err)?;
            let device: ID3D11Device = device.ok_or_else(|| io::Error::other("no D3D11 device"))?;
            let ctx = ctx.ok_or_else(|| io::Error::other("no D3D11 context"))?;
            let mut c = DxgiCapturer {
                device,
                ctx,
                output,
                dup: None,
                staging: None,
                w: 0,
                h: 0,
                buf: Vec::new(),
                cursor: Default::default(),
            };
            c.reopen()?;
            Ok(c)
        }
    }

    fn reopen(&mut self) -> io::Result<()> {
        self.dup = None;
        let dup = unsafe { self.output.DuplicateOutput(&self.device) }.map_err(err)?;
        let desc = unsafe { dup.GetDesc() };
        let (w, h) = (desc.ModeDesc.Width, desc.ModeDesc.Height);
        if (w, h) != (self.w, self.h) {
            self.w = w;
            self.h = h;
            self.staging = None;
            self.buf = vec![0; w as usize * h as usize * 4];
        }
        self.dup = Some(dup);
        Ok(())
    }

    fn screen(&self, changed: bool) -> Screen<'_> {
        Screen {
            width: self.w as u16,
            height: self.h as u16,
            stride: self.w as usize * 4,
            bgra: &self.buf,
            changed,
        }
    }

    /// Returns Ok(true) if a new image was copied into `buf`.
    fn grab(&mut self) -> windows::core::Result<bool> {
        let dup = self.dup.as_ref().expect("duplication open");
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut res: Option<IDXGIResource> = None;
        unsafe {
            if let Err(e) = dup.AcquireNextFrame(0, &mut info, &mut res) {
                if e.code() == DXGI_ERROR_WAIT_TIMEOUT {
                    return Ok(false);
                }
                return Err(e);
            }
            let result = (|| {
                // Only the mouse moved: no new desktop image.
                if info.LastPresentTime == 0 {
                    return Ok(false);
                }
                let Some(res) = res.as_ref() else {
                    return Ok(false);
                };
                let tex: ID3D11Texture2D = res.cast()?;
                if self.staging.is_none() {
                    let mut d = D3D11_TEXTURE2D_DESC::default();
                    tex.GetDesc(&mut d);
                    d.Usage = D3D11_USAGE_STAGING;
                    d.BindFlags = 0;
                    d.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                    d.MiscFlags = 0;
                    d.MipLevels = 1;
                    d.ArraySize = 1;
                    d.SampleDesc.Count = 1;
                    d.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
                    let mut st = None;
                    self.device.CreateTexture2D(&d, None, Some(&mut st))?;
                    self.staging = st;
                }
                let staging = self.staging.as_ref().unwrap();
                self.ctx.CopyResource(staging, &tex);
                let mut m = D3D11_MAPPED_SUBRESOURCE::default();
                self.ctx.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
                let row = self.w as usize * 4;
                let pitch = m.RowPitch as usize;
                let src = m.pData as *const u8;
                for y in 0..self.h as usize {
                    std::ptr::copy_nonoverlapping(
                        src.add(y * pitch),
                        self.buf.as_mut_ptr().add(y * row),
                        row,
                    );
                }
                self.ctx.Unmap(staging, 0);
                Ok(true)
            })();
            let _ = dup.ReleaseFrame();
            result
        }
    }
}

impl Capturer for DxgiCapturer {
    fn cursor(&mut self) -> Option<crate::CursorImage> {
        self.cursor.poll()
    }

    fn capture(&mut self) -> io::Result<Screen<'_>> {
        if super::win_desktop::follow() {
            self.dup = None; // switched to/from the lock screen
        }
        if self.dup.is_none() {
            // Lost earlier (mode change, secure desktop); try again each frame.
            if self.reopen().is_err() {
                return Ok(self.screen(false));
            }
            // A fresh duplication's first frame is the full desktop.
        }
        match self.grab() {
            Ok(changed) => Ok(self.screen(changed)),
            Err(e) if e.code() == DXGI_ERROR_ACCESS_LOST || e.code() == DXGI_ERROR_INVALID_CALL => {
                self.dup = None;
                Ok(self.screen(false))
            }
            Err(e) => Err(err(e)),
        }
    }
}
