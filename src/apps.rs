//! Installed applications (desktop entries) and their icons.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

use resvg::{
    tiny_skia::{Pixmap, Transform},
    usvg,
};

use crate::{
    canvas::{Align, Canvas, Fonts, Layer, Weight},
    geom::RectF,
};

/// Entries provided by the shell itself.
pub const SETTINGS: &str = "oqc-settings";
pub const TRASH: &str = "oqc-trash";

/// The project logo, which is also the icon of System Settings.
pub const LOGO_SVG: &[u8] = include_bytes!("../assets/logo.svg");

/// Used when no icon theme provides one.
const TRASH_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
<path d="M20 24 H80 L73 90 Q72 95 67 95 H33 Q28 95 27 90 Z" fill="#e9ebee" fill-opacity="0.82" stroke="#9da2aa" stroke-width="2"/>
<g stroke="#9da2aa" stroke-width="2.4" stroke-linecap="round"><path d="M36 36 L39 82"/><path d="M50 36 V82"/><path d="M64 36 L61 82"/></g>
<ellipse cx="50" cy="23" rx="32" ry="7" fill="#c9cdd3" stroke="#9da2aa" stroke-width="2"/><ellipse cx="50" cy="23" rx="25" ry="4" fill="#7e848d"/></svg>"##;

#[derive(Clone, Debug)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub exec: String,
    pub icon: String,
    pub wm_class: String,
    pub terminal: bool,
}

pub struct Apps {
    pub entries: Vec<Entry>,
}

fn data_dirs() -> Vec<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let mut dirs = vec![
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share")),
    ];
    let system = std::env::var("XDG_DATA_DIRS").unwrap_or_default();
    if system.is_empty() {
        dirs.extend(["/usr/local/share".into(), "/usr/share".into()]);
    } else {
        dirs.extend(system.split(':').filter(|d| !d.is_empty()).map(PathBuf::from));
    }
    dirs.push("/var/lib/flatpak/exports/share".into());
    dirs
}

/// Outer `None`: unreadable. Inner `None`: valid but must stay hidden.
fn parse_entry(path: &Path) -> Option<Option<Entry>> {
    let text = fs::read_to_string(path).ok()?;
    let mut fields: HashMap<&str, &str> = HashMap::new();
    let mut in_section = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_section = line == "[Desktop Entry]";
        } else if in_section && !line.starts_with('#') {
            if let Some((key, value)) = line.split_once('=') {
                fields.entry(key.trim()).or_insert(value.trim());
            }
        }
    }
    let get = |key: &str| fields.get(key).copied().unwrap_or("");
    let hidden = get("Type") != "Application" || get("NoDisplay") == "true" || get("Hidden") == "true";
    if hidden || get("Exec").is_empty() {
        return Some(None);
    }
    Some(Some(Entry {
        id: path.file_stem()?.to_string_lossy().into_owned(),
        name: get("Name").to_string(),
        exec: strip_field_codes(get("Exec")),
        icon: get("Icon").to_string(),
        wm_class: get("StartupWMClass").to_string(),
        terminal: get("Terminal") == "true",
    }))
}

/// Remove %u, %F and friends, the shell never passes files.
fn strip_field_codes(exec: &str) -> String {
    let mut out = String::new();
    let mut chars = exec.chars();
    while let Some(ch) = chars.next() {
        if ch != '%' {
            out.push(ch);
        } else if chars.next() == Some('%') {
            out.push('%');
        }
    }
    out.trim().to_string()
}

impl Apps {
    pub fn load() -> Self {
        // Earlier directories win, including when they hide an entry.
        let mut seen: HashMap<String, Option<Entry>> = HashMap::new();
        for dir in data_dirs() {
            let Ok(files) = fs::read_dir(dir.join("applications")) else {
                continue;
            };
            for path in files.flatten().map(|f| f.path()) {
                if path.extension().is_none_or(|e| e != "desktop") {
                    continue;
                }
                let id = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                if seen.contains_key(&id) {
                    continue;
                }
                if let Some(entry) = parse_entry(&path) {
                    seen.insert(id, entry);
                }
            }
        }
        let mut entries: Vec<Entry> = seen.into_values().flatten().collect();
        entries.push(Entry {
            id: SETTINGS.into(),
            name: "System Settings".into(),
            exec: String::new(),
            icon: SETTINGS.into(),
            wm_class: String::new(),
            terminal: false,
        });
        entries.sort_by_key(|e| e.name.to_lowercase());
        Self { entries }
    }

    pub fn get(&self, id: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// Display name for a dock key, which may be a bare app_id.
    pub fn name(&self, key: &str) -> String {
        match self.get(key) {
            Some(entry) => entry.name.clone(),
            None if key.is_empty() => "Application".into(),
            None => key.rsplit('.').next().unwrap_or(key).to_string(),
        }
    }

    /// Map the app_id of a window to a desktop entry id.
    pub fn key_for(&self, app_id: &str) -> String {
        let lower = app_id.to_lowercase();
        let last = lower.rsplit('.').next().unwrap_or(&lower).to_string();
        let find = |test: &dyn Fn(&Entry) -> bool| self.entries.iter().find(|e| test(e)).map(|e| e.id.clone());
        find(&|e| e.id.to_lowercase() == lower)
            .or_else(|| find(&|e| !lower.is_empty() && e.wm_class.to_lowercase() == lower))
            .or_else(|| {
                find(&|e| !last.is_empty() && e.id.to_lowercase().rsplit('.').next() == Some(last.as_str()))
            })
            .unwrap_or_else(|| app_id.to_string())
    }

    /// Dock content for the first run: whatever is installed among common apps.
    pub fn default_pins(&self) -> Vec<String> {
        const GROUPS: [&[&str]; 4] = [
            &["org.gnome.Nautilus", "org.kde.dolphin", "com.system76.CosmicFiles", "thunar"],
            &["firefox", "chromium", "google-chrome", "brave-browser"],
            &["com.mitchellh.ghostty", "kitty", "Alacritty", "org.wezfurlong.wezterm", "foot"],
            &["codium", "code", "dev.zed.Zed"],
        ];
        let mut pins: Vec<String> = GROUPS
            .iter()
            .filter_map(|group| group.iter().find(|id| self.get(id).is_some()))
            .map(|id| id.to_string())
            .collect();
        pins.push(SETTINGS.into());
        pins
    }

    pub fn search(&self, query: &str, limit: usize) -> Vec<String> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return Vec::new();
        }
        let mut hits: Vec<(u8, &Entry)> = self
            .entries
            .iter()
            .filter_map(|e| {
                let name = e.name.to_lowercase();
                let rank = if name.starts_with(&query) {
                    0
                } else if name.split_whitespace().any(|word| word.starts_with(&query)) {
                    1
                } else if name.contains(&query) {
                    2
                } else if e.id.to_lowercase().contains(&query) {
                    3
                } else {
                    return None;
                };
                Some((rank, e))
            })
            .collect();
        hits.sort_by_key(|(rank, e)| (*rank, e.name.len()));
        hits.into_iter().take(limit).map(|(_, e)| e.id.clone()).collect()
    }
}

/// Logical size of cached icons. The dock scales them down on the GPU.
const ICON_SIZE: i32 = 128;

pub struct Icons {
    files: HashMap<String, (i32, PathBuf)>,
    layers: HashMap<String, Layer>,
    scale: i32,
}

impl Icons {
    /// Apps install their own icons in hicolor, so it comes first unless the
    /// config names a theme. The others only fill in generic names.
    pub fn load(wanted: &str, scale: i32) -> Self {
        let mut themes = vec!["hicolor", "Adwaita", "breeze"];
        if wanted != "auto" {
            themes.insert(0, wanted);
        }
        let mut files = HashMap::new();
        for data in data_dirs() {
            for (rank, name) in themes.iter().enumerate() {
                index_icons(&data.join("icons").join(name), 0, -(rank as i32) * 10_000, &mut files);
            }
            index_icons(&data.join("pixmaps"), 4, -50_000, &mut files);
        }
        Self {
            files,
            layers: HashMap::new(),
            scale,
        }
    }

    pub fn set_scale(&mut self, scale: i32) {
        self.scale = scale;
        self.layers.clear();
    }

    /// Make sure the icon of `key` is painted, so `get` can be used while rendering.
    pub fn prepare(&mut self, key: &str, apps: &Apps, fonts: &Fonts) {
        if self.layers.contains_key(key) {
            return;
        }
        let icon = apps.get(key).map(|e| e.icon.as_str()).unwrap_or(key);
        let image = self.load_pixmap(icon).or_else(|| self.load_pixmap(&icon.to_lowercase()));
        let name = apps.name(key);
        let mut layer = Layer::new(self.scale);
        layer.paint(fonts, ICON_SIZE, ICON_SIZE, |c| draw_icon(c, &name, image));
        self.layers.insert(key.to_string(), layer);
    }

    pub fn get(&self, key: &str) -> Option<&Layer> {
        self.layers.get(key)
    }

    fn load_pixmap(&self, icon: &str) -> Option<Pixmap> {
        match icon {
            "" => None,
            SETTINGS => render_svg(LOGO_SVG),
            TRASH => self
                .load_pixmap("user-trash")
                .or_else(|| render_svg(TRASH_SVG.as_bytes())),
            _ if icon.starts_with('/') => load_file(Path::new(icon)),
            _ => load_file(&self.files.get(icon)?.1),
        }
    }
}

/// The icon as it is, or a letter for apps that have none.
fn draw_icon(c: &mut Canvas, name: &str, image: Option<Pixmap>) {
    let full = RectF::new(0.0, 0.0, ICON_SIZE as f64, ICON_SIZE as f64);
    match image {
        Some(image) => c.image(image.as_ref(), full.inset(4.0)),
        None => {
            let tile = full.inset(12.0);
            c.tile(tile, 23.0, [122, 132, 146, 255], [82, 90, 104, 255]);
            let letter = name.chars().next().unwrap_or('?').to_uppercase().to_string();
            c.text(&letter, tile, Align::Center, 64.0, Weight::Medium, [255, 255, 255, 255]);
        }
    }
}

fn load_file(path: &Path) -> Option<Pixmap> {
    match path.extension()?.to_str()? {
        "svg" => render_svg(&fs::read(path).ok()?),
        "png" => Pixmap::load_png(path).ok(),
        _ => None,
    }
}

fn render_svg(data: &[u8]) -> Option<Pixmap> {
    const PX: u32 = 256;
    let tree = usvg::Tree::from_data(data, &usvg::Options::default()).ok()?;
    let size = tree.size();
    let k = PX as f32 / size.width().max(size.height());
    let mut pixmap = Pixmap::new(PX, PX)?;
    let transform = Transform::from_row(
        k,
        0.0,
        0.0,
        k,
        (PX as f32 - size.width() * k) / 2.0,
        (PX as f32 - size.height() * k) / 2.0,
    );
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    Some(pixmap)
}

/// Index app and folder icons below `dir`, keeping the best file for each name.
fn index_icons(dir: &Path, depth: usize, base: i32, out: &mut HashMap<String, (i32, PathBuf)>) {
    let Ok(files) = fs::read_dir(dir) else {
        return;
    };
    for path in files.flatten().map(|f| f.path()) {
        if path.is_dir() {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let skip = ["symbolic", "actions", "status", "mimetypes", "emblems", "cursors", "animations"];
            if depth < 4 && !skip.contains(&name.as_str()) {
                index_icons(&path, depth + 1, base, out);
            }
            continue;
        }
        let bonus = match path.extension().and_then(|e| e.to_str()) {
            Some("svg") => 1000,
            Some("png") => 0,
            _ => continue,
        };
        let score = base + bonus + size_hint(&path);
        let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        if out.get(&name).is_none_or(|(best, _)| *best < score) {
            out.insert(name, (score, path));
        }
    }
}

/// Pixel size found in the path ("48x48", "48", "scalable"), capped at 256.
fn size_hint(path: &Path) -> i32 {
    path.components()
        .filter_map(|part| {
            let part = part.as_os_str().to_str()?;
            if part == "scalable" {
                return Some(256);
            }
            part.split('x').next()?.parse::<i32>().ok()
        })
        .max()
        .unwrap_or(0)
        .min(256)
}
