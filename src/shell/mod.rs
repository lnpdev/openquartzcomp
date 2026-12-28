//! Everything the compositor draws itself: menu bar, dock, menus, panels.

pub mod banners;
pub mod dock;
pub mod menu;
pub mod menubar;
pub mod mission;
pub mod osd;
pub mod settings;
pub mod spotlight;
pub mod switcher;

use crate::{
    config::{CapsLock, CommandKey, DockHide, DockPosition, TitleAction},
    glass::Glass,
    wallpaper::{Gallery, Wallpaper},
    window::Place,
};

/// Settings that are either on or off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    Magnification,
    Indicators,
    MouseNatural,
    MouseSwap,
    TrackpadNatural,
    TapToClick,
    TwoFingerClick,
    ReduceTransparency,
    ReduceMotion,
    Mute,
    Wifi,
    Bluetooth,
}

/// Ways to end the session. All of them ask first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Power {
    LogOut,
    Restart,
    ShutDown,
}

/// Anything a menu item, a shortcut or a settings control can trigger.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Activate an app, or start it when it has no window.
    Open(String),
    OpenNew(String),
    QuitApp(String),
    HideApp(String),
    HideOthers(String),
    ShowAll,
    OpenTrash,

    Focus(u64),
    Close(u64),
    Minimize(u64),
    Zoom(u64),
    Fullscreen(u64),
    Place(u64, Place),
    /// Back to the size from before `Place` or `Zoom`.
    Restore(u64),
    CycleWindows,

    /// Desktop to show, counted from 0.
    Desk(usize),
    /// Previous or next desktop. With true, the active window comes along.
    StepDesk(i32, bool),
    /// Move a window to a desktop and follow it.
    SendToDesk(u64, usize),

    Pin(String),
    Unpin(String),

    Toggle(Switch),
    DockPosition(DockPosition),
    DockHide(DockHide),
    TitleAction(TitleAction),
    Dark(bool),
    Accent(usize),
    Wallpaper(String),
    /// Open the file picker.
    AddPictures,
    /// XKB layout and variant.
    Layout(&'static str, &'static str),
    CapsLock(CapsLock),
    CommandKey(CommandKey),
    Scale(i32),

    /// Media keys, by a fraction of the full range.
    Volume(f64),
    Brightness(f64),

    Settings(settings::Page),
    Spotlight,
    Mission,
    /// The whole screen, or an area picked with the pointer.
    Screenshot { area: bool },

    Lock,
    Sleep,
    AskPower(Power),
    Power(Power),
    /// Closes the menu it is in.
    Cancel,
    Exit,
}

pub struct Shell {
    pub wallpaper: Wallpaper,
    pub gallery: Gallery,
    pub menubar: menubar::Menubar,
    pub dock: dock::Dock,
    pub menu: Option<menu::Menu>,
    pub spotlight: Option<spotlight::Spotlight>,
    pub switcher: Option<switcher::Switcher>,
    pub settings: Option<settings::Settings>,
    /// The same window, put away until the file picker closes.
    pub settings_aside: Option<settings::Settings>,
    pub mission: mission::Mission,
    pub osd: osd::Osd,
    pub banners: banners::Banners,
    /// Where a dragged window would land.
    pub snap: Glass,
}

impl Shell {
    pub fn new(scale: i32) -> Self {
        Self {
            wallpaper: Wallpaper::new(scale),
            gallery: Gallery::default(),
            menubar: menubar::Menubar::new(scale),
            dock: dock::Dock::new(scale),
            menu: None,
            spotlight: None,
            switcher: None,
            settings: None,
            settings_aside: None,
            mission: mission::Mission::new(scale),
            osd: osd::Osd::new(scale),
            banners: banners::Banners::default(),
            snap: Glass::default(),
        }
    }
}
