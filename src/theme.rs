//! Colors and metrics of the shell, following macOS Sequoia.

use crate::config::Config;

pub type Rgba = [u8; 4];

pub const MENUBAR_H: i32 = 24;
pub const TITLEBAR_H: i32 = 28;
pub const WINDOW_RADIUS: f64 = 10.0;

/// Traffic lights: diameter, left margin and distance between centers.
pub const LIGHT_D: f64 = 12.0;
pub const LIGHT_X: f64 = 8.0;
pub const LIGHT_STEP: f64 = 20.0;

pub const WHITE: Rgba = [255, 255, 255, 255];

pub const ACCENTS: [(&str, Rgba); 8] = [
    ("Blue", [0, 122, 255, 255]),
    ("Purple", [165, 80, 167, 255]),
    ("Pink", [247, 79, 158, 255]),
    ("Red", [255, 82, 87, 255]),
    ("Orange", [247, 130, 27, 255]),
    ("Yellow", [255, 198, 0, 255]),
    ("Green", [98, 186, 70, 255]),
    ("Graphite", [140, 140, 140, 255]),
];

pub const RED: Rgba = [255, 95, 87, 255];
pub const YELLOW: Rgba = [254, 188, 46, 255];
pub const GREEN: Rgba = [40, 200, 64, 255];

#[derive(Clone, Copy, PartialEq)]
pub struct Theme {
    pub dark: bool,
    pub accent: Rgba,
    pub text: Rgba,
    pub secondary: Rgba,
    pub tertiary: Rgba,
    pub window: Rgba,
    pub titlebar: Rgba,
    pub titlebar_idle: Rgba,
    /// Traffic lights of windows in the background.
    pub light_idle: Rgba,
    pub separator: Rgba,
    /// Resting fill of switches, slider tracks and popup buttons.
    pub control: Rgba,
    /// Grouped rows in the settings window.
    pub group: Rgba,
    pub tooltip: Rgba,
    /// Tints laid over the blurred content behind a surface.
    pub sidebar_tint: Rgba,
    pub dock_tint: Rgba,
    pub menu_tint: Rgba,
    pub panel_tint: Rgba,
    /// Thin inner line on translucent surfaces.
    pub edge: Rgba,
}

impl Theme {
    pub fn new(config: &Config) -> Self {
        let dark = config.appearance.dark;
        let accent = ACCENTS[config.appearance.accent.min(ACCENTS.len() - 1)].1;
        let mut theme = if dark {
            Self {
                dark,
                accent,
                text: [255, 255, 255, 217],
                secondary: [255, 255, 255, 140],
                tertiary: [255, 255, 255, 64],
                window: [30, 30, 30, 255],
                titlebar: [56, 56, 56, 255],
                titlebar_idle: [40, 40, 40, 255],
                light_idle: [88, 88, 88, 255],
                separator: [255, 255, 255, 26],
                control: [255, 255, 255, 46],
                group: [255, 255, 255, 11],
                tooltip: [54, 54, 54, 245],
                sidebar_tint: [40, 40, 40, 190],
                dock_tint: [38, 38, 38, 120],
                menu_tint: [40, 40, 40, 175],
                panel_tint: [36, 36, 36, 180],
                edge: [255, 255, 255, 38],
            }
        } else {
            Self {
                dark,
                accent,
                text: [0, 0, 0, 217],
                secondary: [0, 0, 0, 127],
                tertiary: [0, 0, 0, 66],
                window: [246, 246, 246, 255],
                titlebar: [236, 236, 236, 255],
                titlebar_idle: [246, 246, 246, 255],
                light_idle: [208, 208, 208, 255],
                separator: [0, 0, 0, 26],
                control: [0, 0, 0, 28],
                group: [0, 0, 0, 8],
                tooltip: [246, 246, 246, 245],
                sidebar_tint: [234, 234, 234, 190],
                dock_tint: [246, 246, 246, 100],
                menu_tint: [246, 246, 246, 175],
                panel_tint: [246, 246, 246, 185],
                edge: [255, 255, 255, 90],
            }
        };
        if config.accessibility.reduce_transparency {
            for tint in [
                &mut theme.sidebar_tint,
                &mut theme.dock_tint,
                &mut theme.menu_tint,
                &mut theme.panel_tint,
            ] {
                tint[3] = 255;
            }
        }
        theme
    }
}

pub fn with_alpha(c: Rgba, a: u8) -> Rgba {
    [c[0], c[1], c[2], a]
}
