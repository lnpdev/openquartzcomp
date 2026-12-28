//! Desktop background: plain colors, or a picture chosen by the user.

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use resvg::tiny_skia::{IntSize, Pixmap, PixmapPaint, Transform};

use crate::{
    canvas::{Canvas, Fonts, Layer},
    config::Appearance,
    geom::RectF,
    theme::{MENUBAR_H, Rgba},
};

/// Id, then top and bottom colors in light and dark mode.
type Plain = (&'static str, [Rgba; 2], [Rgba; 2]);

pub static PLAIN: [Plain; 4] = [
    (
        "blue",
        [[98, 146, 190, 255], [58, 102, 150, 255]],
        [[30, 52, 78, 255], [16, 30, 48, 255]],
    ),
    (
        "teal",
        [[112, 160, 158, 255], [66, 116, 116, 255]],
        [[28, 58, 58, 255], [14, 34, 34, 255]],
    ),
    (
        "sand",
        [[206, 190, 164, 255], [170, 150, 122, 255]],
        [[66, 58, 46, 255], [40, 34, 26, 255]],
    ),
    (
        "graphite",
        [[132, 136, 142, 255], [92, 96, 102, 255]],
        [[48, 50, 53, 255], [28, 29, 31, 255]],
    ),
];

pub fn draw_plain(c: &mut Canvas, r: RectF, radius: f64, id: &str, dark: bool) {
    let (_, light_colors, dark_colors) = PLAIN.iter().find(|(name, ..)| *name == id).unwrap_or(&PLAIN[0]);
    let [top, bottom] = if dark { *dark_colors } else { *light_colors };
    c.tile(r, radius, top, bottom);
}

fn load_image(path: &str) -> Option<Pixmap> {
    let image = match image::open(path) {
        Ok(image) => image.to_rgba8(),
        Err(err) => {
            tracing::warn!("could not open picture {path}: {err}");
            return None;
        }
    };
    let (w, h) = image.dimensions();
    let mut data = image.into_raw();
    for px in data.chunks_exact_mut(4) {
        let a = px[3] as u32;
        for v in &mut px[..3] {
            *v = (*v as u32 * a / 255) as u8;
        }
    }
    Pixmap::from_vec(data, IntSize::from_wh(w, h)?)
}

/// Average blocks of pixels first, a plain resize would shimmer.
fn shrink(source: &Pixmap, factor: usize) -> Option<Pixmap> {
    if factor < 2 {
        return None;
    }
    let (sw, sh) = (source.width() as usize, source.height() as usize);
    let (w, h) = ((sw / factor).max(1), (sh / factor).max(1));
    let mut out = Pixmap::new(w as u32, h as u32)?;
    let src = source.data();
    for (i, px) in out.data_mut().chunks_exact_mut(4).enumerate() {
        let (x, y) = (i % w * factor, i / w * factor);
        let mut sum = [0u32; 4];
        let mut n = 0u32;
        for yy in y..(y + factor).min(sh) {
            for xx in x..(x + factor).min(sw) {
                let o = (yy * sw + xx) * 4;
                for ch in 0..4 {
                    sum[ch] += src[o + ch] as u32;
                }
                n += 1;
            }
        }
        for ch in 0..4 {
            px[ch] = (sum[ch] / n.max(1)) as u8;
        }
    }
    Some(out)
}

/// Fill the target with the picture, cropping what sticks out.
fn cover(target: &mut Pixmap, image: &Pixmap) {
    let (pw, ph) = (target.width() as f32, target.height() as f32);
    let k = (pw / image.width() as f32).max(ph / image.height() as f32);
    let small = shrink(image, (1.0 / k).floor() as usize);
    let image = small.as_ref().unwrap_or(image);
    let (iw, ih) = (image.width() as f32, image.height() as f32);
    let k = (pw / iw).max(ph / ih);
    let transform = Transform::from_row(k, 0.0, 0.0, k, (pw - iw * k) / 2.0, (ph - ih * k) / 2.0);
    let paint = PixmapPaint {
        quality: resvg::tiny_skia::FilterQuality::Bicubic,
        ..PixmapPaint::default()
    };
    target.draw_pixmap(0, 0, image.as_ref(), &paint, transform, None);
}

/// True when dark text reads better on the strip under the menu bar.
fn bright_top(pixmap: &Pixmap, rows: usize) -> bool {
    let (w, h) = (pixmap.width() as usize, pixmap.height() as usize);
    let strip = &pixmap.data()[..w * rows.min(h) * 4];
    let mut sum = 0u64;
    let mut n = 0u64;
    for px in strip.chunks_exact(4).step_by(7) {
        sum += (px[0] as u64 * 54 + px[1] as u64 * 183 + px[2] as u64 * 19) / 256;
        n += 1;
    }
    sum / n.max(1) > 150
}

pub struct Wallpaper {
    pub layer: Layer,
    /// The menu bar picks black or white text from this, like macOS.
    pub bright_top: bool,
    key: Option<(i32, i32, String, bool)>,
}

impl Wallpaper {
    pub fn new(scale: i32) -> Self {
        Self {
            layer: Layer::new(scale),
            bright_top: false,
            key: None,
        }
    }

    pub fn update(&mut self, fonts: &Fonts, w: i32, h: i32, name: &str, dark: bool) {
        let key = (w, h, name.to_string(), dark);
        if self.key.as_ref() == Some(&key) {
            return;
        }
        let mut bright = false;
        self.layer.paint(fonts, w, h, |c| {
            let plain = PLAIN.iter().any(|(id, ..)| *id == name);
            match (!plain).then(|| load_image(name)).flatten() {
                Some(image) => cover(&mut c.pixmap, &image),
                None => draw_plain(c, RectF::new(0.0, 0.0, w as f64, h as f64), 0.0, name, dark),
            }
            let rows = MENUBAR_H as usize * c.pixmap.height() as usize / h.max(1) as usize;
            bright = bright_top(&c.pixmap, rows);
        });
        self.bright_top = bright;
        self.key = Some(key);
    }
}

/// Size of the previews in the settings window, in pixels.
const THUMB: (u32, u32) = (212, 132);
const MAX_PICTURES: usize = 12;
/// One less, so the current picture always has its place.
pub const MAX_ADDED: usize = MAX_PICTURES - 1;

/// Whether a file can be used. Only reads its header.
pub fn is_picture(path: &str) -> bool {
    image::image_dimensions(path).is_ok()
}

/// Pictures the user added, then the ones found on this machine, with previews
/// made in the background.
#[derive(Default)]
pub struct Gallery {
    pub pictures: Vec<String>,
    previews: Arc<Mutex<HashMap<String, Pixmap>>>,
    loaded: bool,
}

fn find_pictures(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(files) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = files.flatten().map(|f| f.path()).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            if depth < 2 {
                find_pictures(&path, depth + 1, out);
            }
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| ["png", "jpg", "jpeg", "webp"].contains(&e.to_lowercase().as_str()))
        {
            out.push(path);
        }
    }
}

impl Gallery {
    /// List the pictures again the next time the page is shown.
    pub fn refresh(&mut self) {
        self.loaded = false;
    }

    /// Look for pictures the first time the page is shown.
    pub fn load(&mut self, look: &Appearance) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        let mut found = Vec::new();
        for dir in [
            home.join("Pictures/Wallpapers"),
            home.join(".local/share/backgrounds"),
            "/usr/share/backgrounds".into(),
        ] {
            find_pictures(&dir, 0, &mut found);
        }
        let known = look.pictures.iter().chain([&look.wallpaper]);
        self.pictures = known
            .filter(|path| Path::new(path).is_absolute() && Path::new(path).is_file())
            .cloned()
            .chain(found.iter().map(|path| path.to_string_lossy().into_owned()))
            .collect();
        let mut seen = HashSet::new();
        self.pictures.retain(|path| seen.insert(path.clone()));
        self.pictures.truncate(MAX_PICTURES);

        let (pictures, previews) = (self.pictures.clone(), self.previews.clone());
        std::thread::spawn(move || {
            for path in pictures {
                if previews.lock().unwrap().contains_key(&path) {
                    continue;
                }
                let Some(image) = load_image(&path) else {
                    continue;
                };
                if let Some(mut preview) = Pixmap::new(THUMB.0, THUMB.1) {
                    cover(&mut preview, &image);
                    previews.lock().unwrap().insert(path, preview);
                }
            }
        });
    }

    /// Number of previews ready, to know when to repaint.
    pub fn ready(&self) -> usize {
        self.previews.lock().unwrap().len()
    }

    pub fn draw(&self, c: &mut Canvas, path: &str, r: RectF) {
        if let Some(preview) = self.previews.lock().unwrap().get(path) {
            c.image(preview.as_ref(), r);
        }
    }
}
