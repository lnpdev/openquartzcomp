//! Desktops, and windows that fill the screen or one half of it.

use std::time::Instant;

use smithay::utils::{Logical, Rectangle};

use crate::{
    geom::ease_out,
    input::Drag,
    state::App,
    window::{Anim, Place},
};

/// Distance to the screen edge where a dragged window snaps.
const SNAP: f64 = 2.0;
/// Seconds to slide to another desktop.
const SLIDE: f64 = 0.45;

/// The screen on its way to another desktop. Positions count in desktops.
pub struct Slide {
    from: f64,
    to: f64,
    start: Instant,
    /// Window that comes along.
    pub carried: Option<u64>,
}

impl Slide {
    fn progress(&self) -> f64 {
        self.start.elapsed().as_secs_f64() / SLIDE
    }

    fn position(&self) -> f64 {
        self.from + (self.to - self.from) * ease_out(self.progress())
    }

    pub fn done(&self) -> bool {
        self.progress() >= 1.0
    }
}

impl App {
    // Desktops

    /// What the screen shows, between two desktops while it slides.
    pub fn desk_position(&self) -> f64 {
        self.slide.as_ref().map_or(self.desk as f64, Slide::position)
    }

    pub fn show_desk(&mut self, desk: usize, carried: Option<u64>) {
        if desk == self.desk || desk >= self.config.spaces {
            return;
        }
        // A window held by the pointer comes along.
        let held = match &self.drag {
            Some(Drag::Move { id, .. }) => Some(*id),
            _ => None,
        };
        let carried = carried.or(held);
        self.slide = Some(Slide {
            from: self.desk_position(),
            to: desk as f64,
            start: Instant::now(),
            carried,
        });
        self.desk = desk;
        self.close_mission();

        for i in 0..self.windows.len() {
            let m = &mut self.windows[i];
            if carried == Some(m.id) {
                m.desk = desk;
            }
            m.away = m.desk != desk;
            self.sync_space(i);
        }
        // Windows were added in the order they were opened, stack them again.
        for id in self.recent.iter().rev() {
            if let Some(m) = self.window(*id).filter(|m| m.visible()) {
                let window = m.window.clone();
                self.space.raise_element(&window, false);
            }
        }
        match carried.filter(|id| self.window(*id).is_some_and(|m| m.visible())) {
            Some(id) => self.focus_window(Some(id)),
            None => self.focus_next(),
        }
    }

    pub fn step_desk(&mut self, step: i32, carry: bool) {
        let desk = self.desk as i32 + step;
        if desk >= 0 {
            self.show_desk(desk as usize, self.focus.filter(|_| carry));
        }
    }

    // Places

    pub fn place_window(&mut self, id: u64, place: Place) {
        let area = self.usable_area();
        let Some(i) = self.index_of(id).filter(|i| self.windows[*i].visible()) else {
            return;
        };
        let m = &mut self.windows[i];
        if m.fullscreen || m.place == Some(place) {
            return;
        }
        if m.place.is_none() {
            m.restore = Some(m.client_rect());
        }
        m.anim = Some(Anim::new(m.frame(), 1.0, 0.22));
        m.place = Some(place);
        if let Some(target) = m.placed_rect(area) {
            self.configure(i, target.loc, target.size);
        }
    }

    pub fn restore_window(&mut self, id: u64) {
        let Some(i) = self.index_of(id).filter(|i| self.windows[*i].visible()) else {
            return;
        };
        let m = &mut self.windows[i];
        if m.fullscreen || m.place.is_none() {
            return;
        }
        m.anim = Some(Anim::new(m.frame(), 1.0, 0.22));
        m.place = None;
        let target: Rectangle<i32, Logical> = m.restore.take().unwrap_or(m.client_rect());
        self.configure(i, target.loc, target.size);
    }

    pub fn zoom(&mut self, id: u64) {
        if self.window(id).is_some_and(|m| m.maximized()) {
            self.restore_window(id);
        } else {
            self.place_window(id, Place::Fill);
        }
    }

    /// Place offered to a window dragged to `pos`.
    pub fn snap_at(&self, pos: (f64, f64)) -> Option<Place> {
        let (w, _) = self.screen();
        if pos.1 < SNAP {
            Some(Place::Fill)
        } else if pos.0 < SNAP {
            Some(Place::Left)
        } else if pos.0 >= w - SNAP {
            Some(Place::Right)
        } else {
            None
        }
    }
}
