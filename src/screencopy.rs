//! Screen capture through wlr-screencopy, used by grim and by the desktop
//! portal for screen sharing. Smithay has no helper for this protocol.

use std::time::Duration;

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Bind, ExportMem, Offscreen,
            damage::OutputDamageTracker,
            gles::{GlesRenderer, GlesTexture},
        },
    },
    reexports::{
        wayland_protocols_wlr::screencopy::v1::server::{
            zwlr_screencopy_frame_v1::{self, Flags, ZwlrScreencopyFrameV1},
            zwlr_screencopy_manager_v1::{self, ZwlrScreencopyManagerV1},
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
            protocol::{wl_buffer::WlBuffer, wl_shm},
        },
    },
    utils::{Buffer, Physical, Rectangle, Size, Transform},
    wayland::shm::with_buffer_contents_mut,
};

use crate::{backend::BLACK, render::OutputElement, state::App};

const VERSION: u32 = 3;

/// What a frame object will hold, decided when it is created.
pub struct FrameData {
    region: Option<Rectangle<i32, Physical>>,
    cursor: bool,
}

/// A copy to make while drawing.
pub struct Capture {
    frame: ZwlrScreencopyFrameV1,
    buffer: WlBuffer,
    region: Rectangle<i32, Physical>,
    pub cursor: bool,
    /// Wait until something on screen changes.
    pub on_damage: bool,
}

pub fn create_global(display: &DisplayHandle) {
    display.create_global::<App, ZwlrScreencopyManagerV1, ()>(VERSION, ());
}

impl GlobalDispatch<ZwlrScreencopyManagerV1, ()> for App {
    fn bind(
        _state: &mut Self,
        _display: &DisplayHandle,
        _client: &Client,
        resource: New<ZwlrScreencopyManagerV1>,
        _data: &(),
        init: &mut DataInit<'_, Self>,
    ) {
        init.init(resource, ());
    }
}

impl Dispatch<ZwlrScreencopyManagerV1, ()> for App {
    fn request(
        app: &mut Self,
        _client: &Client,
        _manager: &ZwlrScreencopyManagerV1,
        request: zwlr_screencopy_manager_v1::Request,
        _data: &(),
        _display: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        let full = Rectangle::from_size(app.backend.size());
        let (frame, overlay_cursor, region) = match request {
            zwlr_screencopy_manager_v1::Request::CaptureOutput {
                frame, overlay_cursor, ..
            } => (frame, overlay_cursor, Some(full)),
            zwlr_screencopy_manager_v1::Request::CaptureOutputRegion {
                frame,
                overlay_cursor,
                x,
                y,
                width,
                height,
                ..
            } => {
                let px = |v: i32| v.saturating_mul(app.config.scale);
                let wanted = Rectangle::new((px(x), px(y)).into(), (px(width.max(0)), px(height.max(0))).into());
                (frame, overlay_cursor, wanted.intersection(full))
            }
            _ => return,
        };
        let region = region.filter(|r| r.size.w > 0 && r.size.h > 0);
        let frame = init.init(
            frame,
            FrameData {
                region,
                cursor: overlay_cursor != 0,
            },
        );
        let Some(region) = region else {
            frame.failed();
            return;
        };
        let (w, h) = (region.size.w as u32, region.size.h as u32);
        frame.buffer(wl_shm::Format::Xbgr8888, w, h, w * 4);
        if frame.version() >= 3 {
            frame.buffer_done();
        }
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, FrameData> for App {
    fn request(
        app: &mut Self,
        _client: &Client,
        frame: &ZwlrScreencopyFrameV1,
        request: zwlr_screencopy_frame_v1::Request,
        data: &FrameData,
        _display: &DisplayHandle,
        _init: &mut DataInit<'_, Self>,
    ) {
        let (buffer, on_damage) = match request {
            zwlr_screencopy_frame_v1::Request::Copy { buffer } => (buffer, false),
            zwlr_screencopy_frame_v1::Request::CopyWithDamage { buffer } => (buffer, true),
            _ => return,
        };
        let Some(region) = data.region else {
            frame.failed();
            return;
        };
        app.captures.push(Capture {
            frame: frame.clone(),
            buffer,
            region,
            cursor: data.cursor,
            on_damage,
        });
    }
}

impl Capture {
    /// Draw `elements` once more, off screen, and hand the pixels over.
    pub fn finish(
        self,
        renderer: &mut GlesRenderer,
        elements: &[OutputElement],
        output: Size<i32, Physical>,
        scale: f64,
        time: Duration,
    ) {
        if !self.frame.is_alive() || !self.buffer.is_alive() {
            return;
        }
        if let Err(err) = self.copy(renderer, elements, output, scale) {
            tracing::warn!("screen capture failed: {err}");
            self.frame.failed();
            return;
        }
        self.frame.flags(Flags::empty());
        if self.on_damage {
            let size = self.region.size;
            self.frame.damage(0, 0, size.w as u32, size.h as u32);
        }
        let secs = time.as_secs();
        self.frame.ready((secs >> 32) as u32, secs as u32, time.subsec_nanos());
    }

    fn copy(
        &self,
        renderer: &mut GlesRenderer,
        elements: &[OutputElement],
        output: Size<i32, Physical>,
        scale: f64,
    ) -> Result<(), String> {
        // The screen may have changed size since the client asked.
        if !Rectangle::from_size(output).contains_rect(self.region) {
            return Err("the area is not on screen anymore".into());
        }
        let size: Size<i32, Buffer> = (output.w, output.h).into();
        let mut texture = Offscreen::<GlesTexture>::create_buffer(renderer, Fourcc::Abgr8888, size)
            .map_err(|err| err.to_string())?;
        let mut target = renderer.bind(&mut texture).map_err(|err| err.to_string())?;
        OutputDamageTracker::new(output, scale, Transform::Normal)
            .render_output(renderer, &mut target, 0, elements, BLACK)
            .map_err(|err| err.to_string())?;

        let (w, h) = (self.region.size.w, self.region.size.h);
        let region: Rectangle<i32, Buffer> =
            Rectangle::new((self.region.loc.x, self.region.loc.y).into(), (w, h).into());
        let mapping = renderer
            .copy_framebuffer(&target, region, Fourcc::Abgr8888)
            .map_err(|err| err.to_string())?;
        let pixels = renderer.map_texture(&mapping).map_err(|err| err.to_string())?;

        let row = w as usize * 4;
        with_buffer_contents_mut(&self.buffer, |ptr, len, data| {
            let good_format = matches!(data.format, wl_shm::Format::Xbgr8888 | wl_shm::Format::Abgr8888);
            if !good_format || data.width != w || data.height != h || data.offset < 0 || data.stride < w * 4 {
                return Err("the buffer does not match the frame".to_string());
            }
            let (offset, stride) = (data.offset as usize, data.stride as usize);
            if offset + stride * (h as usize - 1) + row > len || pixels.len() < row * h as usize {
                return Err("the buffer is too small".to_string());
            }
            for (i, line) in pixels.chunks_exact(row).take(h as usize).enumerate() {
                // Safety: every row was just checked to fit in the pool, which
                // cannot overlap with memory owned by the renderer.
                unsafe { std::ptr::copy_nonoverlapping(line.as_ptr(), ptr.add(offset + i * stride), row) };
            }
            Ok(())
        })
        .map_err(|err| err.to_string())?
    }
}
