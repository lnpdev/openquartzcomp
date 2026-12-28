//! Named cursors, drawn by us when there is no host to do it.

use std::{collections::HashMap, fs, time::Duration};

use resvg::{
    tiny_skia::{Pixmap, Transform as SkTransform},
    usvg,
};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                Kind,
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
            },
            gles::GlesRenderer,
        },
    },
    input::pointer::CursorIcon,
    utils::{Physical, Point, Transform},
};
use xcursor::{CursorTheme, parser::parse_xcursor};

/// For machines without any cursor theme.
const ARROW: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">
<path d="M2 1.5V18.5L6.4 14.6L9.2 21L12.2 19.7L9.4 13.4H15.2Z" fill="#000" stroke="#fff" stroke-width="1.4" stroke-linejoin="round"/></svg>"##;

struct Image {
    buffer: MemoryRenderBuffer,
    /// Hot spot, in physical pixels.
    hot: (i32, i32),
    /// Milliseconds, 0 for still cursors.
    delay: u32,
}

pub struct Cursors {
    themes: Vec<CursorTheme>,
    /// Logical size.
    size: u32,
    loaded: HashMap<(CursorIcon, i32), Vec<Image>>,
}

impl Cursors {
    pub fn new() -> Self {
        let wanted = std::env::var("XCURSOR_THEME").ok().filter(|name| !name.is_empty());
        let size = std::env::var("XCURSOR_SIZE").ok().and_then(|s| s.parse().ok());
        Self {
            themes: wanted
                .iter()
                .map(String::as_str)
                .chain(["default", "Adwaita", "breeze_cursors"])
                .map(CursorTheme::load)
                .collect(),
            size: size.unwrap_or(24),
            loaded: HashMap::new(),
        }
    }

    pub fn element(
        &mut self,
        renderer: &mut GlesRenderer,
        icon: CursorIcon,
        at: Point<i32, Physical>,
        scale: i32,
        time: Duration,
    ) -> Option<MemoryRenderBufferRenderElement<GlesRenderer>> {
        if !self.loaded.contains_key(&(icon, scale)) {
            let images = self.load(icon, scale);
            self.loaded.insert((icon, scale), images);
        }
        let image = current(self.loaded.get(&(icon, scale))?, time)?;
        let at: Point<f64, Physical> = ((at.x - image.hot.0) as f64, (at.y - image.hot.1) as f64).into();
        MemoryRenderBufferRenderElement::from_buffer(renderer, at, &image.buffer, None, None, None, Kind::Cursor).ok()
    }

    fn load(&self, icon: CursorIcon, scale: i32) -> Vec<Image> {
        let names = [icon.name(), old_name(icon), "default", "left_ptr"];
        // A theme with the exact cursor beats a better theme without it.
        let found = names.iter().find_map(|name| {
            self.themes.iter().find_map(|theme| {
                let data = fs::read(theme.load_icon(name)?).ok()?;
                parse_xcursor(&data).filter(|images| !images.is_empty())
            })
        });
        let Some(images) = found else {
            return arrow(self.size, scale).into_iter().collect();
        };
        let wanted = (self.size as i32 * scale) as u32;
        let nearest = images
            .iter()
            .map(|image| image.size)
            .min_by_key(|size| size.abs_diff(wanted))
            .unwrap_or(wanted);
        images
            .iter()
            .filter(|image| image.size == nearest)
            .map(|image| Image {
                buffer: MemoryRenderBuffer::from_slice(
                    &image.pixels_rgba,
                    Fourcc::Argb8888,
                    (image.width as i32, image.height as i32),
                    scale,
                    Transform::Normal,
                    None,
                ),
                hot: (image.xhot as i32, image.yhot as i32),
                delay: image.delay,
            })
            .collect()
    }
}

fn current(images: &[Image], time: Duration) -> Option<&Image> {
    let total: u32 = images.iter().map(|image| image.delay).sum();
    if total == 0 {
        return images.first();
    }
    let mut left = (time.as_millis() % total as u128) as u32;
    for image in images {
        if left < image.delay {
            return Some(image);
        }
        left -= image.delay;
    }
    images.last()
}

/// X11 names, for themes that only have those.
fn old_name(icon: CursorIcon) -> &'static str {
    match icon {
        CursorIcon::Text => "xterm",
        CursorIcon::Pointer => "hand2",
        CursorIcon::Grab => "openhand",
        CursorIcon::Grabbing => "closedhand",
        CursorIcon::NsResize | CursorIcon::RowResize => "sb_v_double_arrow",
        CursorIcon::EwResize | CursorIcon::ColResize => "sb_h_double_arrow",
        CursorIcon::NwseResize => "size_fdiag",
        CursorIcon::NeswResize => "size_bdiag",
        CursorIcon::Wait => "watch",
        CursorIcon::NotAllowed => "crossed_circle",
        _ => "left_ptr",
    }
}

fn arrow(size: u32, scale: i32) -> Option<Image> {
    let px = size * scale as u32;
    let tree = usvg::Tree::from_str(ARROW, &usvg::Options::default()).ok()?;
    let mut pixmap = Pixmap::new(px, px)?;
    let k = px as f32 / tree.size().width();
    resvg::render(&tree, SkTransform::from_scale(k, k), &mut pixmap.as_mut());
    Some(Image {
        buffer: MemoryRenderBuffer::from_slice(
            pixmap.data(),
            Fourcc::Abgr8888,
            (px as i32, px as i32),
            scale,
            Transform::Normal,
            None,
        ),
        hot: ((2.0 * k) as i32, (1.5 * k) as i32),
        delay: 0,
    })
}
