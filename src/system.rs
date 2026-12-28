//! Sound, brightness, network and battery of the machine. Commands may take a
//! while, so they run on a worker thread and the shell reads the last result.

use std::{
    cell::Cell,
    fs,
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    time::{Duration, Instant},
};

const SINK: &str = "@DEFAULT_AUDIO_SINK@";
const SOURCE: &str = "@DEFAULT_AUDIO_SOURCE@";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Volume {
    /// 0 to 1.
    pub level: f64,
    pub muted: bool,
}

/// Fields are `None` when the machine or the needed tool does not provide them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub output: Option<Volume>,
    pub input: Option<Volume>,
    pub brightness: Option<f64>,
    pub wifi: Option<bool>,
    /// Name of the connected Wi-Fi network.
    pub network: Option<String>,
    pub bluetooth: Option<bool>,
    pub battery: Option<Battery>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Request {
    Output(f64),
    OutputMuted(bool),
    Input(f64),
    Brightness(f64),
    Wifi(bool),
    Bluetooth(bool),
    /// Something changed outside of the shell, read everything again.
    Refresh,
}

pub struct System {
    shared: Arc<Mutex<Status>>,
    requests: Sender<Request>,
    last_request: Cell<Instant>,
    last_check: Cell<Instant>,
}

impl System {
    pub fn start() -> Self {
        let shared = Arc::new(Mutex::new(Status::default()));
        let (requests, receiver) = channel();
        let status = shared.clone();
        std::thread::spawn(move || work(&status, &receiver));
        let refresh = requests.clone();
        std::thread::spawn(move || watch_audio(&refresh));
        Self {
            shared,
            requests,
            last_request: Cell::new(Instant::now()),
            last_check: Cell::new(Instant::now()),
        }
    }

    /// Pick up brightness changes made elsewhere. The kernel does not announce
    /// them in a way that is easier than looking.
    pub fn check_brightness(&self) {
        let busy = self.last_request.get().elapsed() < Duration::from_millis(600);
        if busy || self.last_check.get().elapsed() < Duration::from_millis(120) {
            return;
        }
        self.last_check.set(Instant::now());
        let brightness = read_brightness();
        self.shared.lock().unwrap().brightness = brightness;
    }

    pub fn status(&self) -> Status {
        self.shared.lock().unwrap().clone()
    }

    /// Show the new value right away and apply it in the background.
    pub fn request(&self, request: Request) {
        self.last_request.set(Instant::now());
        {
            let mut status = self.shared.lock().unwrap();
            match request {
                Request::Output(level) => {
                    if let Some(output) = &mut status.output {
                        *output = Volume { level, muted: false };
                    }
                }
                Request::OutputMuted(muted) => {
                    if let Some(output) = &mut status.output {
                        output.muted = muted;
                    }
                }
                Request::Input(level) => {
                    if let Some(input) = &mut status.input {
                        input.level = level;
                    }
                }
                Request::Brightness(level) => {
                    if status.brightness.is_some() {
                        status.brightness = Some(level);
                    }
                }
                Request::Wifi(on) => {
                    status.wifi = Some(on);
                    status.network = None;
                }
                Request::Bluetooth(on) => status.bluetooth = Some(on),
                Request::Refresh => {}
            }
        }
        let _ = self.requests.send(request);
    }
}

fn work(shared: &Mutex<Status>, requests: &Receiver<Request>) {
    let mut queue: Vec<Request> = Vec::new();
    loop {
        // A slider sends many values, only the last one of each kind matters.
        for (i, request) in queue.iter().enumerate() {
            let kind = std::mem::discriminant(request);
            if !queue[i + 1..].iter().any(|r| std::mem::discriminant(r) == kind) {
                apply(*request);
            }
        }
        queue.clear();

        let status = read_status();
        queue.extend(requests.try_iter());
        if queue.is_empty() {
            *shared.lock().unwrap() = status;
            match requests.recv_timeout(Duration::from_secs(4)) {
                Ok(request) => queue.push(request),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            queue.extend(requests.try_iter());
        }
    }
}

/// Ask for a refresh as soon as the volume changes elsewhere.
fn watch_audio(requests: &Sender<Request>) {
    let child = Command::new("pactl")
        .arg("subscribe")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else {
        return;
    };
    if let Some(stdout) = child.stdout.take() {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let relevant = line.contains("'change' on sink #") || line.contains("'change' on source #");
            if relevant && requests.send(Request::Refresh).is_err() {
                break;
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn output_of(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn run(program: &str, args: &[&str]) {
    if output_of(program, args).is_none() {
        tracing::warn!("`{program} {}` failed", args.join(" "));
    }
}

fn apply(request: Request) {
    let on_off = |on: bool| if on { "on" } else { "off" };
    match request {
        Request::Output(level) => {
            run("wpctl", &["set-mute", SINK, "0"]);
            run("wpctl", &["set-volume", SINK, &format!("{level:.3}")]);
        }
        Request::OutputMuted(muted) => run("wpctl", &["set-mute", SINK, if muted { "1" } else { "0" }]),
        Request::Input(level) => run("wpctl", &["set-volume", SOURCE, &format!("{level:.3}")]),
        // Never fully dark, there would be no way to see the slider again.
        Request::Brightness(level) => {
            let percent = format!("{}%", (level * 100.0).round().max(1.0));
            run("brightnessctl", &["-q", "-c", "backlight", "set", &percent]);
        }
        Request::Wifi(on) => run("nmcli", &["radio", "wifi", on_off(on)]),
        Request::Bluetooth(on) => run("rfkill", &[if on { "unblock" } else { "block" }, "bluetooth"]),
        Request::Refresh => {}
    }
}

fn read_status() -> Status {
    let wifi = output_of("nmcli", &["radio", "wifi"]).map(|s| s.trim() == "enabled");
    Status {
        output: read_volume(SINK),
        input: read_volume(SOURCE),
        brightness: read_brightness(),
        network: if wifi == Some(true) { read_network() } else { None },
        wifi,
        bluetooth: read_bluetooth(),
        battery: read_battery(),
    }
}

/// Parses "Volume: 0.70 [MUTED]".
fn read_volume(target: &str) -> Option<Volume> {
    let text = output_of("wpctl", &["get-volume", target])?;
    Some(Volume {
        level: text.split_whitespace().nth(1)?.parse::<f64>().ok()?.clamp(0.0, 1.0),
        muted: text.contains("MUTED"),
    })
}

fn read_network() -> Option<String> {
    let text = output_of("nmcli", &["-t", "-f", "NAME,TYPE", "connection", "show", "--active"])?;
    text.lines()
        .filter_map(|line| line.rsplit_once(':'))
        .find(|(_, kind)| *kind == "802-11-wireless")
        .map(|(name, _)| name.replace("\\:", ":"))
}

fn devices(class: &str) -> Vec<PathBuf> {
    fs::read_dir(format!("/sys/class/{class}"))
        .map(|dir| dir.flatten().map(|d| d.path()).collect())
        .unwrap_or_default()
}

fn read_field(dir: &std::path::Path, name: &str) -> String {
    fs::read_to_string(dir.join(name)).unwrap_or_default().trim().to_string()
}

fn read_brightness() -> Option<f64> {
    devices("backlight").iter().find_map(|dir| {
        let value = read_field(dir, "brightness").parse::<f64>().ok()?;
        let max = read_field(dir, "max_brightness").parse::<f64>().ok()?;
        (max > 0.0).then(|| (value / max).clamp(0.0, 1.0))
    })
}

fn read_bluetooth() -> Option<bool> {
    let radios: Vec<PathBuf> = devices("rfkill")
        .into_iter()
        .filter(|dir| read_field(dir, "type") == "bluetooth")
        .collect();
    (!radios.is_empty()).then(|| {
        radios
            .iter()
            .all(|dir| read_field(dir, "soft") == "0" && read_field(dir, "hard") == "0")
    })
}

fn read_battery() -> Option<Battery> {
    devices("power_supply").iter().find_map(|dir| {
        // Mice and headsets also show up here, with a "Device" scope.
        if read_field(dir, "type") != "Battery" || read_field(dir, "scope") == "Device" {
            return None;
        }
        Some(Battery {
            percent: read_field(dir, "capacity").parse::<u8>().ok()?.min(100),
            charging: read_field(dir, "status") == "Charging",
        })
    })
}

/// Facts for the About page, read once.
pub struct Machine {
    pub chip: String,
    pub memory: String,
    pub kernel: String,
}

impl Machine {
    pub fn read() -> Self {
        let field = |file: &str, name: &str| -> Option<String> {
            let text = fs::read_to_string(file).ok()?;
            let line = text.lines().find(|line| line.starts_with(name))?;
            Some(line.split_once(':')?.1.trim().to_string())
        };
        let unknown = || "Unknown".to_string();
        let memory = field("/proc/meminfo", "MemTotal")
            .and_then(|v| v.split_whitespace().next()?.parse::<f64>().ok())
            .map(|kib| format!("{:.0} GB", kib / 1024.0 / 1024.0));
        Self {
            chip: field("/proc/cpuinfo", "model name").unwrap_or_else(unknown),
            memory: memory.unwrap_or_else(unknown),
            kernel: fs::read_to_string("/proc/sys/kernel/osrelease")
                .map(|v| format!("Linux {}", v.trim()))
                .unwrap_or_else(|_| unknown()),
        }
    }
}
