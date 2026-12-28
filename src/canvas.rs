//! CPU drawing for shell surfaces. Everything takes logical coordinates; the
//! result is uploaded once as a texture and then moved or scaled by the GPU.

use std::{cell::RefCell, convert::Infallible};

use cosmic_text::{
    Attrs, Buffer as TextBuffer, CacheKeyFlags, Family, FontSystem, Metrics, Shaping, SwashCache, SwashContent,
    SwashImage, Weight as FontWeight, Wrap,
};
use resvg::{
    tiny_skia::{
        Color, FillRule, FilterQuality, GradientStop, LineCap, LinearGradient, Paint, Path, PathBuilder, Pixmap,
        PixmapPaint, PixmapRef, Point as SkPoint, SpreadMode, Stroke, Transform as SkTransform,
    },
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
    utils::{Buffer, Logical, Physical, Point, Rectangle, Size, Transform},
};

use crate::{geom::RectF, theme::Rgba};

pub type MemoryElement = MemoryRenderBufferRenderElement<GlesRenderer>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Weight {
    Regular,
    Medium,
    Semibold,
    Bold,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Align {
    Left,
    Center,
    Right,
}

struct Engine {
    system: FontSystem,
    cache: SwashCache,
}

pub struct Fonts {
    engine: RefCell<Engine>,
    family: String,
}

/// Letter spacing in em for the macOS text sizes.
fn tracking(size: f64) -> f32 {
    const TABLE: [f32; 17] = [
        0.012, 0.006, 0.0, -0.006, -0.011, -0.016, -0.020, -0.026, -0.025, -0.024, -0.023, -0.018, -0.012, -0.004,
        0.003, 0.006, 0.008,
    ];
    TABLE[(size.round() as usize).clamp(10, 26) - 10]
}

impl Fonts {
    pub fn load(wanted: &str) -> Self {
        let system = FontSystem::new();
        let installed = |name: &str| {
            system
                .db()
                .faces()
                .any(|face| face.families.iter().any(|(family, _)| family == name))
        };
        let candidates: &[&str] = if wanted == "auto" {
            &["SF Pro Text", "SF Pro", "Inter", "Inter Variable"]
        } else {
            &[wanted]
        };
        let family = candidates.iter().find(|name| installed(name)).copied().unwrap_or_else(|| {
            tracing::warn!("none of {candidates:?} is installed, text will not look right (try the Inter font)");
            "Noto Sans"
        });
        let family = family.to_string();
        Self {
            engine: RefCell::new(Engine {
                system,
                cache: SwashCache::new(),
            }),
            family,
        }
    }

    /// Lay out one line. `scale` converts logical sizes to pixels.
    fn shape(&self, text: &str, size: f64, weight: Weight, scale: f32) -> TextBuffer {
        let weight = match weight {
            Weight::Regular => 400,
            Weight::Medium => 500,
            Weight::Semibold => 600,
            Weight::Bold => 700,
        };
        let px = size as f32 * scale;
        let attrs = Attrs::new()
            .family(Family::Name(&self.family))
            .weight(FontWeight(weight))
            .letter_spacing(tracking(size))
            // Like macOS, keep the shape of the letters over sharp stems.
            .cache_key_flags(CacheKeyFlags::DISABLE_HINTING);
        let line = text.replace(['\n', '\r'], " ");
        let engine = &mut *self.engine.borrow_mut();
        let mut buffer = TextBuffer::new_empty(Metrics::new(px, px * 1.3));
        buffer.set_wrap(Wrap::None);
        buffer.set_text(&line, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut engine.system, false);
        buffer
    }

    pub fn measure(&self, text: &str, size: f64, weight: Weight) -> f64 {
        if text.is_empty() {
            return 0.0;
        }
        let buffer = self.shape(text, size, weight, 1.0);
        let width = buffer.layout_runs().next().map_or(0.0, |run| run.line_w);
        width as f64
    }

    /// Shorten `text` with an ellipsis so it fits in `max` logical pixels.
    pub fn fit(&self, text: &str, size: f64, weight: Weight, max: f64) -> String {
        // Widths are rounded in places, do not cut text for a fraction of a pixel.
        let max = max + 1.0;
        if self.measure(text, size, weight) <= max {
            return text.to_string();
        }
        let mut chars: Vec<char> = text.chars().collect();
        while !chars.is_empty() {
            chars.pop();
            let candidate = chars.iter().collect::<String>().trim_end().to_string() + "…";
            if self.measure(&candidate, size, weight) <= max {
                return candidate;
            }
        }
        String::new()
    }
}

pub struct Canvas<'a> {
    pub pixmap: Pixmap,
    pub fonts: &'a Fonts,
    s: f32,
}

fn color(c: Rgba) -> Color {
    Color::from_rgba8(c[0], c[1], c[2], c[3])
}

fn solid<'p>(c: Rgba) -> Paint<'p> {
    let mut paint = Paint::default();
    paint.set_color(color(c));
    paint.anti_alias = true;
    paint
}

/// Rounded rectangle. `smooth` stretches the corners into the curve, which
/// gives icon tiles their softer outline.
fn rounded_path(x: f32, y: f32, w: f32, h: f32, radius: f32, smooth: bool) -> Option<Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let (reach, k) = if smooth { (1.28, 0.28) } else { (1.0, 0.4477) };
    let e = (radius * reach).min(w / 2.0).min(h / 2.0).max(0.0);
    let c = e * k;
    let (r, b) = (x + w, y + h);
    let mut p = PathBuilder::new();
    p.move_to(x + e, y);
    p.line_to(r - e, y);
    p.cubic_to(r - c, y, r, y + c, r, y + e);
    p.line_to(r, b - e);
    p.cubic_to(r, b - c, r - c, b, r - e, b);
    p.line_to(x + e, b);
    p.cubic_to(x + c, b, x, b - c, x, b - e);
    p.line_to(x, y + e);
    p.cubic_to(x, y + c, x + c, y, x + e, y);
    p.close();
    p.finish()
}

impl<'a> Canvas<'a> {
    pub fn new(fonts: &'a Fonts, w: i32, h: i32, scale: i32) -> Self {
        let pixmap = Pixmap::new((w * scale).max(1) as u32, (h * scale).max(1) as u32)
            .expect("canvas size is always positive");
        Self {
            pixmap,
            fonts,
            s: scale as f32,
        }
    }

    fn rounded(&self, r: RectF, radius: f64, smooth: bool) -> Option<Path> {
        let s = self.s;
        rounded_path(
            r.x as f32 * s,
            r.y as f32 * s,
            r.w as f32 * s,
            r.h as f32 * s,
            radius as f32 * s,
            smooth,
        )
    }

    fn fill_path(&mut self, path: Option<Path>, paint: &Paint) {
        if let Some(path) = path {
            self.pixmap
                .fill_path(&path, paint, FillRule::Winding, SkTransform::identity(), None);
        }
    }

    pub fn fill(&mut self, r: RectF, radius: f64, c: Rgba) {
        let path = self.rounded(r, radius, false);
        self.fill_path(path, &solid(c));
    }

    /// Vertical gradient with softer corners, used for icons and wallpapers.
    pub fn tile(&mut self, r: RectF, radius: f64, top: Rgba, bottom: Rgba) {
        let path = self.rounded(r, radius, true);
        let s = self.s;
        let shader = LinearGradient::new(
            SkPoint::from_xy(0.0, r.y as f32 * s),
            SkPoint::from_xy(0.0, (r.y + r.h) as f32 * s),
            vec![GradientStop::new(0.0, color(top)), GradientStop::new(1.0, color(bottom))],
            SpreadMode::Pad,
            SkTransform::identity(),
        );
        let mut paint = solid(top);
        if let Some(shader) = shader {
            paint.shader = shader;
        }
        self.fill_path(path, &paint);
    }

    pub fn outline(&mut self, r: RectF, radius: f64, width: f64, c: Rgba) {
        if let Some(path) = self.rounded(r.inset(width / 2.0), radius - width / 2.0, false) {
            self.stroke_path(&path, width, c);
        }
    }

    fn stroke_path(&mut self, path: &Path, width: f64, c: Rgba) {
        let stroke = Stroke {
            width: width as f32 * self.s,
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        self.pixmap
            .stroke_path(path, &solid(c), &stroke, SkTransform::identity(), None);
    }

    pub fn circle(&mut self, cx: f64, cy: f64, r: f64, c: Rgba) {
        let path = PathBuilder::from_circle(cx as f32 * self.s, cy as f32 * self.s, r as f32 * self.s);
        self.fill_path(path, &solid(c));
    }

    pub fn ring(&mut self, cx: f64, cy: f64, r: f64, width: f64, c: Rgba) {
        if let Some(path) = PathBuilder::from_circle(cx as f32 * self.s, cy as f32 * self.s, r as f32 * self.s) {
            self.stroke_path(&path, width, c);
        }
    }

    pub fn line(&mut self, points: &[(f64, f64)], width: f64, c: Rgba) {
        if let Some(path) = self.polyline(points, false) {
            self.stroke_path(&path, width, c);
        }
    }

    pub fn polygon(&mut self, points: &[(f64, f64)], c: Rgba) {
        let path = self.polyline(points, true);
        self.fill_path(path, &solid(c));
    }

    fn polyline(&self, points: &[(f64, f64)], close: bool) -> Option<Path> {
        let mut p = PathBuilder::new();
        for (i, (x, y)) in points.iter().enumerate() {
            let (x, y) = (*x as f32 * self.s, *y as f32 * self.s);
            if i == 0 {
                p.move_to(x, y);
            } else {
                p.line_to(x, y);
            }
        }
        if close {
            p.close();
        }
        p.finish()
    }

    /// Draw a symbol from `glyphs` in the square centered on (cx, cy).
    pub fn glyph(&mut self, path: &str, center: (f64, f64), size: f64, c: Rgba) {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256"><path fill="rgb({},{},{})" fill-opacity="{}" d="{path}"/></svg>"#,
            c[0],
            c[1],
            c[2],
            c[3] as f32 / 255.0,
        );
        self.svg(svg.as_bytes(), center, size);
    }

    /// Draw a square SVG file centered on (cx, cy), in its own colors.
    pub fn svg(&mut self, data: &[u8], (cx, cy): (f64, f64), size: f64) {
        let Ok(tree) = usvg::Tree::from_data(data, &usvg::Options::default()) else {
            return;
        };
        let k = size as f32 * self.s / tree.size().width();
        let x = (cx - size / 2.0) as f32 * self.s;
        let y = (cy - size / 2.0) as f32 * self.s;
        let transform = SkTransform::from_row(k, 0.0, 0.0, k, x, y);
        resvg::render(&tree, transform, &mut self.pixmap.as_mut());
    }

    pub fn image(&mut self, image: PixmapRef, r: RectF) {
        let r = r.fit(image.width() as f64, image.height() as f64);
        let k = r.w as f32 * self.s / image.width() as f32;
        let paint = PixmapPaint {
            quality: FilterQuality::Bilinear,
            ..PixmapPaint::default()
        };
        let transform = SkTransform::from_row(k, 0.0, 0.0, k, r.x as f32 * self.s, r.y as f32 * self.s);
        self.pixmap.draw_pixmap(0, 0, image, &paint, transform, None);
    }

    /// Draw a line of text vertically centered in `r`, shortened when too long.
    pub fn text(&mut self, text: &str, r: RectF, align: Align, size: f64, weight: Weight, c: Rgba) {
        let fonts = self.fonts;
        let text = fonts.fit(text, size, weight, r.w);
        if text.is_empty() {
            return;
        }
        let buffer = fonts.shape(&text, size, weight, self.s);
        let Some(run) = buffer.layout_runs().next() else {
            return;
        };
        let left = r.x as f32 * self.s;
        let free = r.w as f32 * self.s - run.line_w;
        let x = match align {
            Align::Left => left,
            Align::Center => left + free / 2.0,
            Align::Right => left + free,
        };
        let baseline = ((r.y + r.h / 2.0 + size * 0.36) as f32 * self.s).round();

        let engine = &mut *fonts.engine.borrow_mut();
        for glyph in run.glyphs {
            let physical = glyph.physical((x, baseline), 1.0);
            if let Some(image) = engine.cache.get_image(&mut engine.system, physical.cache_key) {
                self.blend_glyph(physical.x, physical.y, image, c);
            }
        }
    }

    fn blend_glyph(&mut self, x: i32, y: i32, image: &SwashImage, c: Rgba) {
        let width = image.placement.width as usize;
        if width == 0 {
            return;
        }
        let (left, top) = (x + image.placement.left, y - image.placement.top);
        let (pw, ph) = (self.pixmap.width() as i32, self.pixmap.height() as i32);
        // Emoji carry their own colors, everything else is a coverage mask.
        let step = if image.content == SwashContent::Mask { 1 } else { 4 };
        let data = self.pixmap.data_mut();
        for (i, px) in image.data.chunks_exact(step).enumerate() {
            let x = left + (i % width) as i32;
            let y = top + (i / width) as i32;
            if x < 0 || y < 0 || x >= pw || y >= ph {
                continue;
            }
            let (source, coverage) = match px {
                [coverage] => (c, *coverage as u32 * c[3] as u32 / 255),
                _ => ([px[0], px[1], px[2], 255], px[3] as u32 * c[3] as u32 / 255),
            };
            if coverage == 0 {
                continue;
            }
            let o = ((y * pw + x) * 4) as usize;
            for ch in 0..3 {
                let v = (source[ch] as u32 * coverage + data[o + ch] as u32 * (255 - coverage)) / 255;
                data[o + ch] = v as u8;
            }
            data[o + 3] = (coverage + data[o + 3] as u32 * (255 - coverage) / 255) as u8;
        }
    }
}

/// A painted surface with a stable identity for damage tracking.
pub struct Layer {
    buffer: MemoryRenderBuffer,
    size: (i32, i32),
    scale: i32,
}

impl Layer {
    pub fn new(scale: i32) -> Self {
        Self {
            buffer: MemoryRenderBuffer::new(Fourcc::Abgr8888, (1, 1), scale, Transform::Normal, None),
            size: (0, 0),
            scale,
        }
    }

    pub fn size(&self) -> (i32, i32) {
        self.size
    }

    pub fn paint(&mut self, fonts: &Fonts, w: i32, h: i32, draw: impl FnOnce(&mut Canvas)) {
        let (w, h) = (w.max(1), h.max(1));
        let mut canvas = Canvas::new(fonts, w, h, self.scale);
        draw(&mut canvas);

        let physical: Size<i32, Buffer> = (w * self.scale, h * self.scale).into();
        let mut ctx = self.buffer.render();
        if self.size != (w, h) {
            ctx.resize(physical);
        }
        let _ = ctx.draw(|mem| {
            mem.copy_from_slice(canvas.pixmap.data());
            Ok::<_, Infallible>(vec![Rectangle::from_size(physical)])
        });
        drop(ctx);
        self.size = (w, h);
    }

    /// Element at a logical position, optionally stretched to another logical size.
    pub fn element(
        &self,
        renderer: &mut GlesRenderer,
        (x, y): (f64, f64),
        size: Option<(f64, f64)>,
        alpha: f64,
    ) -> Option<MemoryElement> {
        if self.size == (0, 0) || alpha <= 0.0 {
            return None;
        }
        let s = self.scale as f64;
        let location: Point<f64, Physical> = (x * s, y * s).into();
        let src: Size<f64, Logical> = (self.size.0 as f64, self.size.1 as f64).into();
        let size: Size<i32, Logical> = match size {
            Some((w, h)) => ((w.round() as i32).max(1), (h.round() as i32).max(1)).into(),
            None => self.size.into(),
        };
        MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            location,
            &self.buffer,
            Some(alpha as f32),
            Some(Rectangle::from_size(src)),
            Some(size),
            Kind::Unspecified,
        )
        .ok()
    }
}
