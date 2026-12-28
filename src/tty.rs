//! Running on the machine itself: screen through KMS, input through libinput,
//! and access to both through the login session.
//!
//! One screen is driven at a time. `display` in the config picks it.

use std::{
    error::Error,
    time::{Duration, Instant},
};

use smithay::{
    backend::{
        allocator::{
            Format, Fourcc, Modifier,
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
        },
        drm::{DrmDevice, DrmDeviceFd, DrmDeviceNotifier, GbmBufferedSurface},
        egl::{EGLContext, EGLDisplay, context::ContextPriority},
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        renderer::{Bind, damage::OutputDamageTracker, gles::GlesRenderer},
        session::{
            Session,
            libseat::{LibSeatSession, LibSeatSessionNotifier},
        },
        udev::{UdevBackend, all_gpus, primary_gpu},
    },
    input::keyboard::LedState,
    output::Mode,
    reexports::{
        drm::control::{Device as ControlDevice, Mode as DrmMode, ModeTypeFlags, connector, crtc},
        input::{ClickMethod, Device, DeviceCapability, Libinput},
        rustix::fs::OFlags,
    },
    utils::{DeviceFd, Physical, Size},
};

use crate::{backend::BLACK, config::Config, render::OutputElement};

type Surface = GbmBufferedSurface<GbmAllocator<DrmDeviceFd>, ()>;

/// Used until a screen shows up.
const NO_SCREEN: (i32, i32) = (1280, 720);
/// A flip that takes longer than this was lost.
const LOST: Duration = Duration::from_millis(500);

struct Screen {
    surface: Surface,
    connector: connector::Handle,
    mode: DrmMode,
    name: String,
    /// Millimeters.
    physical: (i32, i32),
}

pub struct Tty {
    // Dropped before the device it belongs to.
    screen: Option<Screen>,
    pub renderer: GlesRenderer,
    device: DrmDevice,
    gbm: GbmDevice<DrmDeviceFd>,
    session: LibSeatSession,
    input: Libinput,
    devices: Vec<Device>,
    /// Wanted connector name, or "auto".
    display: String,
    /// When the frame being shown was queued.
    queued: Option<Instant>,
    active: bool,
    asleep: bool,
}

/// Event sources to plug into the main loop.
pub struct Sources {
    pub session: LibSeatSessionNotifier,
    pub drm: DrmDeviceNotifier,
    pub input: LibinputInputBackend,
    pub udev: UdevBackend,
}

impl Tty {
    pub fn open(display: &str) -> Result<(Self, Sources), Box<dyn Error>> {
        let (mut session, notifier) = LibSeatSession::new()?;
        let seat = session.seat();

        let path = match primary_gpu(&seat)? {
            Some(path) => path,
            None => all_gpus(&seat)?.into_iter().next().ok_or("no graphics card found")?,
        };
        tracing::info!("using {}", path.display());
        let flags = OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK;
        let fd = DrmDeviceFd::new(DeviceFd::from(session.open(&path, flags)?));
        let (device, drm) = DrmDevice::new(fd.clone(), true)?;
        let gbm = GbmDevice::new(fd)?;

        // Safety: the device outlives the display, and the context is only
        // ever current on this thread.
        let renderer = unsafe {
            let egl = EGLDisplay::new(gbm.clone())?;
            let context = EGLContext::new_with_priority(&egl, ContextPriority::High)?;
            GlesRenderer::new(context)?
        };

        let mut input =
            Libinput::new_with_udev::<LibinputSessionInterface<LibSeatSession>>(session.clone().into());
        input
            .udev_assign_seat(&seat)
            .map_err(|_| "could not open the input devices")?;

        let sources = Sources {
            session: notifier,
            drm,
            input: LibinputInputBackend::new(input.clone()),
            udev: UdevBackend::new(&seat)?,
        };
        let mut tty = Self {
            screen: None,
            renderer,
            device,
            gbm,
            session,
            input,
            devices: Vec::new(),
            display: display.to_string(),
            queued: None,
            active: true,
            asleep: false,
        };
        tty.connect();
        if tty.screen.is_none() {
            tracing::warn!("no usable screen, waiting for one");
        }
        Ok((tty, sources))
    }

    // Screen

    pub fn size(&self) -> Size<i32, Physical> {
        self.mode().size
    }

    pub fn mode(&self) -> Mode {
        match &self.screen {
            Some(screen) => Mode::from(screen.mode),
            None => Mode {
                size: NO_SCREEN.into(),
                refresh: 60_000,
            },
        }
    }

    pub fn name(&self) -> String {
        self.screen.as_ref().map_or("none", |s| s.name.as_str()).to_string()
    }

    pub fn physical_size(&self) -> (i32, i32) {
        self.screen.as_ref().map_or((0, 0), |s| s.physical)
    }

    pub fn is_device(&self, id: u64) -> bool {
        self.device.device_id() == id
    }

    fn pick(&self) -> Option<connector::Info> {
        let resources = self.device.resource_handles().ok()?;
        let mut connected: Vec<connector::Info> = resources
            .connectors()
            .iter()
            .filter_map(|handle| self.device.get_connector(*handle, true).ok())
            .filter(|info| info.state() == connector::State::Connected && !info.modes().is_empty())
            .collect();
        // The wanted one first, then the built-in panel, then whatever is there.
        connected.sort_by_key(|info| {
            let built_in = matches!(
                info.interface(),
                connector::Interface::EmbeddedDisplayPort | connector::Interface::LVDS | connector::Interface::DSI
            );
            (connector_name(info) != self.display, !built_in)
        });
        connected.into_iter().next()
    }

    fn crtc_for(&self, info: &connector::Info) -> Option<crtc::Handle> {
        let resources = self.device.resource_handles().ok()?;
        info.encoders()
            .iter()
            .filter_map(|handle| self.device.get_encoder(*handle).ok())
            .find_map(|encoder| resources.filter_crtcs(encoder.possible_crtcs()).first().copied())
    }

    /// Look at what is plugged in. Returns true when the screen changed.
    pub fn connect(&mut self) -> bool {
        if !self.active {
            return false;
        }
        let Some(info) = self.pick() else {
            let had_one = self.screen.take().is_some();
            self.queued = None;
            return had_one;
        };
        if self.screen.as_ref().is_some_and(|s| s.connector == info.handle()) {
            return false;
        }
        self.screen = None;
        self.queued = None;
        match self.light_up(&info) {
            Ok(screen) => {
                let (w, h) = screen.mode.size();
                tracing::info!("showing on {} at {w}x{h}, {} Hz", screen.name, screen.mode.vrefresh());
                self.screen = Some(screen);
            }
            Err(err) => tracing::error!("could not use {}: {err}", connector_name(&info)),
        }
        true
    }

    fn light_up(&mut self, info: &connector::Info) -> Result<Screen, Box<dyn Error>> {
        let crtc = self.crtc_for(info).ok_or("no free display controller")?;
        let mode = info
            .modes()
            .iter()
            .find(|mode| mode.mode_type().contains(ModeTypeFlags::PREFERRED))
            .or(info.modes().first())
            .copied()
            .ok_or("no display mode")?;
        let formats: Vec<Format> = self
            .renderer
            .egl_context()
            .dmabuf_render_formats()
            .iter()
            .copied()
            .collect();

        // Some drivers offer compressed layouts the screen then refuses.
        let mut result = Err("no format in common".into());
        for plain in [false, true] {
            let surface = self.device.create_surface(crtc, mode, &[info.handle()])?;
            let allocator = GbmAllocator::new(
                self.gbm.clone(),
                GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT,
            );
            let usable = formats
                .iter()
                .copied()
                .filter(|f| !plain || matches!(f.modifier, Modifier::Linear | Modifier::Invalid));
            match Surface::new(surface, allocator, &[Fourcc::Argb8888, Fourcc::Abgr8888], usable) {
                Ok(surface) => {
                    let (w, h) = info.size().unwrap_or((0, 0));
                    return Ok(Screen {
                        surface,
                        connector: info.handle(),
                        mode,
                        name: connector_name(info),
                        physical: (w as i32, h as i32),
                    });
                }
                Err(err) => result = Err(err.to_string().into()),
            }
        }
        result
    }

    // Frames

    /// A frame is on its way to the screen.
    pub fn busy(&mut self) -> bool {
        if self.queued.is_some_and(|at| at.elapsed() > LOST) {
            self.frame_shown();
        }
        self.queued.is_some()
    }

    pub fn ready(&mut self) -> bool {
        !self.busy() && !self.dark()
    }

    /// The last queued frame reached the screen.
    pub fn frame_shown(&mut self) {
        self.queued = None;
        if let Some(screen) = &mut self.screen {
            if let Err(err) = screen.surface.frame_submitted() {
                tracing::warn!("could not finish frame: {err}");
            }
        }
    }

    pub fn present(&mut self, damage: &mut OutputDamageTracker, elements: &[OutputElement]) -> Result<(), String> {
        let Some(screen) = &mut self.screen else {
            return Ok(());
        };
        let (mut buffer, _) = screen.surface.next_buffer().map_err(|err| err.to_string())?;
        let sync = {
            let mut framebuffer = self.renderer.bind(&mut buffer).map_err(|err| err.to_string())?;
            damage
                .render_output(&mut self.renderer, &mut framebuffer, 0, elements, BLACK)
                .map_err(|err| err.to_string())?
                .sync
        };
        screen
            .surface
            .queue_buffer(Some(sync), None, ())
            .map_err(|err| err.to_string())?;
        self.queued = Some(Instant::now());
        Ok(())
    }

    // Session

    /// Nothing we draw can be seen: screen off, unplugged, or another terminal.
    pub fn dark(&self) -> bool {
        self.asleep || !self.active || self.screen.is_none()
    }

    /// Turn the screen off until `wake`.
    pub fn sleep(&mut self) {
        if self.asleep || !self.active || self.queued.is_some() {
            return;
        }
        if let Some(screen) = &self.screen {
            if let Err(err) = screen.surface.surface().clear() {
                tracing::warn!("could not turn the screen off: {err}");
                return;
            }
        }
        self.asleep = true;
    }

    /// The next frame turns the screen back on. Returns true if it was off.
    pub fn wake(&mut self) -> bool {
        std::mem::take(&mut self.asleep)
    }

    /// Another virtual terminal takes over.
    pub fn pause(&mut self) {
        self.active = false;
        self.input.suspend();
        self.device.pause();
    }

    pub fn resume(&mut self) {
        if self.input.resume().is_err() {
            tracing::error!("could not get the input devices back");
        }
        // The other session changed the screen setup, start from a clean one.
        if let Err(err) = self.device.activate(true) {
            tracing::error!("could not get the screen back: {err}");
        }
        self.active = true;
        self.asleep = false;
        self.frame_shown();
        if let Some(screen) = &mut self.screen {
            screen.surface.reset_buffers();
        }
        self.connect();
    }

    pub fn switch_terminal(&mut self, vt: i32) {
        if let Err(err) = self.session.change_vt(vt) {
            tracing::warn!("could not switch to terminal {vt}: {err}");
        }
    }

    // Input devices

    pub fn add_device(&mut self, mut device: Device, config: &Config, leds: Option<LedState>) {
        configure(&mut device, config);
        if let Some(leds) = leds.filter(|_| device.has_capability(DeviceCapability::Keyboard)) {
            device.led_update(leds.into());
        }
        self.devices.push(device);
    }

    pub fn remove_device(&mut self, device: &Device) {
        self.devices.retain(|d| d != device);
    }

    pub fn configure_devices(&mut self, config: &Config) {
        for device in &mut self.devices {
            configure(device, config);
        }
    }

    pub fn set_leds(&mut self, leds: LedState) {
        for device in &mut self.devices {
            if device.has_capability(DeviceCapability::Keyboard) {
                device.led_update(leds.into());
            }
        }
    }
}

fn connector_name(info: &connector::Info) -> String {
    format!("{}-{}", info.interface().as_str(), info.interface_id())
}

/// Scrolling options are applied to the events instead, see `on_axis`.
/// Devices refuse what they do not support, which is fine.
fn configure(device: &mut Device, config: &Config) {
    if device.config_tap_finger_count() > 0 {
        let trackpad = &config.trackpad;
        let click = if trackpad.two_finger_click {
            ClickMethod::Clickfinger
        } else {
            ClickMethod::ButtonAreas
        };
        let _ = device.config_tap_set_enabled(trackpad.tap_to_click);
        let _ = device.config_click_set_method(click);
        let _ = device.config_accel_set_speed(trackpad.tracking_speed);
        let _ = device.config_dwt_set_enabled(true);
    } else if device.has_capability(DeviceCapability::Pointer) {
        let _ = device.config_accel_set_speed(config.mouse.tracking_speed);
    }
}
