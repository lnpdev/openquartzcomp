//! User settings, stored in ~/.config/openquartzcomp/config.toml.

use std::{fs, path::PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CommandKey {
    Super,
    Alt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DockPosition {
    Left,
    Bottom,
    Right,
}

/// When the dock gets out of the way.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DockHide {
    Never,
    Always,
    /// Only while the active window is over its spot.
    Avoid,
}

/// What a double click on a title bar does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TitleAction {
    Zoom,
    Minimize,
    Nothing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CapsLock {
    CapsLock,
    Control,
    Escape,
    Nothing,
}

impl CapsLock {
    /// XKB option for this choice.
    pub fn option(self) -> Option<String> {
        match self {
            CapsLock::CapsLock => None,
            CapsLock::Control => Some("ctrl:nocaps".into()),
            CapsLock::Escape => Some("caps:escape".into()),
            CapsLock::Nothing => Some("caps:none".into()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Key that plays the role of Command.
    pub command_key: CommandKey,
    /// Integer output scale, 1 or 2.
    pub scale: i32,
    /// Font family, or "auto" for San Francisco when installed, else Inter.
    pub font: String,
    /// Icon theme, or "auto" for the icons that come with the apps.
    pub icon_theme: String,
    /// Command used for desktop entries that need a terminal.
    pub terminal: String,
    /// Screen to use, such as "HDMI-A-1", or "auto". Login session only.
    pub display: String,
    /// Number of desktops.
    pub spaces: usize,
    /// Commands to run when the login session starts.
    pub autostart: Vec<String>,
    pub appearance: Appearance,
    pub accessibility: Accessibility,
    pub dock: DockConfig,
    pub keyboard: KeyboardConfig,
    pub mouse: MouseConfig,
    pub trackpad: TrackpadConfig,
    pub lock: LockConfig,
    /// Set from the command line, never written to disk.
    #[serde(skip)]
    pub command_override: Option<CommandKey>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub dark: bool,
    /// Index into `theme::ACCENTS`.
    pub accent: usize,
    /// Id of a built-in color, or a path to a PNG, JPEG or WebP file.
    pub wallpaper: String,
    /// Pictures added from System Settings, newest first.
    pub pictures: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Accessibility {
    pub reduce_transparency: bool,
    pub reduce_motion: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DockConfig {
    pub position: DockPosition,
    pub size: f64,
    pub magnification: bool,
    pub magnified_size: f64,
    pub hide: DockHide,
    /// Older files have this instead of `hide`.
    #[serde(skip_serializing)]
    autohide: Option<bool>,
    /// Dots next to running apps.
    pub indicators: bool,
    pub title_double_click: TitleAction,
    /// Desktop entry ids, in display order.
    pub pinned: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyboardConfig {
    /// XKB layout such as "fr". Empty means the system default.
    pub layout: String,
    pub variant: String,
    pub caps_lock: CapsLock,
    /// Repeats per second, 0 turns repeat off.
    pub repeat_rate: i32,
    /// Milliseconds before a held key repeats.
    pub repeat_delay: i32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MouseConfig {
    /// In a nested session this comes on top of the host setting.
    pub natural_scroll: bool,
    pub scroll_speed: f64,
    pub swap_buttons: bool,
    /// Longest time between two clicks, in milliseconds.
    pub double_click: f64,
    /// From -1 to 1. Login session only.
    pub tracking_speed: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackpadConfig {
    pub natural_scroll: bool,
    pub scroll_speed: f64,
    /// From -1 to 1. This and the next two only count in a login session.
    pub tracking_speed: f64,
    pub tap_to_click: bool,
    /// Click with two fingers for a secondary click, instead of in the corner.
    pub two_finger_click: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LockConfig {
    /// Any client of the ext-session-lock protocol. It has to return, or to
    /// stay in the background, once the screen is locked.
    pub command: String,
    /// Minutes without input before locking, 0 for never.
    pub lock_after: f64,
    /// Minutes without input before the screen turns off, 0 for never.
    pub screen_off_after: f64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            command_key: CommandKey::Super,
            scale: 1,
            font: "auto".into(),
            icon_theme: "auto".into(),
            terminal: "ghostty -e".into(),
            display: "auto".into(),
            spaces: 4,
            autostart: Vec::new(),
            appearance: Appearance::default(),
            accessibility: Accessibility::default(),
            dock: DockConfig::default(),
            keyboard: KeyboardConfig::default(),
            mouse: MouseConfig::default(),
            trackpad: TrackpadConfig::default(),
            lock: LockConfig::default(),
            command_override: None,
        }
    }
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            dark: false,
            accent: 0,
            wallpaper: "blue".into(),
            pictures: Vec::new(),
        }
    }
}

impl Default for DockConfig {
    fn default() -> Self {
        Self {
            position: DockPosition::Bottom,
            size: 52.0,
            magnification: true,
            magnified_size: 88.0,
            hide: DockHide::Never,
            autohide: None,
            indicators: true,
            title_double_click: TitleAction::Zoom,
            pinned: Vec::new(),
        }
    }
}

impl Default for KeyboardConfig {
    fn default() -> Self {
        Self {
            layout: String::new(),
            variant: String::new(),
            caps_lock: CapsLock::CapsLock,
            repeat_rate: 30,
            repeat_delay: 300,
        }
    }
}

impl Default for MouseConfig {
    fn default() -> Self {
        Self {
            natural_scroll: false,
            scroll_speed: 1.0,
            swap_buttons: false,
            double_click: 400.0,
            tracking_speed: 0.0,
        }
    }
}

impl Default for TrackpadConfig {
    fn default() -> Self {
        Self {
            natural_scroll: false,
            scroll_speed: 1.0,
            tracking_speed: 0.0,
            tap_to_click: true,
            two_finger_click: true,
        }
    }
}

impl Default for LockConfig {
    fn default() -> Self {
        Self {
            command: "swaylock -f -c 1c1c1e".into(),
            lock_after: 10.0,
            screen_off_after: 15.0,
        }
    }
}

impl Config {
    /// Command key in effect for this run.
    pub fn command(&self) -> CommandKey {
        self.command_override.unwrap_or(self.command_key)
    }

    fn path() -> PathBuf {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config"));
        base.join("openquartzcomp/config.toml")
    }

    /// Returns the config and whether this is the first run.
    pub fn load() -> (Self, bool) {
        let path = Self::path();
        let Ok(text) = fs::read_to_string(&path) else {
            return (Self::default(), true);
        };
        match toml::from_str::<Self>(&text) {
            Ok(mut config) => {
                config.migrate();
                config.sanitize();
                (config, false)
            }
            Err(err) => {
                // Keep the broken file around, the next save would overwrite it.
                let backup = path.with_extension("toml.broken");
                let _ = fs::copy(&path, &backup);
                tracing::error!("invalid config, using defaults (copy kept at {}): {err}", backup.display());
                (Self::default(), false)
            }
        }
    }

    /// Files from the first draft are recognized by their crystal wallpapers,
    /// which are gone, and hold its old default font, icons and accent list.
    fn migrate(&mut self) {
        if self.dock.autohide.take() == Some(true) {
            self.dock.hide = DockHide::Always;
        }
        if !["rose", "smoky", "citrine"].contains(&self.appearance.wallpaper.as_str()) {
            return;
        }
        self.appearance.wallpaper = Appearance::default().wallpaper;
        if self.font == "Inter" {
            self.font = "auto".into();
        }
        if self.icon_theme == "Adwaita" {
            self.icon_theme = "auto".into();
        }
        // Blue, Teal, Green, Amber, Red, Graphite
        self.appearance.accent = [0, 0, 6, 4, 3, 7].get(self.appearance.accent).copied().unwrap_or(0);
    }

    fn sanitize(&mut self) {
        self.scale = self.scale.clamp(1, 3);
        self.dock.size = self.dock.size.clamp(32.0, 96.0);
        self.dock.magnified_size = self.dock.magnified_size.clamp(48.0, 128.0);
        self.appearance.accent = self.appearance.accent.min(crate::theme::ACCENTS.len() - 1);
        self.keyboard.repeat_rate = self.keyboard.repeat_rate.clamp(0, 60);
        self.keyboard.repeat_delay = self.keyboard.repeat_delay.clamp(150, 1000);
        self.mouse.scroll_speed = self.mouse.scroll_speed.clamp(0.25, 3.0);
        self.mouse.double_click = self.mouse.double_click.clamp(200.0, 900.0);
        self.trackpad.scroll_speed = self.trackpad.scroll_speed.clamp(0.25, 3.0);
        self.mouse.tracking_speed = self.mouse.tracking_speed.clamp(-1.0, 1.0);
        self.trackpad.tracking_speed = self.trackpad.tracking_speed.clamp(-1.0, 1.0);
        self.lock.lock_after = self.lock.lock_after.max(0.0);
        self.lock.screen_off_after = self.lock.screen_off_after.max(0.0);
        self.spaces = self.spaces.clamp(1, 9);
    }

    pub fn save(&self) {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        match toml::to_string_pretty(self) {
            Ok(text) => {
                if let Err(err) = fs::write(&path, text) {
                    tracing::warn!("could not save config: {err}");
                }
            }
            Err(err) => tracing::warn!("could not serialize config: {err}"),
        }
    }
}
