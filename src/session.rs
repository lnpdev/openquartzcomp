//! Everything around the windows in a login session: environment, lock screen,
//! idle, power, screenshots, notifications and X11 apps.

use std::{path::Path, time::Instant};

use smithay::{
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::IsAlive,
    wayland::{
        compositor::get_parent,
        session_lock::{LockSurface, SessionLocker},
    },
};

use crate::{
    backend::Backend,
    bus,
    shell::{Action, Power},
    state::App,
    wallpaper,
};

/// Lets services started by systemd and D-Bus find this session.
const START: &str = "dbus-update-activation-environment --systemd \
    WAYLAND_DISPLAY DISPLAY XDG_CURRENT_DESKTOP XDG_SESSION_TYPE XCURSOR_THEME XCURSOR_SIZE; \
    systemctl --user start openquartzcomp-session.target";

/// Password prompts for administration tasks. The first one found is used.
const POLKIT_AGENTS: [&str; 5] = [
    "/usr/lib/polkit-kde-authentication-agent-1",
    "/usr/lib/polkit-gnome/polkit-gnome-authentication-agent-1",
    "/usr/lib/hyprpolkitagent/hyprpolkitagent",
    "/usr/lib/mate-polkit/polkit-mate-authentication-agent-1",
    "/usr/bin/lxqt-policykit-agent",
];

/// The locked screen. It stays locked until the client says otherwise, even if
/// that client crashes.
pub struct Lock {
    /// Answer owed to the client once nothing else is on screen.
    pub pending: Option<SessionLocker>,
    pub surface: Option<LockSurface>,
}

impl Lock {
    pub fn wl_surface(&self) -> Option<WlSurface> {
        self.surface
            .as_ref()
            .filter(|surface| surface.alive())
            .map(|surface| surface.wl_surface().clone())
    }

    pub fn confirm(&mut self) {
        if let Some(locker) = self.pending.take() {
            locker.lock();
        }
    }
}

fn in_path(program: &str) -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).any(|dir| dir.join(program).is_file())
}

impl App {
    /// Called once the socket accepts clients.
    pub fn start_session(&mut self) {
        self.start_xwayland();
        if self.backend.nested() {
            return;
        }
        self.spawn(START);
        if let Some(agent) = POLKIT_AGENTS.iter().find(|path| Path::new(path).exists()) {
            self.spawn(agent);
        }
        for command in &self.config.autostart {
            self.spawn(command);
        }
    }

    /// X11 apps go through xwayland-satellite, which shows them as Wayland windows.
    fn start_xwayland(&mut self) {
        if !in_path("xwayland-satellite") {
            tracing::info!("xwayland-satellite is not installed, X11 apps will not start");
            return;
        }
        let free = (0..32).find(|n| {
            !Path::new(&format!("/tmp/.X{n}-lock")).exists() && !Path::new(&format!("/tmp/.X11-unix/X{n}")).exists()
        });
        if let Some(n) = free {
            self.spawn(&format!("exec xwayland-satellite :{n}"));
            self.x_display = Some(format!(":{n}"));
        }
    }

    // Lock screen and idle

    pub fn lock_screen(&mut self) {
        if self.lock.is_none() {
            self.spawn(&self.config.lock.command);
        }
    }

    /// Ask the lock screen to cover the whole output.
    pub fn configure_lock(&mut self) {
        let (w, h) = self.screen();
        if let Some(surface) = self.lock.as_ref().and_then(|lock| lock.surface.as_ref()) {
            surface.with_pending_state(|state| state.size = Some((w as u32, h as u32).into()));
            surface.send_configure();
        }
    }

    /// Something was pressed or moved.
    pub fn note_input(&mut self) {
        self.last_input = Instant::now();
        self.idle_locked = false;
        let seat = self.seat.clone();
        self.idle_notifier_state.notify_activity(&seat);
        if let Backend::Tty(tty) = &mut self.backend {
            if tty.wake() {
                self.full_redraw = 4;
            }
        }
    }

    pub fn watch_idle(&mut self) {
        self.inhibitors.retain(|surface| surface.alive());
        let inhibited = self.lock.is_none() && self.inhibitors.iter().any(|surface| self.on_screen(surface));
        if self.idle_notifier_state.is_inhibited() != inhibited {
            self.idle_notifier_state.set_is_inhibited(inhibited);
        }
        if inhibited {
            self.last_input = Instant::now();
        }
        if self.backend.nested() {
            return;
        }

        let minutes = self.last_input.elapsed().as_secs_f64() / 60.0;
        let due = |limit: f64| limit > 0.0 && minutes >= limit;
        let (lock, dark) = (due(self.config.lock.lock_after), due(self.config.lock.screen_off_after));
        if lock && !self.idle_locked {
            self.idle_locked = true;
            self.lock_screen();
        }
        if let Backend::Tty(tty) = &mut self.backend {
            if dark {
                tty.sleep();
            }
            if tty.dark() {
                // Nothing is visible, no need to wait for a frame.
                if let Some(lock) = &mut self.lock {
                    lock.confirm();
                }
            }
        }
    }

    /// Whether a surface belongs to a visible window.
    fn on_screen(&self, surface: &WlSurface) -> bool {
        let mut root = surface.clone();
        while let Some(parent) = get_parent(&root) {
            root = parent;
        }
        self.windows.iter().any(|m| m.visible() && m.is_surface(&root))
    }

    // Power

    pub fn sleep(&self) {
        self.spawn("systemctl suspend");
    }

    pub fn end_session(&mut self, power: Power) {
        match power {
            Power::LogOut => self.loop_signal.stop(),
            Power::Restart => self.spawn("systemctl reboot"),
            Power::ShutDown => self.spawn("systemctl poweroff"),
        }
    }

    // Screenshots

    pub fn screenshot(&self, area: bool) {
        let grab = if area {
            r#"area=$(slurp) || exit 0; grim -g "$area" "$file""#
        } else {
            r#"grim "$file""#
        };
        self.spawn(&format!(
            r#"dir=$(xdg-user-dir PICTURES 2>/dev/null || echo "$HOME/Pictures"); mkdir -p "$dir"
file="$dir/Screenshot $(date '+%Y-%m-%d at %H.%M.%S').png"
{grab} || exit 1
command -v wl-copy >/dev/null && wl-copy -t image/png < "$file"
command -v notify-send >/dev/null && notify-send -a Screenshot "Screenshot saved" "$file""#
        ));
    }

    // Notifications

    pub fn poll_bus(&mut self) {
        for event in self.bus.poll() {
            match event {
                bus::Event::Notify(note) => self.shell.banners.push(note, self.config.scale),
                bus::Event::Close(id) => {
                    if self.shell.banners.remove(id).is_some() {
                        self.bus.closed(id, false);
                    }
                }
                bus::Event::Sleep => self.lock_screen(),
                bus::Event::Pictures(pictures) => self.add_pictures(pictures),
            }
        }
    }

    /// Keep the chosen pictures in the settings and show the first one.
    fn add_pictures(&mut self, mut pictures: Vec<String>) {
        if let Some(settings) = self.shell.settings_aside.take() {
            self.shell.settings.get_or_insert(settings);
        }
        let chosen = pictures.len();
        pictures.retain(|path| wallpaper::is_picture(path));
        if pictures.len() < chosen {
            let note = bus::Note::from_shell("Some files were left out", "Only PNG, JPEG and WebP pictures work.");
            self.shell.banners.push(note, self.config.scale);
        }
        let Some(first) = pictures.first().cloned() else {
            return;
        };
        let look = &mut self.config.appearance;
        look.pictures.retain(|path| !pictures.contains(path));
        look.pictures.splice(0..0, pictures);
        look.pictures.truncate(wallpaper::MAX_ADDED);
        look.wallpaper = first;
        self.config.save();
        self.shell.gallery.refresh();
    }

    pub fn click_banner(&mut self, id: u32) {
        let Some(note) = self.shell.banners.remove(id) else {
            return;
        };
        self.bus.closed(id, note.clickable);
        if note.clickable {
            return;
        }
        // The app did not say what a click does, bring it to the front.
        let key = [&note.icon, &note.app]
            .into_iter()
            .map(|name| self.apps.key_for(name))
            .find(|key| !key.is_empty() && !self.app_windows(key).is_empty());
        if let Some(key) = key {
            self.perform(Action::Open(key));
        }
    }
}
