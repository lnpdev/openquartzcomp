//! D-Bus: notifications from apps, a warning before the machine sleeps, and the
//! file picker of the desktop portal.
//! Everything runs on its own threads and reaches the shell as events.

use std::{
    collections::HashMap,
    sync::{
        Arc, OnceLock,
        mpsc::{Receiver, Sender, channel},
    },
    time::Duration,
};

use zbus::{
    blocking::{Connection, Proxy, connection},
    zvariant::{OwnedFd, OwnedObjectPath, OwnedValue, Value},
};

const PATH: &str = "/org/freedesktop/Notifications";
const NAME: &str = "org.freedesktop.Notifications";
/// Time given to the lock screen to show up before the machine sleeps.
const LOCK_DELAY: Duration = Duration::from_millis(1200);

#[derive(Clone, Debug)]
pub struct Note {
    pub id: u32,
    pub app: String,
    /// Desktop entry, icon name or path. May be empty.
    pub icon: String,
    pub title: String,
    pub body: String,
    /// Stays until it is clicked.
    pub urgent: bool,
    /// Clicking it means something to the app.
    pub clickable: bool,
    /// Seconds on screen.
    pub hold: f64,
}

impl Note {
    /// A message from the shell itself. Apps never get the id 0.
    pub fn from_shell(title: &str, body: &str) -> Self {
        Self {
            id: 0,
            app: String::new(),
            icon: crate::apps::SETTINGS.into(),
            title: title.into(),
            body: body.into(),
            urgent: false,
            clickable: false,
            hold: 6.0,
        }
    }
}

pub enum Event {
    Notify(Note),
    Close(u32),
    /// The machine is about to sleep.
    Sleep,
    /// The file picker closed. Empty when nothing was chosen.
    Pictures(Vec<String>),
}

pub struct Bus {
    events: Receiver<Event>,
    sender: Sender<Event>,
    connection: Arc<OnceLock<Connection>>,
}

impl Bus {
    /// `session` is false in a window, where the host already locks itself.
    pub fn start(session: bool) -> Self {
        let (sender, events) = channel();
        let connection = Arc::new(OnceLock::new());

        let (notes, slot) = (sender.clone(), connection.clone());
        std::thread::spawn(move || match serve(notes) {
            Ok(connection) => {
                let _ = slot.set(connection);
            }
            Err(err) => tracing::info!("notifications are handled elsewhere: {err}"),
        });
        if session {
            let sender = sender.clone();
            std::thread::spawn(move || {
                if let Err(err) = watch_sleep(&sender) {
                    tracing::warn!("the screen will not lock before sleep: {err}");
                }
            });
        }
        Self {
            events,
            sender,
            connection,
        }
    }

    /// Let the user choose pictures. The answer comes as `Event::Pictures`.
    pub fn pick_pictures(&self) {
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            let pictures = ask_pictures().unwrap_or_else(|err| {
                tracing::warn!("could not open the file picker: {err}");
                let note = Note::from_shell("Could not open the file picker", "It needs xdg-desktop-portal-gtk.");
                let _ = sender.send(Event::Notify(note));
                Vec::new()
            });
            let _ = sender.send(Event::Pictures(pictures));
        });
    }

    pub fn poll(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }

    /// Tell the app its notification is gone, and whether it was clicked.
    pub fn closed(&self, id: u32, clicked: bool) {
        let Some(connection) = self.connection.get() else {
            return;
        };
        if clicked {
            emit(connection, "ActionInvoked", &(id, "default"));
        }
        // 1: expired, 2: dismissed by the user.
        emit(connection, "NotificationClosed", &(id, if clicked { 2u32 } else { 1u32 }));
    }
}

fn emit<B: serde::Serialize + zbus::zvariant::DynamicType>(connection: &Connection, signal: &str, body: &B) {
    if let Err(err) = connection.emit_signal(None::<&str>, PATH, NAME, signal, body) {
        tracing::warn!("could not send {signal}: {err}");
    }
}

struct Server {
    events: Sender<Event>,
    last: u32,
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Server {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &mut self,
        app_name: String,
        replaces_id: u32,
        app_icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        hints: HashMap<String, OwnedValue>,
        expire_timeout: i32,
    ) -> u32 {
        let id = if replaces_id != 0 {
            replaces_id
        } else {
            self.last = self.last.wrapping_add(1).max(1);
            self.last
        };
        let text = |key: &str| {
            hints
                .get(key)
                .and_then(|value| value.downcast_ref::<&str>().ok())
                .filter(|text| !text.is_empty())
                .map(str::to_string)
        };
        let icon = text("image-path")
            .or_else(|| Some(app_icon).filter(|icon| !icon.is_empty()))
            .or_else(|| text("desktop-entry"))
            .unwrap_or_default();
        let urgent = hints
            .get("urgency")
            .and_then(|value| value.downcast_ref::<u8>().ok())
            == Some(2);
        let note = Note {
            id,
            app: app_name,
            icon: icon.trim_start_matches("file://").to_string(),
            title: summary,
            body: plain(&body),
            urgent: urgent || expire_timeout == 0,
            clickable: actions.iter().step_by(2).any(|key| key == "default"),
            hold: if expire_timeout > 0 {
                (expire_timeout as f64 / 1000.0).clamp(2.0, 30.0)
            } else {
                5.0
            },
        };
        let _ = self.events.send(Event::Notify(note));
        id
    }

    fn close_notification(&mut self, id: u32) {
        let _ = self.events.send(Event::Close(id));
    }

    fn get_capabilities(&self) -> Vec<String> {
        ["body", "actions", "persistence"].map(String::from).to_vec()
    }

    fn get_server_information(&self) -> (String, String, String, String) {
        (
            "openquartzcomp".into(),
            "openquartzcomp".into(),
            env!("CARGO_PKG_VERSION").into(),
            "1.2".into(),
        )
    }
}

/// Some apps send markup without asking whether it is supported.
fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let tag = &rest[start + 1..];
        let looks_real = tag.starts_with(|c: char| c == '/' || c.is_ascii_alphabetic());
        match tag.find('>').filter(|_| looks_real) {
            Some(end) => rest = &tag[end + 1..],
            None => {
                out.push('<');
                rest = tag;
            }
        }
    }
    out.push_str(rest);
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn serve(events: Sender<Event>) -> zbus::Result<Connection> {
    connection::Builder::session()?
        .serve_at(PATH, Server { events, last: 0 })?
        .name(NAME)?
        .build()
}

/// Show the file picker of the desktop portal and wait for it to close.
fn ask_pictures() -> zbus::Result<Vec<String>> {
    const PORTAL: &str = "org.freedesktop.portal.Desktop";
    const TOKEN: &str = "openquartzcomp_pictures";
    let connection = Connection::session()?;

    // The answer is a signal on an object named after us. Listen before asking,
    // or it could be missed.
    let name = connection.unique_name().map(|name| name.to_string()).unwrap_or_default();
    let sender = name.trim_start_matches(':').replace('.', "_");
    let path = format!("/org/freedesktop/portal/desktop/request/{sender}/{TOKEN}");
    let request = Proxy::new(&connection, PORTAL, path, "org.freedesktop.portal.Request")?;
    let mut answers = request.receive_signal("Response")?;

    let chooser = Proxy::new(
        &connection,
        PORTAL,
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.FileChooser",
    )?;
    // 1: the patterns are MIME types.
    let types = vec![(1u32, "image/png"), (1u32, "image/jpeg"), (1u32, "image/webp")];
    let options: HashMap<&str, Value> = HashMap::from([
        ("handle_token", Value::from(TOKEN)),
        ("multiple", Value::from(true)),
        ("filters", Value::from(vec![("Pictures", types)])),
    ]);
    let _: OwnedObjectPath = chooser.call("OpenFile", &("", "Choose Wallpapers", options))?;

    let Some(answer) = answers.next() else {
        return Ok(Vec::new());
    };
    let body = answer.body();
    let (_, mut results): (u32, HashMap<String, OwnedValue>) = body.deserialize()?;
    // Missing when the user cancels.
    let uris = results
        .remove("uris")
        .and_then(|value| Vec::<String>::try_from(value).ok())
        .unwrap_or_default();
    Ok(uris.iter().filter_map(|uri| file_path(uri)).collect())
}

/// Path of a file:// address, with its %20 and friends decoded.
fn file_path(uri: &str) -> Option<String> {
    let mut rest = uri.strip_prefix("file://")?.as_bytes();
    let mut out = Vec::new();
    while let [first, tail @ ..] = rest {
        let code = tail
            .get(..2)
            .filter(|_| *first == b'%')
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        out.push(code.unwrap_or(*first));
        rest = if code.is_some() { &tail[2..] } else { tail };
    }
    String::from_utf8(out).ok()
}

/// Hold the machine awake just long enough to lock the screen.
fn watch_sleep(events: &Sender<Event>) -> zbus::Result<()> {
    let connection = Connection::system()?;
    let manager = Proxy::new(
        &connection,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )?;
    let hold = || -> Option<OwnedFd> {
        let what = ("sleep", "openquartzcomp", "Lock the screen", "delay");
        manager.call("Inhibit", &what).ok()
    };
    let signals = manager.receive_signal("PrepareForSleep")?;
    let mut held = hold();
    for signal in signals {
        let body = signal.body();
        if body.deserialize::<bool>()? {
            if events.send(Event::Sleep).is_err() {
                return Ok(());
            }
            std::thread::sleep(LOCK_DELAY);
            held = None;
        } else if held.is_none() {
            held = hold();
        }
    }
    drop(held);
    Ok(())
}
