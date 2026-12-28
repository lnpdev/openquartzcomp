//! Content of the menu bar menus, dock menus and settings popups.

use crate::{
    apps::SETTINGS,
    config::{DockHide, DockPosition},
    input::Drag,
    shell::{
        Action, Power, Switch,
        dock::DockItem,
        menu::{Anchor, Item, Menu},
        menubar::{TITLE_APP, TITLE_SHELL},
        settings::{Page, Popup},
    },
    state::App,
    theme::MENUBAR_H,
    window::Place,
};

impl App {
    fn show_menu(&mut self, items: Vec<Item>, at: (f64, f64), anchor: Anchor, title: Option<usize>) {
        let screen = self.screen();
        self.shell.menu = Some(Menu::new(
            items,
            at,
            anchor,
            title,
            screen,
            &self.fonts,
            self.config.scale,
        ));
    }

    pub fn open_title_menu(&mut self, title: usize) {
        let Some(rect) = self.shell.menubar.titles.get(title).copied() else {
            return;
        };
        let focused = self.focused().map(|m| (m.id, m.key.clone(), m.place, m.fullscreen));
        let items = match title {
            TITLE_SHELL => {
                let mut items = vec![
                    Item::new("About This Computer", Action::Settings(Page::About)),
                    Item::Separator,
                    Item::new("System Settings…", Action::Settings(Page::Appearance)),
                    Item::with_shortcut("Spotlight Search", "⌘ Space", Some(Action::Spotlight)),
                    Item::with_shortcut("Mission Control", "⌃↑", Some(Action::Mission)),
                    Item::with_shortcut("Screenshot", "⇧⌘3", Some(Action::Screenshot { area: false })),
                    Item::with_shortcut("Screenshot of an Area", "⇧⌘4", Some(Action::Screenshot { area: true })),
                    Item::Separator,
                ];
                // In a window, these belong to the host.
                if self.backend.nested() {
                    items.push(Item::with_shortcut("Quit openquartzcomp", "⌃⇧⌫", Some(Action::Exit)));
                } else {
                    items.extend([
                        Item::new("Sleep", Action::Sleep),
                        Item::new("Restart…", Action::AskPower(Power::Restart)),
                        Item::new("Shut Down…", Action::AskPower(Power::ShutDown)),
                        Item::Separator,
                        Item::with_shortcut("Lock Screen", "⌃⌘Q", Some(Action::Lock)),
                        Item::with_shortcut("Log Out…", "⌃⇧⌫", Some(Action::AskPower(Power::LogOut))),
                    ]);
                }
                items
            }
            TITLE_APP => match focused {
                Some((_, key, ..)) => {
                    let name = self.apps.name(&key);
                    vec![
                        Item::new("New Window", Action::OpenNew(key.clone())),
                        Item::Separator,
                        Item::with_shortcut(format!("Hide {name}"), "⌘H", Some(Action::HideApp(key.clone()))),
                        Item::with_shortcut("Hide Others", "⇧⌘H", Some(Action::HideOthers(key.clone()))),
                        Item::new("Show All", Action::ShowAll),
                        Item::Separator,
                        Item::with_shortcut(format!("Quit {name}"), "⌘Q", Some(Action::QuitApp(key))),
                    ]
                }
                None => return,
            },
            _ => {
                let with = |action: fn(u64) -> Action| focused.as_ref().map(|(id, ..)| action(*id));
                let place = focused.as_ref().and_then(|f| f.2);
                let maximized = place == Some(Place::Fill);
                let move_to = |place: Place| focused.as_ref().map(|(id, ..)| Action::Place(*id, place));
                let fullscreen = focused.as_ref().is_some_and(|f| f.3);
                let mut items = vec![
                    Item::with_shortcut("Close", "⌘W", with(Action::Close)),
                    Item::with_shortcut("Minimize", "⌘M", with(Action::Minimize)),
                    Item::with_shortcut(if maximized { "Restore Size" } else { "Zoom" }, "", with(Action::Zoom)),
                    Item::with_shortcut(
                        if fullscreen { "Exit Full Screen" } else { "Enter Full Screen" },
                        "⌃⌘F",
                        with(Action::Fullscreen),
                    ),
                    Item::Separator,
                    Item::with_shortcut("Fill", "⇧⌘↑", move_to(Place::Fill)),
                    Item::with_shortcut("Left Half", "⇧⌘←", move_to(Place::Left)),
                    Item::with_shortcut("Right Half", "⇧⌘→", move_to(Place::Right)),
                    Item::with_shortcut(
                        "Return to Previous Size",
                        "⇧⌘↓",
                        with(Action::Restore).filter(|_| place.is_some()),
                    ),
                ];
                if let Some((id, ..)) = &focused {
                    if self.config.spaces > 1 {
                        items.push(Item::Separator);
                    }
                    for desk in (0..self.config.spaces).filter(|desk| *desk != self.desk) {
                        items.push(Item::new(
                            format!("Move to Desktop {}", desk + 1),
                            Action::SendToDesk(*id, desk),
                        ));
                    }
                }
                let windows: Vec<Item> = self
                    .windows
                    .iter()
                    .filter(|m| m.mapped)
                    .map(|m| Item::check(self.window_label(m.id), Action::Focus(m.id), self.focus == Some(m.id)))
                    .collect();
                if !windows.is_empty() {
                    items.push(Item::Separator);
                    items.extend(windows);
                }
                items
            }
        };
        self.show_menu(items, (rect.x, MENUBAR_H as f64), Anchor::TopLeft, Some(title));
    }

    /// Second thoughts before losing the session, in place of the shell menu.
    pub fn open_power_menu(&mut self, power: Power) {
        let (question, answer) = match power {
            Power::LogOut => ("Quit all apps and log out?", "Log Out"),
            Power::Restart => ("Quit all apps and restart?", "Restart"),
            Power::ShutDown => ("Quit all apps and shut down?", "Shut Down"),
        };
        let items = vec![
            Item::disabled(question),
            Item::Separator,
            Item::new(answer, Action::Power(power)),
            Item::new("Cancel", Action::Cancel),
        ];
        let x = self.shell.menubar.titles.get(TITLE_SHELL).map_or(10.0, |r| r.x);
        self.show_menu(items, (x, MENUBAR_H as f64), Anchor::TopLeft, None);
    }

    /// Choices of a popup button, right under it.
    pub fn open_settings_popup(&mut self, popup: Popup, corner: (f64, f64)) {
        let items = popup
            .choices(&self.config)
            .into_iter()
            .map(|(label, action, current)| Item::check(label, action, current))
            .collect();
        self.show_menu(items, corner, Anchor::TopRight, None);
        self.drag = Some(Drag::Menu);
    }

    pub fn window_label(&self, id: u64) -> String {
        match self.window(id) {
            Some(m) if !m.title.is_empty() => m.title.clone(),
            Some(m) => self.apps.name(&m.key),
            None => String::new(),
        }
    }

    pub fn dock_item_label(&self, item: &DockItem) -> Option<String> {
        match item {
            DockItem::App(key) => Some(self.apps.name(key)),
            DockItem::Window(id) => Some(self.window_label(*id)),
            DockItem::Trash => Some("Trash".into()),
            DockItem::Separator => None,
        }
    }

    pub fn open_dock_menu(&mut self, item: Option<DockItem>) {
        let items = match &item {
            Some(DockItem::App(key)) => self.dock_app_menu(key),
            Some(DockItem::Window(id)) => vec![
                Item::new("Restore", Action::Focus(*id)),
                Item::new("Close", Action::Close(*id)),
            ],
            Some(DockItem::Trash) => vec![Item::new("Open", Action::OpenTrash)],
            Some(DockItem::Separator) | None => self.dock_options_menu(),
        };

        let bar = self.shell.dock.bar;
        let (cx, cy) = item
            .as_ref()
            .and_then(|item| self.shell.dock.slot(item))
            .map(|r| r.center())
            .unwrap_or(self.pointer);
        let (at, anchor) = match self.config.dock.position {
            DockPosition::Bottom => ((cx, bar.y - 10.0), Anchor::BottomCenter),
            DockPosition::Left => ((bar.x + bar.w + 10.0, cy), Anchor::LeftCenter),
            DockPosition::Right => ((bar.x - 10.0, cy), Anchor::RightCenter),
        };
        self.show_menu(items, at, anchor, None);
        if let Some(menu) = &mut self.shell.menu {
            menu.dock = true;
        }
    }

    fn dock_app_menu(&self, key: &str) -> Vec<Item> {
        let key = key.to_string();
        let mut items: Vec<Item> = self
            .app_windows(&key)
            .into_iter()
            .map(|id| Item::check(self.window_label(id), Action::Focus(id), self.focus == Some(id)))
            .collect();
        let running = !items.is_empty();
        if running {
            items.push(Item::Separator);
        }
        if key != SETTINGS {
            let label = if running { "New Window" } else { "Open" };
            items.push(Item::new(label, Action::OpenNew(key.clone())));
        } else {
            items.push(Item::new("Open", Action::Open(key.clone())));
        }
        items.push(if self.config.dock.pinned.contains(&key) {
            Item::new("Remove from Dock", Action::Unpin(key.clone()))
        } else {
            Item::new("Keep in Dock", Action::Pin(key.clone()))
        });
        if running {
            items.push(Item::Separator);
            items.push(Item::new("Hide", Action::HideApp(key.clone())));
            items.push(Item::new("Quit", Action::QuitApp(key)));
        }
        items
    }

    fn dock_options_menu(&self) -> Vec<Item> {
        let dock = &self.config.dock;
        let side = |label, p| Item::check(label, Action::DockPosition(p), dock.position == p);
        let hide = |label, h| Item::check(label, Action::DockHide(h), dock.hide == h);
        let magnification = if dock.magnification {
            "Turn Magnification Off"
        } else {
            "Turn Magnification On"
        };
        vec![
            Item::new(magnification, Action::Toggle(Switch::Magnification)),
            Item::Separator,
            Item::disabled("Hide the Dock"),
            hide("Never", DockHide::Never),
            hide("Always", DockHide::Always),
            hide("Avoid Windows", DockHide::Avoid),
            Item::Separator,
            Item::disabled("Position on Screen"),
            side("Left", DockPosition::Left),
            side("Bottom", DockPosition::Bottom),
            side("Right", DockPosition::Right),
            Item::Separator,
            Item::new("Dock Settings…", Action::Settings(Page::Dock)),
        ]
    }
}
