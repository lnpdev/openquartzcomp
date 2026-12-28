//! System Settings. The controls of a page are plain data, built from the
//! current state, so drawing and hit testing always agree.

use crate::{
    canvas::{Align, Canvas, Fonts, Layer, Weight},
    config::{CapsLock, CommandKey, Config, DockHide, DockPosition, TitleAction},
    geom::RectF,
    glass::Glass,
    glyphs,
    shaders::Shadow,
    shell::{Action, Switch},
    system::{Machine, Request, Status},
    theme::{ACCENTS, Rgba, Theme, WHITE, WINDOW_RADIUS, with_alpha},
    wallpaper::{self, Gallery},
    window::{Light, draw_light},
};

pub const WIDTH: f64 = 715.0;
pub const HEIGHT: f64 = 540.0;
pub const SIDEBAR: f64 = 215.0;
const HEADER: f64 = 52.0;
const ROW: f64 = 38.0;
const NAV: f64 = 28.0;

const BLUE: Rgba = [10, 122, 255, 255];
const GRAY: Rgba = [142, 142, 147, 255];
const BLACK: Rgba = [44, 44, 46, 255];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Wifi,
    Bluetooth,
    About,
    Accessibility,
    Appearance,
    Dock,
    Displays,
    Wallpaper,
    Sound,
    LockScreen,
    Keyboard,
    Shortcuts,
    Mouse,
    Trackpad,
}

/// Sidebar entries: page, name, symbol and color. Groups are set apart.
type Entry = (Page, &'static str, &'static str, Rgba);

const GROUPS: [&[Entry]; 4] = [
    &[
        (Page::Wifi, "Wi-Fi", glyphs::WIFI, BLUE),
        (Page::Bluetooth, "Bluetooth", glyphs::BLUETOOTH, BLUE),
    ],
    &[
        (Page::About, "About", glyphs::GEAR, GRAY),
        (Page::Accessibility, "Accessibility", glyphs::PERSON, BLUE),
        (Page::Appearance, "Appearance", glyphs::HALF_CIRCLE, BLACK),
        (Page::Dock, "Desktop & Dock", glyphs::WINDOW, BLACK),
        (Page::Displays, "Displays", glyphs::MONITOR, BLUE),
        (Page::Wallpaper, "Wallpaper", glyphs::IMAGE, [50, 173, 230, 255]),
    ],
    &[
        (Page::Sound, "Sound", glyphs::SPEAKER, [255, 45, 85, 255]),
        (Page::LockScreen, "Lock Screen", glyphs::LOCK, BLACK),
    ],
    &[
        (Page::Keyboard, "Keyboard", glyphs::KEYBOARD, GRAY),
        (Page::Shortcuts, "Shortcuts", glyphs::COMMAND, GRAY),
        (Page::Mouse, "Mouse", glyphs::MOUSE, GRAY),
        (Page::Trackpad, "Trackpad", glyphs::HAND, GRAY),
    ],
];

fn entry(page: Page) -> Entry {
    GROUPS
        .iter()
        .flat_map(|group| group.iter())
        .find(|(p, ..)| *p == page)
        .copied()
        .unwrap_or(GROUPS[1][0])
}

/// Everything a page can show.
pub struct View<'a> {
    pub fonts: &'a Fonts,
    pub config: &'a Config,
    pub status: &'a Status,
    pub machine: &'a Machine,
    pub gallery: &'a Gallery,
    /// Output size in physical pixels.
    pub pixels: (i32, i32),
    /// Thousandths of a hertz.
    pub refresh: i32,
    /// True in a login session, false in a window.
    pub session: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slider {
    DockSize,
    DockMagnified,
    Output,
    Input,
    Brightness,
    RepeatRate,
    RepeatDelay,
    MouseScroll,
    DoubleClick,
    TrackpadScroll,
    MouseTracking,
    TrackpadTracking,
    LockAfter,
    ScreenOffAfter,
}

impl Slider {
    /// Values at the left and right ends.
    fn range(self) -> (f64, f64) {
        match self {
            Slider::DockSize => (32.0, 96.0),
            Slider::DockMagnified => (48.0, 128.0),
            Slider::Output | Slider::Input | Slider::Brightness => (0.0, 1.0),
            Slider::RepeatRate => (0.0, 60.0),
            // Faster is always on the right.
            Slider::RepeatDelay => (1000.0, 150.0),
            Slider::DoubleClick => (900.0, 200.0),
            Slider::MouseScroll | Slider::TrackpadScroll => (0.25, 3.0),
            Slider::MouseTracking | Slider::TrackpadTracking => (-1.0, 1.0),
            Slider::LockAfter | Slider::ScreenOffAfter => (0.0, 60.0),
        }
    }

    /// `None` when the machine has no such control.
    fn value(self, view: &View) -> Option<f64> {
        let config = view.config;
        Some(match self {
            Slider::DockSize => config.dock.size,
            Slider::DockMagnified => config.dock.magnified_size,
            Slider::Output => view.status.output?.level,
            Slider::Input => view.status.input?.level,
            Slider::Brightness => view.status.brightness?,
            Slider::RepeatRate => config.keyboard.repeat_rate as f64,
            Slider::RepeatDelay => config.keyboard.repeat_delay as f64,
            Slider::MouseScroll => config.mouse.scroll_speed,
            Slider::DoubleClick => config.mouse.double_click,
            Slider::TrackpadScroll => config.trackpad.scroll_speed,
            Slider::MouseTracking => config.mouse.tracking_speed,
            Slider::TrackpadTracking => config.trackpad.tracking_speed,
            Slider::LockAfter => config.lock.lock_after,
            Slider::ScreenOffAfter => config.lock.screen_off_after,
        })
    }

    fn caption(self, value: f64) -> String {
        match self {
            Slider::DockSize | Slider::DockMagnified => format!("{value:.0} px"),
            Slider::Output | Slider::Input | Slider::Brightness => format!("{:.0}%", value * 100.0),
            Slider::RepeatRate if value < 1.0 => "Off".into(),
            Slider::RepeatRate => format!("{value:.0} per second"),
            Slider::RepeatDelay | Slider::DoubleClick => format!("{value:.0} ms"),
            Slider::MouseScroll | Slider::TrackpadScroll => format!("{value:.2}x"),
            Slider::MouseTracking | Slider::TrackpadTracking => format!("{:+.0}%", value * 100.0),
            Slider::LockAfter | Slider::ScreenOffAfter if value < 1.0 => "Never".into(),
            Slider::LockAfter | Slider::ScreenOffAfter => format!("{value:.0} min"),
        }
    }

    /// Store a position between 0 and 1. System values come back as a request.
    pub fn set(self, config: &mut Config, t: f64) -> Option<Request> {
        let (min, max) = self.range();
        let value = min + (max - min) * t.clamp(0.0, 1.0);
        let twentieth = (value * 20.0).round() / 20.0;
        match self {
            Slider::DockSize => config.dock.size = value.round(),
            Slider::DockMagnified => config.dock.magnified_size = value.round(),
            Slider::Output => return Some(Request::Output(value)),
            Slider::Input => return Some(Request::Input(value)),
            Slider::Brightness => return Some(Request::Brightness(value.max(0.01))),
            Slider::RepeatRate => config.keyboard.repeat_rate = value.round() as i32,
            Slider::RepeatDelay => config.keyboard.repeat_delay = (value / 10.0).round() as i32 * 10,
            Slider::MouseScroll => config.mouse.scroll_speed = twentieth,
            Slider::DoubleClick => config.mouse.double_click = (value / 10.0).round() * 10.0,
            Slider::TrackpadScroll => config.trackpad.scroll_speed = twentieth,
            Slider::MouseTracking => config.mouse.tracking_speed = twentieth,
            Slider::TrackpadTracking => config.trackpad.tracking_speed = twentieth,
            Slider::LockAfter => config.lock.lock_after = value.round(),
            Slider::ScreenOffAfter => config.lock.screen_off_after = value.round(),
        }
        None
    }
}

/// Buttons that open a menu of choices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Popup {
    DockPosition,
    DockHide,
    TitleAction,
    Layout,
    CapsLock,
    CommandKey,
    Scale,
}

/// Name, XKB layout and variant.
const LAYOUTS: [(&str, &str, &str); 15] = [
    ("System Default", "", ""),
    ("Belgian", "be", ""),
    ("British", "gb", ""),
    ("Canadian French", "ca", ""),
    ("Colemak", "us", "colemak"),
    ("Dvorak", "us", "dvorak"),
    ("French", "fr", ""),
    ("French (BÉPO)", "fr", "bepo"),
    ("German", "de", ""),
    ("Italian", "it", ""),
    ("Portuguese", "pt", ""),
    ("Spanish", "es", ""),
    ("Swiss French", "ch", "fr"),
    ("U.S.", "us", ""),
    ("U.S. International", "us", "intl"),
];

impl Popup {
    /// Label, action, and whether it is the current choice.
    pub fn choices(self, config: &Config) -> Vec<(String, Action, bool)> {
        fn list<T: Copy + PartialEq>(
            options: &[(&str, T)],
            current: T,
            action: fn(T) -> Action,
        ) -> Vec<(String, Action, bool)> {
            options
                .iter()
                .map(|(name, value)| (name.to_string(), action(*value), *value == current))
                .collect()
        }
        match self {
            Popup::DockPosition => list(
                &[
                    ("Left", DockPosition::Left),
                    ("Bottom", DockPosition::Bottom),
                    ("Right", DockPosition::Right),
                ],
                config.dock.position,
                Action::DockPosition,
            ),
            Popup::DockHide => list(
                &[
                    ("Never", DockHide::Never),
                    ("Always", DockHide::Always),
                    ("Avoid Windows", DockHide::Avoid),
                ],
                config.dock.hide,
                Action::DockHide,
            ),
            Popup::TitleAction => list(
                &[
                    ("Zoom", TitleAction::Zoom),
                    ("Minimize", TitleAction::Minimize),
                    ("Do Nothing", TitleAction::Nothing),
                ],
                config.dock.title_double_click,
                Action::TitleAction,
            ),
            Popup::CapsLock => list(
                &[
                    ("Caps Lock", CapsLock::CapsLock),
                    ("Control", CapsLock::Control),
                    ("Escape", CapsLock::Escape),
                    ("No Action", CapsLock::Nothing),
                ],
                config.keyboard.caps_lock,
                Action::CapsLock,
            ),
            Popup::CommandKey => list(
                &[("Super", CommandKey::Super), ("Alt", CommandKey::Alt)],
                config.command(),
                Action::CommandKey,
            ),
            Popup::Scale => list(&[("1x", 1), ("2x", 2), ("3x", 3)], config.scale, Action::Scale),
            Popup::Layout => {
                let keyboard = &config.keyboard;
                LAYOUTS
                    .iter()
                    .map(|(name, layout, variant)| {
                        let current = keyboard.layout == *layout && keyboard.variant == *variant;
                        (name.to_string(), Action::Layout(layout, variant), current)
                    })
                    .collect()
            }
        }
    }

    fn value(self, config: &Config) -> String {
        self.choices(config)
            .into_iter()
            .find(|(.., current)| *current)
            .map(|(name, ..)| name)
            // A layout written by hand in the config file.
            .unwrap_or_else(|| format!("{} {}", config.keyboard.layout, config.keyboard.variant))
    }
}

#[derive(Clone, Debug)]
enum Control {
    Close,
    Nav(Page),
    Group,
    Rule,
    Label(String),
    Value(String),
    Heading(&'static str),
    Note(&'static str),
    Button(&'static str, Action),
    Switch(Switch, bool),
    Slider(Slider, f64),
    Popup(Popup, String),
    Mode(bool),
    Accent(usize),
    Plain(&'static str),
    Picture(String),
}

struct Widget {
    rect: RectF,
    control: Control,
}

pub enum SettingsHit {
    Action(Action),
    Slider(Slider),
    /// Bottom right corner of the button, on screen.
    Popup(Popup, (f64, f64)),
    Page(Page),
    Close,
    /// Header or empty area, moves the window.
    Drag,
}

/// Stacks groups of rows on the right side of the window.
struct Rows<'a> {
    view: &'a View<'a>,
    widgets: Vec<Widget>,
    y: f64,
}

impl Rows<'_> {
    const X: f64 = SIDEBAR + 20.0;
    const W: f64 = WIDTH - SIDEBAR - 40.0;
    const PAD: f64 = 10.0;

    fn push(&mut self, rect: RectF, control: Control) {
        self.widgets.push(Widget { rect, control });
    }

    fn space(&mut self) {
        self.y += 16.0;
    }

    fn heading(&mut self, text: &'static str) {
        self.push(RectF::new(Self::X + Self::PAD, self.y, Self::W, 20.0), Control::Heading(text));
        self.y += 26.0;
    }

    /// Push button at the right end of the heading that follows.
    fn button(&mut self, label: &'static str, action: Action) {
        let w = self.view.fonts.measure(label, 13.0, Weight::Regular).ceil() + 24.0;
        let r = RectF::new(Self::X + Self::W - w, self.y - 2.0, w, 22.0);
        self.push(r, Control::Button(label, action));
    }

    fn note(&mut self, text: &'static str) {
        self.push(
            RectF::new(Self::X + Self::PAD, self.y + 6.0, Self::W - 2.0 * Self::PAD, 16.0),
            Control::Note(text),
        );
        self.y += 26.0;
    }

    /// Background for the next `rows` rows.
    fn group(&mut self, rows: usize, height: f64) {
        self.push(RectF::new(Self::X, self.y, Self::W, rows as f64 * height), Control::Group);
        for i in 1..rows {
            let y = self.y + i as f64 * height;
            self.push(RectF::new(Self::X + Self::PAD, y, Self::W - 2.0 * Self::PAD, 1.0), Control::Rule);
        }
    }

    /// Adds the label and returns the full row.
    fn row(&mut self, label: &str, height: f64) -> RectF {
        let r = RectF::new(Self::X + Self::PAD, self.y, Self::W - 2.0 * Self::PAD, height);
        self.push(r, Control::Label(label.into()));
        self.y += height;
        r
    }

    fn value(&mut self, label: &str, value: impl Into<String>) {
        let r = self.row(label, ROW);
        let left = r.x + 150.0;
        self.push(RectF::new(left, r.y, r.x + r.w - left, r.h), Control::Value(value.into()));
    }

    fn switch(&mut self, label: &str, switch: Switch, on: Option<bool>) {
        let Some(on) = on else {
            return self.value(label, "Not available");
        };
        let r = self.row(label, ROW);
        // A bit larger than what is drawn, easier to hit.
        self.push(
            RectF::new(r.x + r.w - 30.0, r.y + 7.0, 34.0, 24.0),
            Control::Switch(switch, on),
        );
    }

    fn slider(&mut self, label: &str, slider: Slider) {
        let Some(value) = slider.value(self.view) else {
            return self.value(label, "Not available");
        };
        let r = self.row(label, ROW);
        let left = r.x + r.w - 170.0;
        self.push(
            RectF::new(left - 110.0, r.y, 100.0, r.h),
            Control::Value(slider.caption(value)),
        );
        self.push(RectF::new(left, r.y + 7.0, 170.0, 24.0), Control::Slider(slider, value));
    }

    fn popup(&mut self, label: &str, popup: Popup) {
        let value = popup.value(self.view.config);
        let r = self.row(label, ROW);
        let w = self.view.fonts.measure(&value, 13.0, Weight::Regular).ceil() + 32.0;
        self.push(
            RectF::new(r.x + r.w - w, r.y + 8.0, w, 22.0),
            Control::Popup(popup, value),
        );
    }

    /// Previews in rows of four.
    fn previews(&mut self, controls: Vec<Control>) {
        const COLUMNS: usize = 4;
        const GAP: f64 = 10.0;
        let w = (Self::W - 2.0 * Self::PAD - GAP * (COLUMNS - 1) as f64) / COLUMNS as f64;
        let h = (w / 1.606).round();
        let rows = controls.len().div_ceil(COLUMNS);
        self.group(1, rows as f64 * (h + GAP) + GAP);
        for (i, control) in controls.into_iter().enumerate() {
            let x = Self::X + Self::PAD + (i % COLUMNS) as f64 * (w + GAP);
            let y = self.y + GAP + (i / COLUMNS) as f64 * (h + GAP);
            self.push(RectF::new(x, y, w, h), control);
        }
        self.y += rows as f64 * (h + GAP) + GAP;
    }
}

fn widgets(page: Page, view: &View) -> Vec<Widget> {
    let config = view.config;
    let status = view.status;
    let mut rows = Rows {
        view,
        widgets: vec![Widget {
            rect: RectF::new(13.0, 15.0, 14.0, 14.0),
            control: Control::Close,
        }],
        y: HEADER,
    };

    let mut y = HEADER - 4.0;
    for group in GROUPS {
        for (target, ..) in group {
            rows.push(RectF::new(10.0, y, SIDEBAR - 20.0, NAV), Control::Nav(*target));
            y += NAV;
        }
        y += 12.0;
    }

    match page {
        Page::Wifi => {
            rows.group(2, ROW);
            rows.switch("Wi-Fi", Switch::Wifi, status.wifi);
            rows.value("Network", status.network.as_deref().unwrap_or("Not connected"));
            rows.note(if view.session {
                "Run nmtui in a terminal to join a network."
            } else {
                "Networks are joined from the host session."
            });
        }
        Page::Bluetooth => {
            rows.group(1, ROW);
            rows.switch("Bluetooth", Switch::Bluetooth, status.bluetooth);
            rows.note(if view.session {
                "Run bluetoothctl in a terminal to pair a device."
            } else {
                "Devices are paired from the host session."
            });
        }
        Page::About => {
            rows.group(3, ROW);
            rows.value("Chip", view.machine.chip.as_str());
            rows.value("Memory", view.machine.memory.as_str());
            rows.value("Kernel", view.machine.kernel.as_str());
            rows.space();
            rows.group(3, ROW);
            rows.value("openquartzcomp", env!("CARGO_PKG_VERSION"));
            rows.value("Toolkit", "Smithay 0.7");
            rows.value("Session", if view.session { "Login session" } else { "Nested window" });
        }
        Page::Accessibility => {
            let access = &config.accessibility;
            rows.group(2, ROW);
            rows.switch("Reduce transparency", Switch::ReduceTransparency, Some(access.reduce_transparency));
            rows.switch("Reduce motion", Switch::ReduceMotion, Some(access.reduce_motion));
        }
        Page::Appearance => {
            rows.group(1, 86.0);
            let r = rows.row("Appearance", 86.0);
            for (i, dark) in [false, true].into_iter().enumerate() {
                let x = r.x + r.w - 160.0 + i as f64 * 84.0;
                rows.push(RectF::new(x, r.y + 10.0, 76.0, 68.0), Control::Mode(dark));
            }
            rows.space();
            rows.group(1, ROW);
            let r = rows.row("Accent color", ROW);
            for i in 0..ACCENTS.len() {
                let x = r.x + r.w - (ACCENTS.len() - i) as f64 * 24.0 + 2.0;
                rows.push(RectF::new(x, r.y + 8.0, 22.0, 22.0), Control::Accent(i));
            }
        }
        Page::Dock => {
            let dock = &config.dock;
            rows.heading("Dock");
            rows.group(6, ROW);
            rows.slider("Size", Slider::DockSize);
            rows.switch("Magnification", Switch::Magnification, Some(dock.magnification));
            rows.slider("Magnified size", Slider::DockMagnified);
            rows.popup("Position on screen", Popup::DockPosition);
            rows.popup("Hide the Dock", Popup::DockHide);
            rows.switch("Show indicators for open applications", Switch::Indicators, Some(dock.indicators));
            rows.space();
            rows.heading("Windows");
            rows.group(1, ROW);
            rows.popup("Double-click a window's title bar to", Popup::TitleAction);
        }
        Page::Displays => {
            rows.group(4, ROW);
            rows.value("Resolution", format!("{} x {}", view.pixels.0, view.pixels.1));
            rows.value("Refresh rate", format!("{:.0} Hz", view.refresh as f64 / 1000.0));
            rows.popup("Scale", Popup::Scale);
            rows.slider("Brightness", Slider::Brightness);
            rows.note(if view.session {
                "One display is used at a time. Pick it with \"display\" in the config file."
            } else {
                "The resolution follows the size of the host window."
            });
        }
        Page::LockScreen => {
            rows.group(2, ROW);
            if view.session {
                rows.slider("Lock after", Slider::LockAfter);
                rows.slider("Turn display off after", Slider::ScreenOffAfter);
                rows.note("Videos and calls keep the display on while they are visible.");
            } else {
                rows.value("Lock after", "Managed by host");
                rows.value("Turn display off after", "Managed by host");
            }
        }
        Page::Wallpaper => {
            rows.heading("Colors");
            rows.previews(wallpaper::PLAIN.iter().map(|(id, ..)| Control::Plain(id)).collect());
            rows.space();
            rows.button("Add Picture…", Action::AddPictures);
            rows.heading("Pictures");
            if view.gallery.pictures.is_empty() {
                rows.note("Any PNG, JPEG or WebP file will do.");
            } else {
                rows.previews(view.gallery.pictures.iter().cloned().map(Control::Picture).collect());
            }
        }
        Page::Sound => {
            rows.heading("Output");
            rows.group(2, ROW);
            rows.slider("Output volume", Slider::Output);
            rows.switch("Mute", Switch::Mute, status.output.map(|v| v.muted));
            rows.space();
            rows.heading("Input");
            rows.group(1, ROW);
            rows.slider("Input volume", Slider::Input);
        }
        Page::Keyboard => {
            rows.group(2, ROW);
            rows.slider("Key repeat rate", Slider::RepeatRate);
            rows.slider("Delay until repeat", Slider::RepeatDelay);
            rows.space();
            rows.group(3, ROW);
            rows.popup("Layout", Popup::Layout);
            rows.popup("Caps Lock key", Popup::CapsLock);
            rows.popup("Command key", Popup::CommandKey);
        }
        Page::Shortcuts => {
            let list = [
                ("Spotlight", "⌘ Space"),
                ("Switch application", "⌘ Tab"),
                ("Next window of the application", "⌘ key above Tab"),
                ("Mission Control", "⌃ ↑  or  F3"),
                ("Close window", "⌘ W"),
                ("Quit application", "⌘ Q"),
                ("Minimize", "⌘ M"),
                ("Hide application", "⌘ H"),
                ("Hide others", "⇧ ⌘ H"),
                ("Full screen", "⌃ ⌘ F"),
                ("Left half, right half, fill, restore", "⇧ ⌘ ← → ↑ ↓"),
                ("Previous or next desktop", "⌃ ⌘ ← →"),
                ("Same, with the window", "⌃ ⇧ ⌘ ← →"),
                ("Show or hide the Dock", "⇧ ⌘ D"),
                ("Screenshot, of an area", "⇧ ⌘ 3, 4"),
                ("Lock screen", "⌃ ⌘ Q"),
                (if view.session { "Log out" } else { "Quit openquartzcomp" }, "⌃ ⇧ ⌫"),
            ];
            let height = 25.0;
            rows.group(list.len(), height);
            for (label, keys) in list {
                let r = rows.row(label, height);
                rows.push(r, Control::Value(keys.into()));
            }
            rows.note(match config.command() {
                CommandKey::Super => "⌘ is the Super key. Change it in Keyboard.",
                CommandKey::Alt => "⌘ is the Alt key. Change it in Keyboard.",
            });
        }
        Page::Mouse => {
            let mouse = &config.mouse;
            rows.group(4, ROW);
            rows.switch("Natural scrolling", Switch::MouseNatural, Some(mouse.natural_scroll));
            rows.slider("Scrolling speed", Slider::MouseScroll);
            rows.slider("Double-click speed", Slider::DoubleClick);
            rows.switch("Swap left and right buttons", Switch::MouseSwap, Some(mouse.swap_buttons));
            rows.space();
            rows.group(1, ROW);
            if view.session {
                rows.slider("Tracking speed", Slider::MouseTracking);
            } else {
                rows.value("Tracking speed", "Managed by host");
                rows.note("Natural scrolling adds to the setting of the host session.");
            }
        }
        Page::Trackpad => {
            let trackpad = &config.trackpad;
            rows.group(2, ROW);
            rows.switch("Natural scrolling", Switch::TrackpadNatural, Some(trackpad.natural_scroll));
            rows.slider("Scrolling speed", Slider::TrackpadScroll);
            rows.space();
            rows.group(3, ROW);
            if view.session {
                rows.slider("Tracking speed", Slider::TrackpadTracking);
                rows.switch("Tap to click", Switch::TapToClick, Some(trackpad.tap_to_click));
                rows.switch(
                    "Secondary click with two fingers",
                    Switch::TwoFingerClick,
                    Some(trackpad.two_finger_click),
                );
                rows.note("Swipe with three fingers to change desktop, or up for Mission Control.");
            } else {
                for label in ["Tracking speed", "Tap to click", "Secondary click"] {
                    rows.value(label, "Managed by host");
                }
                rows.note("Natural scrolling adds to the setting of the host session.");
            }
        }
    }
    rows.widgets
}

/// Everything that changes the look of the window.
type Key = (Page, Config, Status, (i32, i32), i32, usize);

pub struct Settings {
    pub page: Page,
    pub pos: (f64, f64),
    pub layer: Layer,
    pub glass: Glass,
    pub shadow: Shadow,
    key: Option<Key>,
}

impl Settings {
    pub fn new(page: Page, screen: (f64, f64), scale: i32) -> Self {
        Self {
            page,
            pos: (
                ((screen.0 - WIDTH) / 2.0).round(),
                ((screen.1 - HEIGHT) / 2.4).round().max(40.0),
            ),
            layer: Layer::new(scale),
            glass: Glass::default(),
            shadow: Shadow::default(),
            key: None,
        }
    }

    pub fn rect(&self) -> RectF {
        RectF::new(self.pos.0, self.pos.1, WIDTH, HEIGHT)
    }

    pub fn hit(&self, view: &View, pos: (f64, f64)) -> SettingsHit {
        let local = (pos.0 - self.pos.0, pos.1 - self.pos.1);
        for widget in widgets(self.page, view) {
            let r = widget.rect;
            if !r.contains(local) {
                continue;
            }
            return match widget.control {
                Control::Close => SettingsHit::Close,
                Control::Nav(page) => SettingsHit::Page(page),
                Control::Button(_, action) => SettingsHit::Action(action),
                Control::Switch(switch, _) => SettingsHit::Action(Action::Toggle(switch)),
                Control::Slider(slider, _) => SettingsHit::Slider(slider),
                Control::Popup(popup, _) => {
                    SettingsHit::Popup(popup, (self.pos.0 + r.x + r.w, self.pos.1 + r.y + r.h + 2.0))
                }
                Control::Mode(dark) => SettingsHit::Action(Action::Dark(dark)),
                Control::Accent(i) => SettingsHit::Action(Action::Accent(i)),
                Control::Plain(id) => SettingsHit::Action(Action::Wallpaper(id.into())),
                Control::Picture(path) => SettingsHit::Action(Action::Wallpaper(path)),
                Control::Group
                | Control::Rule
                | Control::Label(_)
                | Control::Value(_)
                | Control::Heading(_)
                | Control::Note(_) => continue,
            };
        }
        SettingsHit::Drag
    }

    /// Slider position for a pointer position, 0 to 1.
    pub fn slider_value(&self, view: &View, slider: Slider, x: f64) -> Option<f64> {
        widgets(self.page, view).iter().find_map(|w| match w.control {
            Control::Slider(s, _) if s == slider => {
                let track = track(w.rect);
                Some((x - self.pos.0 - track.x) / track.w)
            }
            _ => None,
        })
    }

    pub fn update(&mut self, theme: &Theme, view: &View) {
        let key = Some((
            self.page,
            view.config.clone(),
            view.status.clone(),
            view.pixels,
            view.refresh,
            view.gallery.ready(),
        ));
        if self.key == key {
            return;
        }
        let page = self.page;
        self.layer.paint(view.fonts, WIDTH as i32, HEIGHT as i32, |c| {
            // The sidebar stays clear, its material is drawn behind the layer.
            let pane = RectF::new(SIDEBAR, 0.0, WIDTH - SIDEBAR, HEIGHT);
            c.fill(pane, WINDOW_RADIUS, theme.window);
            c.fill(RectF::new(SIDEBAR, 0.0, 20.0, HEIGHT), 0.0, theme.window);
            c.fill(RectF::new(SIDEBAR, 0.0, 1.0, HEIGHT), 0.0, theme.separator);

            let header = RectF::new(SIDEBAR + 20.0, 0.0, 400.0, HEADER);
            c.text(entry(page).1, header, Align::Left, 15.0, Weight::Semibold, theme.text);
            for widget in widgets(page, view) {
                draw_widget(c, theme, view, page, &widget);
            }
        });
        self.key = key;
    }
}

fn track(r: RectF) -> RectF {
    RectF::new(r.x + 9.0, r.y + r.h / 2.0 - 2.0, r.w - 18.0, 4.0)
}

/// Accent border around the selected preview.
fn selection(c: &mut Canvas, r: RectF, theme: &Theme) {
    c.outline(r.inset(-3.0), 8.0, 2.5, theme.accent);
}

fn draw_widget(c: &mut Canvas, theme: &Theme, view: &View, page: Page, widget: &Widget) {
    let r = widget.rect;
    match &widget.control {
        Control::Close => {
            let (x, y) = r.center();
            draw_light(c, (x, y), Light::Close, true, false, theme);
            // This window can only be closed.
            draw_light(c, (x + 20.0, y), Light::Minimize, false, false, theme);
            draw_light(c, (x + 40.0, y), Light::Zoom, false, false, theme);
        }
        Control::Nav(target) => {
            let active = *target == page;
            if active {
                c.fill(r, 5.0, theme.accent);
            }
            let (_, name, glyph, color) = entry(*target);
            let tile = RectF::new(r.x + 8.0, r.y + 4.0, 20.0, 20.0);
            c.fill(tile, 5.0, color);
            c.glyph(glyph, tile.center(), 14.0, WHITE);
            let label = RectF::new(r.x + 35.0, r.y, r.w - 43.0, r.h);
            let fg = if active { WHITE } else { theme.text };
            c.text(name, label, Align::Left, 13.0, Weight::Regular, fg);
        }
        Control::Group => {
            c.fill(r, 6.0, theme.group);
            c.outline(r, 6.0, 1.0, with_alpha(theme.text, 16));
        }
        Control::Rule => c.fill(r, 0.0, theme.separator),
        Control::Label(text) => c.text(text, r, Align::Left, 13.0, Weight::Regular, theme.text),
        Control::Value(text) => c.text(text, r, Align::Right, 13.0, Weight::Regular, theme.secondary),
        Control::Heading(text) => c.text(text, r, Align::Left, 13.0, Weight::Semibold, theme.text),
        Control::Note(text) => c.text(text, r, Align::Left, 11.0, Weight::Regular, theme.secondary),
        Control::Button(label, _) => {
            c.fill(r, 5.0, theme.control);
            c.text(label, r, Align::Center, 13.0, Weight::Regular, theme.text);
        }
        Control::Switch(_, on) => {
            let (cx, cy) = r.center();
            let body = RectF::new(cx - 13.0, cy - 7.5, 26.0, 15.0);
            c.fill(body, 7.5, if *on { theme.accent } else { theme.control });
            let x = if *on { body.x + body.w - 7.5 } else { body.x + 7.5 };
            c.circle(x, cy + 0.5, 6.7, [0, 0, 0, 40]);
            c.circle(x, cy, 6.5, WHITE);
        }
        Control::Slider(slider, value) => {
            let (min, max) = slider.range();
            let t = ((value - min) / (max - min)).clamp(0.0, 1.0);
            let line = track(r);
            c.fill(line, 2.0, theme.control);
            c.fill(RectF::new(line.x, line.y, line.w * t, line.h), 2.0, theme.accent);
            let (x, y) = (line.x + line.w * t, line.y + 2.0);
            c.circle(x, y + 0.5, 8.8, [0, 0, 0, 56]);
            c.circle(x, y, 8.3, WHITE);
        }
        Control::Popup(_, value) => {
            let chip = RectF::new(r.x + r.w - 18.0, r.y + 2.0, 18.0, 18.0);
            c.fill(chip, 5.0, theme.control);
            c.glyph(glyphs::UP_DOWN, chip.center(), 13.0, theme.text);
            let label = RectF::new(r.x, r.y, r.w - 24.0, r.h);
            c.text(value, label, Align::Right, 13.0, Weight::Regular, theme.text);
        }
        Control::Mode(dark) => {
            let image = RectF::new(r.x + 4.0, r.y + 2.0, 68.0, 44.0);
            wallpaper::draw_plain(c, image, 5.0, "blue", *dark);
            let (window, line): (Rgba, Rgba) = if *dark {
                ([44, 44, 44, 255], [255, 255, 255, 60])
            } else {
                ([250, 250, 250, 255], [0, 0, 0, 50])
            };
            let mini = RectF::new(image.x + 14.0, image.y + 11.0, 54.0, 33.0);
            c.fill(mini, 4.0, window);
            for (i, light) in [Light::Close, Light::Minimize, Light::Zoom].into_iter().enumerate() {
                let color = match light {
                    Light::Close => crate::theme::RED,
                    Light::Minimize => crate::theme::YELLOW,
                    Light::Zoom => crate::theme::GREEN,
                };
                c.circle(mini.x + 6.0 + i as f64 * 5.0, mini.y + 6.0, 1.7, color);
            }
            c.fill(RectF::new(mini.x + 5.0, mini.y + 14.0, 32.0, 3.0), 1.5, line);
            c.fill(RectF::new(mini.x + 5.0, mini.y + 21.0, 22.0, 3.0), 1.5, line);
            let active = theme.dark == *dark;
            if active {
                selection(c, image, theme);
            }
            let (fg, weight) = if active {
                (theme.text, Weight::Semibold)
            } else {
                (theme.secondary, Weight::Regular)
            };
            let label = RectF::new(r.x, r.y + 51.0, r.w, 16.0);
            c.text(if *dark { "Dark" } else { "Light" }, label, Align::Center, 11.0, weight, fg);
        }
        Control::Accent(i) => {
            let (x, y) = r.center();
            c.circle(x, y, 8.0, ACCENTS[*i].1);
            c.ring(x, y, 7.75, 0.5, [0, 0, 0, 40]);
            if view.config.appearance.accent == *i {
                c.circle(x, y, 3.0, WHITE);
            }
        }
        Control::Plain(id) => {
            wallpaper::draw_plain(c, r, 5.0, id, theme.dark);
            if view.config.appearance.wallpaper == *id {
                selection(c, r, theme);
            }
        }
        Control::Picture(path) => {
            c.fill(r, 0.0, theme.control);
            view.gallery.draw(c, path, r);
            if view.config.appearance.wallpaper == *path {
                selection(c, r, theme);
            }
        }
    }
}
