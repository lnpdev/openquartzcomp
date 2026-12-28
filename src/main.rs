//! openquartzcomp: a Wayland compositor and shell with a macOS workflow.

mod apps;
mod backend;
mod bus;
mod canvas;
mod config;
mod cursor;
mod geom;
mod glass;
mod glyphs;
mod handlers;
mod input;
mod menus;
mod pointer;
mod protocols;
mod render;
mod screencopy;
mod session;
mod shaders;
mod shell;
mod spaces;
mod state;
mod system;
mod theme;
mod tty;
mod wallpaper;
mod window;

use std::{error::Error, time::Duration};

use smithay::{
    backend::{
        drm::DrmEvent,
        renderer::gles::GlesRenderer,
        session::Event as SessionEvent,
        udev::UdevEvent,
        winit::{self, WinitEvent, WinitEventLoop},
    },
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::{
        calloop::{
            EventLoop, LoopHandle,
            timer::{TimeoutAction, Timer},
        },
        wayland_server::Display,
        winit::{dpi::LogicalSize, window::Window},
    },
    utils::Transform,
};

use crate::{
    backend::Backend,
    config::{CommandKey, Config},
    state::App,
    tty::{Sources, Tty},
};

/// The host decides when to show our frames, this is only how often we draw.
const NESTED_REFRESH: i32 = 60_000;

const USAGE: &str = "Usage: openquartzcomp [OPTIONS]

Runs in a window when started from a graphical session, and on the screen
itself when started from a terminal or a login manager.

Options:
  --nested                   Always run in a window
  --session                  Always run on the screen
  --command-key <super|alt>  Override the Command key for this run
  --run <COMMAND>            Start a command inside the session
  -h, --help                 Show this help";

#[derive(Default)]
struct Args {
    nested: Option<bool>,
    command_key: Option<CommandKey>,
    run: Option<String>,
}

fn parse_args() -> Result<Args, String> {
    let mut parsed = Args::default();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--nested" => parsed.nested = Some(true),
            "--session" => parsed.nested = Some(false),
            "--command-key" => {
                parsed.command_key = Some(match args.next().as_deref() {
                    Some("super") => CommandKey::Super,
                    Some("alt") => CommandKey::Alt,
                    _ => return Err("--command-key expects super or alt".into()),
                });
            }
            "--run" => parsed.run = Some(args.next().ok_or("--run expects a command")?),
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            other => return Err(format!("unknown option {other}\n\n{USAGE}")),
        }
    }
    Ok(parsed)
}

/// Whether there is a graphical session to open a window in.
fn has_host() -> bool {
    ["WAYLAND_DISPLAY", "DISPLAY"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
}

/// Events of the backend, plugged into the loop once the state exists.
enum Events {
    Nested(WinitEventLoop),
    Tty(Sources),
}

fn main() -> Result<(), Box<dyn Error>> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn,openquartzcomp=info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();

    let args = match parse_args() {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };
    let (mut config, first_run) = Config::load();
    config.command_override = args.command_key;

    let mut event_loop: EventLoop<'static, App> = EventLoop::try_new()?;
    let display: Display<App> = Display::new()?;

    let (backend, events) = if args.nested.unwrap_or_else(has_host) {
        let attributes = Window::default_attributes()
            .with_title("openquartzcomp")
            .with_inner_size(LogicalSize::new(1440.0, 900.0));
        let (backend, winit) = winit::init_from_attributes::<GlesRenderer>(attributes)?;
        (Backend::Nested(Box::new(backend)), Events::Nested(winit))
    } else {
        let (tty, sources) = Tty::open(&config.display)?;
        (Backend::Tty(Box::new(tty)), Events::Tty(sources))
    };

    // The host flips the picture, the screen does not.
    let (name, physical, mode, transform) = match &backend {
        Backend::Nested(backend) => {
            let mode = Mode {
                size: backend.window_size(),
                refresh: NESTED_REFRESH,
            };
            ("nested-1".to_string(), (0, 0), mode, Transform::Flipped180)
        }
        Backend::Tty(tty) => (tty.name(), tty.physical_size(), tty.mode(), Transform::Normal),
    };
    let output = Output::new(
        name.clone(),
        PhysicalProperties {
            size: physical.into(),
            subpixel: Subpixel::Unknown,
            make: "openquartzcomp".into(),
            model: name,
        },
    );
    output.create_global::<App>(&display.handle());
    output.change_current_state(
        Some(mode),
        Some(transform),
        Some(Scale::Integer(config.scale)),
        Some((0, 0).into()),
    );
    output.set_preferred(mode);

    let mut app = App::new(&mut event_loop, display, backend, output, config, first_run)?;

    let handle = event_loop.handle();
    match events {
        Events::Nested(winit) => {
            handle.insert_source(winit, |event, _, app| match event {
                WinitEvent::Resized { size, .. } => app.set_output_mode(Mode {
                    size,
                    refresh: NESTED_REFRESH,
                }),
                WinitEvent::Input(event) => app.process_input(event),
                WinitEvent::Focus(false) => app.release_keys(),
                WinitEvent::CloseRequested => app.loop_signal.stop(),
                _ => {}
            })?;
        }
        Events::Tty(sources) => watch_tty(&handle, sources)?,
    }
    handle.insert_source(Timer::immediate(), |_, _, app| {
        // While a frame is on its way, its arrival is what starts the next one.
        if !app.backend.busy() {
            app.tick();
        }
        let refresh = app.output.current_mode().map_or(NESTED_REFRESH, |mode| mode.refresh);
        TimeoutAction::ToDuration(Duration::from_secs_f64(1000.0 / refresh.max(10_000) as f64))
    })?;

    tracing::info!("listening on {}", app.socket_name.to_string_lossy());
    app.start_session();
    if let Some(command) = args.run {
        app.spawn(&command);
    }
    event_loop.run(None, &mut app, |_| {})?;
    Ok(())
}

fn watch_tty(handle: &LoopHandle<'static, App>, sources: Sources) -> Result<(), Box<dyn Error>> {
    let Sources {
        session,
        drm,
        input,
        udev,
    } = sources;

    handle.insert_source(input, |event, _, app| app.on_device_event(event))?;

    handle.insert_source(drm, |event, _, app| match event {
        DrmEvent::VBlank(_) => {
            if let Backend::Tty(tty) = &mut app.backend {
                tty.frame_shown();
            }
            app.tick();
        }
        DrmEvent::Error(err) => tracing::error!("display error: {err}"),
    })?;

    handle.insert_source(session, |event, _, app| match event {
        SessionEvent::PauseSession => {
            app.release_keys();
            if let Backend::Tty(tty) = &mut app.backend {
                tty.pause();
            }
        }
        SessionEvent::ActivateSession => {
            if let Backend::Tty(tty) = &mut app.backend {
                tty.resume();
            }
            app.note_input();
            app.screen_changed();
        }
    })?;

    handle.insert_source(udev, |event, _, app| {
        let id = match event {
            UdevEvent::Added { device_id, .. }
            | UdevEvent::Changed { device_id }
            | UdevEvent::Removed { device_id } => device_id,
        };
        let changed = match &mut app.backend {
            Backend::Tty(tty) => tty.is_device(id) && tty.connect(),
            Backend::Nested(_) => false,
        };
        if changed {
            app.screen_changed();
        }
    })?;
    Ok(())
}

impl App {
    /// Follow the screen picked by the backend, and draw it from scratch.
    fn screen_changed(&mut self) {
        if let Backend::Tty(tty) = &self.backend {
            let mode = tty.mode();
            self.set_output_mode(mode);
        }
    }
}
