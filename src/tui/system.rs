//! System page: one file describes several keyboards (a name, where it is plugged, its
//! mapping), and one key uploads every keyboard of the file that is plugged in.
//!
//! Pads without a serial number can only be told apart by their USB port path, so an
//! entry names its keyboard by `serial` when the pad has one, else by `port`.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, List, ListItem, ListState, Paragraph, Wrap};
use serde::Deserialize;

use super::editor::{Outcome, Uploaded, ago, upload_mapping, uploaded_record};
use super::mapping::EditableConfig;
use super::{ACCENT, help_line, title_line};
use crate::list::ListedDevice;
use crate::options::DevelOptions;

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct SystemFile {
    #[serde(default)]
    pub name: Option<String>,
    /// LED setting sent to every keyboard after its mapping: `off`, `press` or
    /// `press <colour>`. A keyboard's own `led` replaces it. None: the LEDs are left alone.
    #[serde(default)]
    pub led: Option<String>,
    pub keyboards: Vec<SystemEntry>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct SystemEntry {
    pub name: String,
    #[serde(default)]
    pub port: Option<String>,
    #[serde(default)]
    pub serial: Option<String>,
    /// This keyboard's LED setting, instead of the file's.
    #[serde(default)]
    pub led: Option<String>,
    pub mapping: EditableConfig,
}

impl SystemEntry {
    /// The keyboard this entry describes: by serial number when given, else by port.
    pub fn claims(&self, device: &ListedDevice) -> bool {
        match (&self.serial, &self.port) {
            (Some(serial), _) => device.serial_number.as_deref() == Some(serial.as_str()),
            (None, Some(port)) => device.port_path.as_deref() == Some(port.as_str()),
            (None, None) => false,
        }
    }

    fn place(&self) -> String {
        match (&self.serial, &self.port) {
            (Some(serial), _) => format!("serial {serial}"),
            (None, Some(port)) => format!("port {port}"),
            (None, None) => "no port yet".to_string(),
        }
    }
}

impl SystemFile {
    /// The file and its leading comment lines, which `save` writes back unchanged.
    pub fn load(path: &Path) -> Result<(Self, String)> {
        let text = std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
        let header: String = text
            .lines()
            .take_while(|line| line.trim_start().starts_with('#') || line.trim().is_empty())
            .map(|line| format!("{line}\n"))
            .collect();
        let file = serde_yaml::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
        Ok((file, header))
    }

    pub fn save(&self, path: &Path, header: &str) -> Result<()> {
        std::fs::write(path, format!("{header}{}", self.to_yaml())).with_context(|| format!("write {}", path.display()))
    }

    pub fn to_yaml(&self) -> String {
        let mut out = String::new();
        if let Some(name) = &self.name {
            out += &format!("name: {}\n", quote(name));
        }
        if let Some(led) = &self.led {
            out += &format!("led: {}\n", quote(led));
        }
        out += "keyboards:\n";
        for entry in &self.keyboards {
            out += &format!("  - name: {}\n", quote(&entry.name));
            match &entry.serial {
                Some(serial) => out += &format!("    serial: {}\n", quote(serial)),
                None => out += &format!("    port: {}\n", entry.port.as_deref().map_or("null".to_string(), quote)),
            }
            if let Some(led) = &entry.led {
                out += &format!("    led: {}\n", quote(led));
            }
            out += "    mapping:\n";
            for line in entry.mapping.to_yaml().lines() {
                if line.is_empty() {
                    out += "\n";
                } else {
                    out += &format!("      {line}\n");
                }
            }
        }
        out
    }
}

fn quote(text: &str) -> String {
    format!("{text:?}")
}

/// What a mapping makes its keyboard send, on one line: each button, then each knob
/// (left turn, press, right turn). `–` is an action left unset.
pub fn sends(mapping: &EditableConfig) -> String {
    let action = |cell: &Option<String>| cell.clone().filter(|text| !text.is_empty()).unwrap_or_else(|| "–".to_string());
    let layers: Vec<String> = mapping
        .layers
        .iter()
        .map(|layer| {
            let keys: Vec<String> = layer.buttons.iter().flatten().map(action).collect();
            let mut parts = vec![];
            if !keys.is_empty() {
                parts.push(format!("keys {}", keys.join(" · ")));
            }
            for knob in &layer.knobs {
                parts.push(format!("knob ↺ {} · press {} · ↻ {}", action(&knob.ccw), action(&knob.press), action(&knob.cw)));
            }
            parts.join("   ")
        })
        .collect();
    if layers.len() == 1 {
        return layers.concat();
    }
    layers.iter().enumerate().map(|(i, layer)| format!("layer {}: {layer}", i + 1)).collect::<Vec<_>>().join("  |  ")
}

/// Colours of the ch57x-1 key LEDs.
const LED_COLOURS: [&str; 7] = ["red", "orange", "yellow", "green", "cyan", "blue", "purple"];

/// The `led` commands that give a keyboard of `model` the LED `setting` of a system file.
/// The models do not have the same LEDs, so one setting is translated for each:
/// - ch57x-1: `off`, or `press <colour>` (the pressed key lights up), on its three layers;
/// - ch57x-2: its firmware modes, 3 (off) and 1 (a random colour on each press, the only
///   reaction to keys it has: the colour of the setting is not used);
/// - ch57x-3 and the tezuo button: no LED the tool can set, so no command.
pub fn led_commands(setting: &str, model: &str) -> Result<Vec<Vec<String>>, String> {
    let words: Vec<&str> = setting.split_whitespace().collect();
    let colour = match words.as_slice() {
        ["off"] => None,
        ["press"] => Some("green"),
        ["press", colour] if LED_COLOURS.contains(colour) => Some(*colour),
        ["press", colour] => return Err(format!("led: unknown colour {colour:?} (one of {})", LED_COLOURS.join(", "))),
        _ => return Err(format!("led: {setting:?} is not off, press or press <colour>")),
    };
    Ok(match (model, colour) {
        ("ch57x-1", None) => (0..3).map(|layer| vec![layer.to_string(), "off".to_string()]).collect(),
        ("ch57x-1", Some(colour)) => (0..3).map(|layer| vec![layer.to_string(), "press".to_string(), colour.to_string()]).collect(),
        ("ch57x-2", None) => vec![vec!["3".to_string()]],
        ("ch57x-2", Some(_)) => vec![vec!["1".to_string()]],
        _ => vec![],
    })
}

/// Where the last opened system file is remembered, for the home page prompt.
pub fn last_path_file(dir: &Path) -> PathBuf {
    dir.join(".system")
}

/// An upload the page could not do itself (macOS keeps the HID interface of some pads):
/// the app runs it again as `sudo ch57x-keyboard-tool --address … upload <file>`.
pub struct SudoJob {
    pub index: usize,
    pub name: String,
    pub address: (u8, u8),
    /// The entry's mapping, written to a temporary file for the `upload` command.
    pub mapping_path: PathBuf,
    /// The keyboard's model, for the `led` commands.
    pub model: Option<String>,
    /// Where the keyboard is plugged: its address can change after the upload.
    pub port: Option<String>,
    /// The LED setting of the entry, as written in the file, and its `led` commands for
    /// this keyboard: sent with sudo too, after the mapping.
    pub led: Option<(String, Vec<Vec<String>>)>,
}

impl SudoJob {
    /// The tool's arguments for the upload to run with sudo.
    pub fn upload_command(&self) -> Vec<String> {
        let address = format!("{}:{}", self.address.0, self.address.1);
        vec!["--address".to_string(), address, "upload".to_string(), self.mapping_path.display().to_string()]
    }

    /// The tool's arguments for each `led` command to run with sudo after the upload, for
    /// the keyboard at `address` (see `address_after_upload`). The second value says what
    /// the command does, for errors.
    pub fn led_commands(&self, address: (u8, u8)) -> Vec<(Vec<String>, String)> {
        let address = format!("{}:{}", address.0, address.1);
        self.led
            .iter()
            .flat_map(|(_, commands)| commands)
            .map(|args| {
                let mut command = vec!["--address".to_string(), address.clone(), "led".to_string()];
                if let Some(model) = &self.model {
                    command.extend(["--model".to_string(), model.clone()]);
                }
                command.extend(args.iter().cloned());
                (command, format!("keys uploaded, but sudo led {} at {address}", args.join(" ")))
            })
            .collect()
    }
}

/// The keyboard plugged into `port`, among `devices`: a ch57x-1 leaves the bus after an
/// upload and comes back at another address, so its old address no longer reaches it.
pub fn address_on_port(devices: &[ListedDevice], port: &str) -> Option<(u8, u8)> {
    devices.iter().find(|d| !d.models.is_empty() && d.port_path.as_deref() == Some(port)).map(|d| (d.bus, d.address))
}

/// The address of the keyboard on `port` once an upload to it is over: waits for a pad
/// that restarts to be back, for a few seconds. `before` when it cannot be found again.
pub fn address_after_upload(port: Option<&str>, before: (u8, u8)) -> (u8, u8) {
    let Some(port) = port else { return before };
    // A pad that restarts is still listed for a moment after the upload.
    std::thread::sleep(std::time::Duration::from_millis(1500));
    for _ in 0..12 {
        if let Some(address) = crate::list::list_devices(false).ok().and_then(|devices| address_on_port(&devices, port)) {
            return address;
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    before
}

/// Where the one-by-one mode stands for the entry it asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Keyboards are plugged in that the mode did not ask for: wait until none is.
    Clear,
    /// Waiting for the entry's keyboard, the only one plugged in.
    Plug,
    /// Uploaded: waiting for the keyboard to be unplugged before the next entry.
    Uploaded,
}

/// What the one-by-one mode does when it sees `plugged` keyboards at `step`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    Wait,
    /// More than one keyboard: nothing is uploaded, since any of them could be the one.
    TooMany,
    /// Exactly one keyboard, whatever its port or serial number: it is the entry's.
    Upload,
    /// The asked keyboard can be plugged in now.
    AskPlug,
    /// The uploaded keyboard is gone: ask for the next entry's.
    Next,
}

fn one_by_one_act(step: Step, plugged: usize) -> Act {
    match (step, plugged) {
        (Step::Clear, 0) => Act::AskPlug,
        (Step::Clear, _) => Act::Wait,
        (Step::Plug, 0) => Act::Wait,
        (Step::Plug, 1) => Act::Upload,
        (Step::Plug, _) => Act::TooMany,
        (Step::Uploaded, 0) => Act::Next,
        (Step::Uploaded, _) => Act::Wait,
    }
}

/// One keyboard at a time: each entry's keyboard is asked for in turn, uploaded as soon as
/// it is the only one plugged in, then unplugged. Neither `port` nor `serial` is read or
/// written, so identical pads (same serial number, any hub) can be told apart by hand.
struct OneByOne {
    index: usize,
    step: Step,
    /// The single keyboard seen at the last look: uploaded once seen twice in a row, so a
    /// pad still enumerating is left alone.
    seen: Option<(u8, u8)>,
    uploaded: usize,
    skipped: usize,
    /// What was done to the keyboard being programmed, one line per step, shown under
    /// its entry: seen, keys sent, back on its port, LEDs sent.
    progress: Vec<String>,
    /// Keys are in, LEDs are next: waiting for the keyboard to be back on its port.
    led: Option<PendingLed>,
}

/// The LED commands still to send to a keyboard whose keys were just uploaded.
struct PendingLed {
    /// The result of the keys upload, completed once the LEDs are sent.
    text: String,
    model: String,
    setting: String,
    commands: Vec<Vec<String>>,
    port: Option<String>,
    before: (u8, u8),
    /// Looks at the USB ports since the upload.
    looks: u8,
}

/// Looks at the ports before the LEDs are sent: a pad that restarts is still listed for a
/// moment after the upload, at the address it is about to lose.
const LED_SETTLE_LOOKS: u8 = 3;
/// Looks after which a keyboard that is not back on its port is given up.
const LED_GIVE_UP_LOOKS: u8 = 15;

pub struct SystemPage {
    devel: DevelOptions,
    dir: PathBuf,
    path: PathBuf,
    file: Option<SystemFile>,
    header: String,
    devices: Vec<ListedDevice>,
    entries: ListState,
    /// Result of the last "upload all", per entry.
    results: Vec<Option<Result<String, String>>>,
    /// Picking a plugged keyboard that no entry claims, for the selected entry.
    assigning: Option<ListState>,
    status: Line<'static>,
    /// Scan USB on `l` (off in unit tests, which give their own devices).
    scan: bool,
    /// Entries whose last upload was refused for permissions: `S` retries them with sudo.
    denied: Vec<usize>,
    sudo_request: Option<Vec<SudoJob>>,
    /// The one-by-one mode, while it runs.
    one: Option<OneByOne>,
}

impl SystemPage {
    pub fn new(devel: DevelOptions, dir: PathBuf, path: PathBuf) -> Self {
        let mut page = Self::with_devices(devel, dir, path, vec![]);
        page.scan = true;
        page.rescan();
        page
    }

    pub fn with_devices(devel: DevelOptions, dir: PathBuf, path: PathBuf, devices: Vec<ListedDevice>) -> Self {
        let mut page = Self {
            devel,
            dir,
            path,
            file: None,
            header: String::new(),
            devices,
            entries: ListState::default(),
            results: vec![],
            assigning: None,
            status: Line::default(),
            scan: false,
            denied: vec![],
            sudo_request: None,
            one: None,
        };
        page.reload();
        // Offered again next time only if it opened: a mistyped path is not remembered.
        if page.file.is_some() {
            let _ = std::fs::write(last_path_file(&page.dir), page.path.display().to_string());
        }
        page
    }

    fn reload(&mut self) {
        match SystemFile::load(&self.path) {
            Ok((file, header)) => {
                self.results = vec![None; file.keyboards.len()];
                self.entries.select(if file.keyboards.is_empty() { None } else { Some(self.entries.selected().unwrap_or(0).min(file.keyboards.len() - 1)) });
                let plugged = (0..file.keyboards.len()).filter(|&i| self.device_for(&file, i).is_some()).count();
                self.status = Line::from(format!("{} keyboard(s) in this system, {plugged} plugged in. u uploads them all.", file.keyboards.len()));
                self.file = Some(file);
                self.header = header;
            }
            Err(err) => {
                self.file = None;
                self.status = Line::from(format!("✗ {err:#}")).red();
            }
        }
    }

    fn rescan(&mut self) {
        if self.scan {
            match crate::list::list_devices(false) {
                Ok(devices) => self.devices = devices.into_iter().filter(|d| !d.models.is_empty()).collect(),
                Err(err) => {
                    self.status = Line::from(format!("✗ USB scan failed: {err:#}")).red();
                    return;
                }
            }
        }
        self.reload();
    }

    fn device_for<'a>(&'a self, file: &SystemFile, index: usize) -> Option<&'a ListedDevice> {
        let entry = file.keyboards.get(index)?;
        self.devices.iter().find(|d| entry.claims(d))
    }

    fn claimed_by(&self, device: &ListedDevice) -> Vec<usize> {
        let Some(file) = &self.file else { return vec![] };
        (0..file.keyboards.len()).filter(|&i| file.keyboards[i].claims(device)).collect()
    }

    fn unclaimed(&self) -> Vec<&ListedDevice> {
        self.devices.iter().filter(|d| self.claimed_by(d).is_empty()).collect()
    }

    /// Compared with what this tool last uploaded to that keyboard.
    fn on_pad(&self, entry: &SystemEntry, device: &ListedDevice) -> Span<'static> {
        let record = uploaded_record(&self.dir, device);
        match EditableConfig::load(&record) {
            Err(_) => Span::raw("never uploaded by this tool").dark_gray(),
            Ok(sent) => {
                let age = std::fs::metadata(&record).and_then(|m| m.modified()).ok().map_or_else(String::new, ago);
                if sent == entry.mapping {
                    Span::raw(format!("matches last upload ({age})")).green()
                } else {
                    Span::raw(format!("differs from last upload ({age})")).yellow()
                }
            }
        }
    }

    /// The sudo job of an entry for `device`, with the LED commands its setting gives
    /// this model (none for a setting the page already refused).
    fn sudo_job(file: &SystemFile, index: usize, device: &ListedDevice, mapping_path: PathBuf) -> SudoJob {
        let entry = &file.keyboards[index];
        let model = device.models.first().map(|m| m.model.clone());
        let led = Self::led_of(file, entry).and_then(|setting| {
            let commands = led_commands(setting, model.as_deref().unwrap_or("")).ok()?;
            (!commands.is_empty()).then(|| (setting.to_string(), commands))
        });
        SudoJob { index, name: entry.name.clone(), address: (device.bus, device.address), mapping_path, model, port: device.port_path.clone(), led }
    }

    /// The LED setting of an entry: its own, else the file's.
    fn led_of<'a>(file: &'a SystemFile, entry: &'a SystemEntry) -> Option<&'a str> {
        entry.led.as_deref().or(file.led.as_deref())
    }

    /// Uploads the entry's mapping to `device`: what happened, and the keyboard's model.
    fn upload_keys(&self, entry: &SystemEntry, device: &ListedDevice) -> Result<(String, String), String> {
        let at = format!("{}:{}", device.bus, device.address);
        match upload_mapping(&self.devel, &self.dir, device, &entry.mapping) {
            Ok(Uploaded { model, recorded: Ok(()) }) => Ok((format!("uploaded to the {model} at {at}"), model)),
            Ok(Uploaded { model, recorded: Err(err) }) => Ok((format!("uploaded to the {model} at {at}, not recorded: {err:#}"), model)),
            Err(err) => Err(format!("upload to {at} failed: {err:#}")),
        }
    }

    /// Sends the `led` commands to the keyboard at `address`. The error names the command.
    fn send_leds(&self, address: (u8, u8), model: &str, commands: &[Vec<String>]) -> Result<(), String> {
        let mut devel = self.devel.clone();
        devel.address = Some(address);
        for args in commands {
            crate::set_led(&devel, model.parse().ok(), args.clone()).map_err(|err| format!("led {} at {}:{}: {err:#}", args.join(" "), address.0, address.1))?;
        }
        Ok(())
    }

    /// Uploads the entry's mapping to `device`, then sets its LEDs when the file asks.
    /// A mapping that went through with LEDs that did not is an error: the keyboard is
    /// not as the file describes it.
    fn upload_entry(&self, file: &SystemFile, entry: &SystemEntry, device: &ListedDevice) -> Result<String, String> {
        let (text, model) = self.upload_keys(entry, device)?;
        let Some(setting) = Self::led_of(file, entry) else { return Ok(text) };
        let commands = led_commands(setting, &model)?;
        if commands.is_empty() {
            return Ok(format!("{text}, no LED to set on this model"));
        }
        // A ch57x-1 restarts after the upload and after each LED command: it is found again
        // by its port before every command. Not in unit tests, which have no USB bus.
        let mut address = (device.bus, device.address);
        for args in &commands {
            if self.scan {
                address = address_after_upload(device.port_path.as_deref(), address);
            }
            if let Err(err) = self.send_leds(address, &model, std::slice::from_ref(args)) {
                return Err(format!("{text}, but its LED is not set ({err})"));
            }
        }
        Ok(format!("{text}, LED {setting}"))
    }

    /// Why this entry cannot be uploaded to `device`, if it cannot.
    fn refusal(&self, index: usize, device: &ListedDevice) -> Option<String> {
        let file = self.file.as_ref()?;
        let entry = &file.keyboards[index];
        let others: Vec<&str> = self.claimed_by(device).into_iter().filter(|&i| i != index).map(|i| file.keyboards[i].name.as_str()).collect();
        if !others.is_empty() {
            return Some(format!("this keyboard is also claimed by {}", others.join(", ")));
        }
        if let Some(model) = &entry.mapping.model
            && !device.models.iter().any(|m| &m.model == model)
        {
            let plugged = device.models.first().map_or("unknown", |m| m.model.as_str());
            return Some(format!("the mapping is for {model}, the keyboard is a {plugged}"));
        }
        if let Some(Err(problem)) = Self::led_of(file, entry).map(|led| led_commands(led, "")) {
            return Some(problem);
        }
        if let Some(problem) = entry.mapping.first_invalid() {
            return Some(problem);
        }
        None
    }

    fn upload_all(&mut self) {
        let Some(file) = self.file.clone() else { return };
        let (mut uploaded, mut failed, mut missing) = (0, 0, 0);
        for index in 0..file.keyboards.len() {
            let Some(device) = self.device_for(&file, index).cloned() else {
                self.results[index] = None;
                missing += 1;
                continue;
            };
            let result = match self.refusal(index, &device) {
                Some(reason) => Err(format!("not uploaded: {reason}")),
                None => self.upload_entry(&file, &file.keyboards[index], &device),
            };
            match &result {
                Ok(_) => uploaded += 1,
                Err(_) => failed += 1,
            }
            self.results[index] = Some(result);
        }
        let text = format!("{uploaded} uploaded, {failed} failed, {missing} not plugged in.");
        self.status = if failed == 0 && uploaded > 0 { Line::from(format!("✓ {text}")).green() } else if failed > 0 { Line::from(format!("✗ {text}")).red() } else { Line::from(text) };
        self.note_denied();
    }

    /// Finds the uploads refused for permissions, and offers `S` for them.
    fn note_denied(&mut self) {
        self.denied = (0..self.results.len())
            .filter(|&i| matches!(&self.results[i], Some(Err(err)) if err.contains("Access denied")))
            .collect();
        if !self.denied.is_empty() {
            let mut spans = self.status.spans.clone();
            spans.push(Span::raw(format!("  S retries {} with sudo (asks your password).", self.denied.len())).yellow());
            self.status = Line::from(spans);
        }
    }

    fn request_sudo(&mut self) {
        let Some(file) = &self.file else { return };
        let mut jobs = vec![];
        for &index in &self.denied {
            let Some(device) = self.device_for(file, index) else { continue };
            let entry = &file.keyboards[index];
            let mapping_path = std::env::temp_dir().join(format!("ch57x-sudo-{}-{index}.yaml", std::process::id()));
            if let Err(err) = entry.mapping.save(&mapping_path) {
                self.results[index] = Some(Err(format!("not retried with sudo: {err:#}")));
                continue;
            }
            jobs.push(Self::sudo_job(file, index, device, mapping_path));
        }
        if !jobs.is_empty() {
            self.sudo_request = Some(jobs);
        }
    }

    /// The jobs `S` asked for, for the app to run outside the screen (sudo needs the terminal).
    pub fn take_sudo_request(&mut self) -> Option<Vec<SudoJob>> {
        self.sudo_request.take()
    }

    /// The outcome of each sudo upload: shown on its entry, and recorded like a normal upload.
    pub fn sudo_finished(&mut self, outcomes: Vec<(SudoJob, Result<(), String>)>) {
        let (mut uploaded, mut failed) = (0, 0);
        for (job, outcome) in outcomes {
            let _ = std::fs::remove_file(&job.mapping_path);
            let at = format!("{}:{}", job.address.0, job.address.1);
            self.results[job.index] = Some(match outcome {
                Ok(()) => {
                    uploaded += 1;
                    let device = self.devices.iter().find(|d| (d.bus, d.address) == job.address).cloned();
                    let mapping = self.file.as_ref().map(|f| f.keyboards[job.index].mapping.clone());
                    let recorded = match (device, mapping) {
                        (Some(device), Some(mapping)) => {
                            let record = uploaded_record(&self.dir, &device);
                            std::fs::create_dir_all(record.parent().unwrap_or(&self.dir)).map_err(anyhow::Error::from).and_then(|()| mapping.save(&record))
                        }
                        _ => Err(anyhow::anyhow!("keyboard no longer listed")),
                    };
                    let led = job.led.as_ref().map_or(String::new(), |(setting, _)| format!(", LED {setting}"));
                    match recorded {
                        Ok(()) => Ok(format!("uploaded with sudo to {at}{led}")),
                        Err(err) => Ok(format!("uploaded with sudo to {at}{led}, not recorded: {err:#}")),
                    }
                }
                Err(err) => {
                    failed += 1;
                    Err(format!("with sudo at {at}: {err}"))
                }
            });
        }
        self.denied.clear();
        let text = format!("With sudo: {uploaded} uploaded, {failed} failed.");
        self.status = if failed == 0 { Line::from(format!("✓ {text}")).green() } else { Line::from(format!("✗ {text}")).red() };
        // In the one-by-one mode, a sudo upload that worked counts like a normal one.
        if let Some(one) = &mut self.one {
            one.progress.push(match self.results.get(one.index) {
                Some(Some(Ok(_))) => "✓ sent again with sudo".to_string(),
                _ => "✗ not sent with sudo".to_string(),
            });
            if matches!(self.results.get(one.index), Some(Some(Ok(_)))) {
                one.uploaded += 1;
                one.step = Step::Uploaded;
            }
            self.one_by_one_status(None);
        }
    }

    /// Whether the page wants `tick` called while no key is pressed (the one-by-one mode
    /// watches keyboards being plugged in and out).
    pub fn wants_tick(&self) -> bool {
        self.one.is_some()
    }

    /// Looks at the plugged keyboards again and moves the one-by-one mode on.
    pub fn tick(&mut self) {
        if self.one.is_none() {
            return;
        }
        if self.scan {
            match crate::list::list_devices(false) {
                Ok(devices) => self.devices = devices.into_iter().filter(|d| !d.models.is_empty()).collect(),
                Err(err) => {
                    self.status = Line::from(format!("✗ USB scan failed: {err:#}")).red();
                    return;
                }
            }
        }
        self.one_by_one_step();
    }

    fn start_one_by_one(&mut self) {
        let Some(file) = &self.file else { return };
        let Some(index) = self.entries.selected() else { return };
        if index >= file.keyboards.len() {
            return;
        }
        self.results = vec![None; file.keyboards.len()];
        self.denied.clear();
        let step = if self.devices.is_empty() { Step::Plug } else { Step::Clear };
        self.one = Some(OneByOne { index, step, seen: None, uploaded: 0, skipped: 0, progress: vec![], led: None });
        self.one_by_one_status(None);
    }

    fn stop_one_by_one(&mut self, finished: bool) {
        let Some(one) = self.one.take() else { return };
        let text = format!("{} uploaded, {} skipped.", one.uploaded, one.skipped);
        self.status = if finished {
            Line::from(format!("✓ One by one finished: {text}")).green()
        } else {
            Line::from(format!("One by one stopped: {text}"))
        };
    }

    /// The next entry, or the end of the mode after the last one.
    fn one_by_one_next(&mut self) {
        let count = self.file.as_ref().map_or(0, |f| f.keyboards.len());
        let plugged = self.devices.len();
        let Some(one) = &mut self.one else { return };
        one.index += 1;
        one.seen = None;
        one.progress.clear();
        one.led = None;
        one.step = if plugged == 0 { Step::Plug } else { Step::Clear };
        let index = one.index;
        if index >= count {
            self.stop_one_by_one(true);
            return;
        }
        self.entries.select(Some(index));
        self.one_by_one_status(None);
    }

    fn one_by_one_step(&mut self) {
        if self.one.as_ref().is_some_and(|one| one.led.is_some()) {
            self.one_by_one_led();
            return;
        }
        let Some(one) = &self.one else { return };
        let (index, step, seen) = (one.index, one.step, one.seen);
        match one_by_one_act(step, self.devices.len()) {
            Act::Wait | Act::TooMany => {
                if let Some(one) = &mut self.one {
                    one.seen = None;
                }
                self.one_by_one_status(None);
            }
            Act::AskPlug => {
                if let Some(one) = &mut self.one {
                    one.step = Step::Plug;
                }
                self.one_by_one_status(None);
            }
            Act::Next => self.one_by_one_next(),
            Act::Upload => {
                let device = self.devices[0].clone();
                let address = (device.bus, device.address);
                let at = format!("{}:{}", device.bus, device.address);
                if seen != Some(address) {
                    let model = device.models.first().map_or("unknown", |m| m.model.as_str());
                    if let Some(one) = &mut self.one {
                        one.seen = Some(address);
                        one.progress = vec![format!("✓ keyboard seen at {at} ({model})"), "… sending the keys".to_string()];
                    }
                    self.results[index] = None;
                    self.one_by_one_status(Some(Line::from("keyboard seen, sending the keys…")));
                    return;
                }
                let Some(file) = &self.file else { return };
                let entry = file.keyboards[index].clone();
                let setting = Self::led_of(file, &entry).map(str::to_string);
                if let Some(reason) = self.one_by_one_refusal(&entry, &device) {
                    self.one_by_one_done(Err(format!("not uploaded: {reason}")));
                    return;
                }
                let (text, model) = match self.upload_keys(&entry, &device) {
                    Ok(sent) => sent,
                    Err(err) => {
                        self.one_by_one_progress(format!("✗ keys not sent to {at}"));
                        self.one_by_one_done(Err(err));
                        return;
                    }
                };
                self.one_by_one_progress(format!("✓ keys sent to the {model} at {at}"));
                let led = match setting.map(|setting| (led_commands(&setting, &model), setting)).map(|(commands, setting)| (setting, commands)) {
                    None => None,
                    Some((_, Err(problem))) => {
                        self.one_by_one_done(Err(format!("{text}, but its LED is not set ({problem})")));
                        return;
                    }
                    Some((setting, Ok(commands))) => Some((setting, commands)),
                };
                match led {
                    None => self.one_by_one_done(Ok(text)),
                    Some((_, commands)) if commands.is_empty() => {
                        self.one_by_one_progress(format!("✓ no LED to set on a {model}"));
                        self.one_by_one_done(Ok(format!("{text}, no LED to set on this model")));
                    }
                    Some((setting, commands)) => {
                        if let Some(one) = &mut self.one {
                            one.progress.push("… looking at the USB ports until the keyboard is back (it may restart)".to_string());
                            one.led = Some(PendingLed { text, model, setting, commands, port: device.port_path.clone(), before: address, looks: 0 });
                        }
                        self.one_by_one_status(Some(Line::from("keys sent, LEDs next: leave the keyboard plugged in…")));
                    }
                }
            }
        }
    }

    /// Replaces the step in progress (`… `) of the keyboard being programmed by `line`.
    fn one_by_one_progress(&mut self, line: String) {
        let Some(one) = &mut self.one else { return };
        if one.progress.last().is_some_and(|last| last.starts_with('…')) {
            one.progress.pop();
        }
        one.progress.push(line);
    }

    /// The end of one keyboard's programming: its result, then the wait for its unplugging
    /// (or for a new try).
    fn one_by_one_done(&mut self, result: Result<String, String>) {
        let Some(one) = &mut self.one else { return };
        let ok = result.is_ok();
        self.results[one.index] = Some(result);
        one.seen = None;
        one.led = None;
        if ok {
            one.uploaded += 1;
            one.step = Step::Uploaded;
        } else {
            // Unplugging and plugging it again tries this entry again.
            one.step = Step::Clear;
        }
        self.one_by_one_status(None);
    }

    /// Keys are in: once the keyboard is back on its port, sends its LED commands.
    fn one_by_one_led(&mut self) {
        let Some(led) = self.one.as_mut().and_then(|one| one.led.as_mut()) else { return };
        led.looks += 1;
        let looks = led.looks;
        if looks < LED_SETTLE_LOOKS {
            return;
        }
        let found = match &led.port {
            Some(port) => address_on_port(&self.devices, port),
            None => Some(led.before),
        };
        let Some(address) = found else {
            if looks >= LED_GIVE_UP_LOOKS {
                let text = led.text.clone();
                self.one_by_one_progress("✗ the keyboard did not come back on its port".to_string());
                self.one_by_one_done(Err(format!("{text}, but its LED is not set: the keyboard did not come back on its port")));
            } else {
                self.one_by_one_progress(format!("… looking at the USB ports until the keyboard is back (look {looks})"));
            }
            return;
        };
        // One command per return of the keyboard: a ch57x-1 restarts after each of them.
        let Some(mut led) = self.one.as_mut().and_then(|one| one.led.take()) else { return };
        let moved = if address == led.before { "same address".to_string() } else { format!("was {}:{}", led.before.0, led.before.1) };
        self.one_by_one_progress(format!("✓ keyboard list refreshed: back at {}:{} ({moved})", address.0, address.1));
        let args = led.commands.remove(0);
        let sent = format!("led {}", args.join(" "));
        if let Err(err) = self.send_leds(address, &led.model, std::slice::from_ref(&args)) {
            self.one_by_one_progress(format!("✗ {sent} not sent"));
            self.one_by_one_done(Err(format!("{}, but its LED is not set ({err})", led.text)));
            return;
        }
        self.one_by_one_progress(format!("✓ {sent} sent at {}:{}", address.0, address.1));
        if led.commands.is_empty() {
            self.one_by_one_done(Ok(format!("{}, LED {}", led.text, led.setting)));
            return;
        }
        led.before = address;
        led.looks = 0;
        if let Some(one) = &mut self.one {
            one.progress.push("… looking at the USB ports until the keyboard is back (it may restart)".to_string());
            one.led = Some(led);
        }
    }

    /// Why `entry` cannot go to the single plugged keyboard. Unlike `refusal`, who claims
    /// the keyboard in the file does not matter here.
    fn one_by_one_refusal(&self, entry: &SystemEntry, device: &ListedDevice) -> Option<String> {
        if let Some(model) = &entry.mapping.model
            && !device.models.iter().any(|m| &m.model == model)
        {
            let plugged = device.models.first().map_or("unknown", |m| m.model.as_str());
            return Some(format!("the mapping is for {model}, the keyboard is a {plugged}"));
        }
        if let Some(Err(problem)) = self.file.as_ref().and_then(|file| Self::led_of(file, entry)).map(|led| led_commands(led, "")) {
            return Some(problem);
        }
        entry.mapping.first_invalid()
    }

    /// What to do now, in the status line. `over` replaces the usual sentence.
    fn one_by_one_status(&mut self, over: Option<Line<'static>>) {
        let Some(one) = &self.one else { return };
        let Some(file) = &self.file else { return };
        let Some(entry) = file.keyboards.get(one.index) else { return };
        let name = entry.name.as_str();
        let plugged = self.devices.len();
        let position = format!("One by one, {}/{}: ", one.index + 1, file.keyboards.len());
        if let Some(over) = over {
            let mut spans = vec![Span::raw(position)];
            spans.extend(over.spans);
            self.status = Line::from(spans);
            return;
        }
        let failed = matches!(&self.results[one.index], Some(Err(_)));
        self.status = match one.step {
            Step::Clear if self.one_by_one_denied() => Line::from(format!("{position}✗ {name} was refused for permissions. S retries with sudo (asks your password), or s to skip.")).yellow(),
            Step::Clear if failed => Line::from(format!("{position}✗ {name} was not uploaded. Unplug the keyboard and plug it in again to retry, or s to skip.")).red(),
            Step::Clear => Line::from(format!("{position}{plugged} keyboard(s) plugged in. Unplug them all, then plug in {name}'s.")).yellow(),
            Step::Plug if plugged > 1 => Line::from(format!("{position}{plugged} keyboards plugged in. Leave only {name}'s.")).yellow(),
            Step::Plug => Line::from(format!("{position}plug in {name}'s keyboard, alone. It is uploaded as soon as it is seen.")),
            Step::Uploaded => match file.keyboards.get(one.index + 1) {
                Some(next) => Line::from(format!("{position}✓ {name} is uploaded. Unplug it; next is {}.", next.name)).green(),
                None => Line::from(format!("{position}✓ {name} is uploaded. Unplug it to finish.")).green(),
            },
        };
    }

    /// Whether the asked entry's upload was refused for permissions, and its keyboard is
    /// still the only one plugged in: `S` can then retry it with sudo.
    fn one_by_one_denied(&self) -> bool {
        let Some(one) = &self.one else { return false };
        self.devices.len() == 1 && matches!(self.results.get(one.index), Some(Some(Err(err))) if err.contains("Access denied"))
    }

    fn request_sudo_one_by_one(&mut self) {
        let (Some(one), Some(file), Some(device)) = (&self.one, &self.file, self.devices.first()) else { return };
        let index = one.index;
        let entry = &file.keyboards[index];
        let mapping_path = std::env::temp_dir().join(format!("ch57x-sudo-{}-{index}.yaml", std::process::id()));
        match entry.mapping.save(&mapping_path) {
            Ok(()) => self.sudo_request = Some(vec![Self::sudo_job(file, index, device, mapping_path)]),
            Err(err) => self.results[index] = Some(Err(format!("not retried with sudo: {err:#}"))),
        }
    }

    fn skip_one_by_one(&mut self) {
        let Some(one) = &mut self.one else { return };
        // A keyboard already uploaded is not a skip: only the wait for its unplugging ends.
        if one.step != Step::Uploaded {
            one.skipped += 1;
        }
        self.one_by_one_next();
    }

    fn start_assign(&mut self) {
        let Some(index) = self.entries.selected() else { return };
        let Some(file) = &self.file else { return };
        let name = file.keyboards[index].name.clone();
        if self.unclaimed().is_empty() {
            self.status = Line::from(format!("Every plugged keyboard already belongs to an entry. Plug {name}'s keyboard in, then press l."));
            return;
        }
        self.assigning = Some(ListState::default().with_selected(Some(0)));
        self.status = Line::from(format!("Pick the keyboard of {name}. Two identical pads? Unplug one, press l, and see which stays."));
    }

    fn assign(&mut self, pick: usize) {
        let Some(index) = self.entries.selected() else { return };
        let Some(device) = self.unclaimed().get(pick).map(|d| (*d).clone()) else { return };
        let Some(file) = &mut self.file else { return };
        let entry = &mut file.keyboards[index];
        match &device.serial_number {
            Some(serial) => {
                entry.serial = Some(serial.clone());
                entry.port = None;
            }
            None => {
                entry.serial = None;
                entry.port = device.port_path.clone();
            }
        }
        let place = entry.place();
        let name = entry.name.clone();
        self.status = match file.save(&self.path, &self.header) {
            Ok(()) => Line::from(format!("✓ {name} is the keyboard at {place}. Saved {}.", self.path.display())).green(),
            Err(err) => Line::from(format!("✗ {err:#}")).red(),
        };
        self.results[index] = None;
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Outcome {
        if let Some(pick) = &mut self.assigning {
            match key.code {
                KeyCode::Up | KeyCode::Char('k') => pick.select_previous(),
                KeyCode::Down | KeyCode::Char('j') => pick.select_next(),
                KeyCode::Enter => {
                    let chosen = pick.selected().unwrap_or(0);
                    self.assigning = None;
                    self.assign(chosen);
                }
                KeyCode::Esc => {
                    self.assigning = None;
                    self.status = Line::from("Nothing assigned.");
                }
                _ => {}
            }
            return Outcome::Stay;
        }
        if self.one.is_some() {
            match key.code {
                KeyCode::Char('s') => self.skip_one_by_one(),
                KeyCode::Char('S') if self.one_by_one_denied() => self.request_sudo_one_by_one(),
                KeyCode::Esc | KeyCode::Char('q') => self.stop_one_by_one(false),
                _ => {}
            }
            return Outcome::Stay;
        }
        match key.code {
            KeyCode::Char('o') => self.start_one_by_one(),
            KeyCode::Esc | KeyCode::Char('q') => return Outcome::Back,
            KeyCode::Up | KeyCode::Char('k') => self.entries.select_previous(),
            KeyCode::Down | KeyCode::Char('j') => self.entries.select_next(),
            KeyCode::Char('u') => self.upload_all(),
            KeyCode::Char('S') if !self.denied.is_empty() => self.request_sudo(),
            KeyCode::Char('a') => self.start_assign(),
            KeyCode::Char('l') => self.rescan(),
            _ => {}
        }
        Outcome::Stay
    }

    pub fn draw(&mut self, frame: &mut Frame) {
        let [header, body, status, footer] =
            Layout::vertical([Constraint::Length(1), Constraint::Min(0), Constraint::Length(2), Constraint::Length(1)]).areas(frame.area());
        let file_name = self.path.file_name().map_or(String::new(), |n| n.to_string_lossy().to_string());
        frame.render_widget(title_line("System", &file_name), header);

        let unclaimed: Vec<ListedDevice> = self.unclaimed().into_iter().cloned().collect();
        let [top, bottom] = Layout::vertical([Constraint::Min(0), Constraint::Length(unclaimed.len().max(1) as u16 + 2)]).areas(body);

        let title = match &self.file {
            Some(file) => format!(" {} ", file.name.as_deref().unwrap_or("Keyboards")),
            None => " Keyboards ".to_string(),
        };
        let items: Vec<ListItem> = match &self.file {
            None => vec![],
            Some(file) => file
                .keyboards
                .iter()
                .enumerate()
                .map(|(i, entry)| {
                    let model = entry.mapping.model.as_deref().unwrap_or("any model");
                    let first = Line::from(vec![
                        Span::raw(entry.name.clone()).bold(),
                        Span::raw(format!("  {} · {model}", entry.place())).dark_gray(),
                    ]);
                    let asked = self.one.as_ref().filter(|one| one.index == i).map(|one| one.step);
                    let mut second = match self.device_for(file, i) {
                        _ if asked == Some(Step::Plug) => vec![Span::raw("  ➜ plug this keyboard in, alone").fg(ACCENT)],
                        _ if asked == Some(Step::Clear) => vec![Span::raw("  ➜ unplug every keyboard first").fg(ACCENT)],
                        _ if asked == Some(Step::Uploaded) => vec![Span::raw("  ➜ unplug it").fg(ACCENT)],
                        Some(device) => vec![
                            Span::raw(format!("  ● plugged at {}:{} · ", device.bus, device.address)).green(),
                            self.on_pad(entry, device),
                        ],
                        None if entry.port.is_none() && entry.serial.is_none() => vec![Span::raw("  ○ no keyboard assigned: a to pick one").dark_gray()],
                        None => vec![Span::raw("  ○ not plugged in").dark_gray()],
                    };
                    let mut lines = vec![first, Line::from(std::mem::take(&mut second))];
                    let led = Self::led_of(file, entry).map_or(String::new(), |led| format!("   led {led}"));
                    lines.push(Line::from(format!("    sends  {}{led}", sends(&entry.mapping))));
                    for step in self.one.iter().filter(|one| one.index == i).flat_map(|one| &one.progress) {
                        let line = Span::raw(format!("      {step}"));
                        lines.push(Line::from(if step.starts_with('✓') { line.green() } else if step.starts_with('✗') { line.red() } else { line.fg(ACCENT) }));
                    }
                    if let Some(result) = &self.results[i] {
                        lines.push(Line::from(match result {
                            Ok(text) => Span::raw(format!("  ✓ {text}")).green(),
                            Err(text) => Span::raw(format!("  ✗ {text}")).red(),
                        }));
                    }
                    ListItem::new(Text::from(lines))
                })
                .collect(),
        };
        let list = List::new(items)
            .block(Block::bordered().title(title).title_bottom(Line::from(format!(" {} ", self.path.display())).dark_gray()))
            .highlight_style(Style::new().fg(ACCENT))
            .highlight_symbol("▶ ");
        frame.render_stateful_widget(list, top, &mut self.entries);

        let picking = self.assigning.is_some();
        let rows: Vec<ListItem> = if unclaimed.is_empty() {
            vec![ListItem::new(Line::from("  none").dark_gray())]
        } else {
            unclaimed
                .iter()
                .map(|d| {
                    let model = d.models.first().map_or("unknown", |m| m.model.as_str());
                    let place = match (&d.serial_number, &d.port_path) {
                        (Some(serial), _) => format!("serial {serial}"),
                        (None, Some(port)) => format!("port {port}"),
                        (None, None) => "no port".to_string(),
                    };
                    let record = uploaded_record(&self.dir, d);
                    let last = match std::fs::metadata(&record).and_then(|m| m.modified()) {
                        Ok(time) => format!("last upload from here {}", ago(time)),
                        Err(_) => "never uploaded from here".to_string(),
                    };
                    ListItem::new(Line::from(format!("{model}  {place}  at {}:{}  · {last}", d.bus, d.address)))
                })
                .collect()
        };
        let title = if picking { format!(" Pick a keyboard ({}) ", unclaimed.len()) } else { format!(" Not in this system ({}) ", unclaimed.len()) };
        let block = Block::bordered().title(title).border_style(if picking { Style::new().fg(ACCENT) } else { Style::new().fg(Color::DarkGray) });
        let others = List::new(rows).block(block).highlight_style(Style::new().fg(ACCENT).reversed()).highlight_symbol("▶ ");
        let mut pick = self.assigning.unwrap_or_default();
        frame.render_stateful_widget(others, bottom, &mut pick);

        frame.render_widget(Paragraph::new(self.status.clone()).wrap(Wrap { trim: false }), status);
        let mut keys: Vec<(&str, &str)> = if picking {
            vec![("↑↓", "keyboard"), ("Enter", "assign"), ("Esc", "cancel")]
        } else if self.one.is_some() {
            let mut keys = vec![("s", "skip this keyboard"), ("Esc", "stop")];
            if self.one_by_one_denied() {
                keys.insert(0, ("S", "retry with sudo"));
            }
            keys
        } else {
            vec![("↑↓", "select"), ("u", "upload all"), ("o", "one by one"), ("a", "assign a keyboard"), ("l", "rescan + reload"), ("Esc", "back")]
        };
        if !picking && !self.denied.is_empty() {
            keys.insert(2, ("S", "retry with sudo"));
        }
        frame.render_widget(help_line(&keys), footer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::list::ListedModel;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::KeyModifiers;

    const SYSTEM: &str = r#"# Two players, one spare entry.
# Second comment line.
name: Test controller
keyboards:
  - name: Player 1
    port: "1-1.2"
    mapping:
      model: ch57x-2
      rows: 1
      columns: 3
      knobs: 1
      layers:
        - buttons: [["d", "e", "f13"]]
          knobs: [{ ccw: "c", press: "f14", cw: "b" }]
  - name: Player 2
    port: "1-1.4"
    mapping:
      model: ch57x-2
      rows: 1
      columns: 3
      knobs: 1
      layers:
        - buttons: [["h", "i", "f13"]]
          knobs: [{ ccw: "g", press: "f14", cw: "f" }]
  - name: Player 3
    port: null
    mapping:
      model: ch57x-2
      rows: 1
      columns: 3
      knobs: 1
      layers:
        - buttons: [["l", "n", "f13"]]
          knobs: [{ ccw: "k", press: "f14", cw: "j" }]
"#;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    /// Addresses 250+ exist on no bus: an upload to them fails without reaching a pad.
    fn pad(address: u8, port: &str) -> ListedDevice {
        ListedDevice {
            bus: 1,
            address,
            port_path: Some(port.to_string()),
            vendor_id: "0x1189".into(),
            product_id: "0x8890".into(),
            models: vec![ListedModel { model: "ch57x-2".into(), endpoint: "0x02".into(), interface: Some(1) }],
            manufacturer: None,
            product: None,
            serial_number: None,
            open_error: None,
            interfaces: vec![],
        }
    }

    fn setup(name: &str, devices: Vec<ListedDevice>) -> (SystemPage, PathBuf) {
        let dir = std::env::temp_dir().join(format!("ch57x-system-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("system.yaml");
        std::fs::write(&path, SYSTEM).unwrap();
        (SystemPage::with_devices(DevelOptions::default(), dir.clone(), path, devices), dir)
    }

    fn screen(page: &mut SystemPage) -> String {
        let mut terminal = Terminal::new(TestBackend::new(140, 30)).unwrap();
        terminal.draw(|frame| page.draw(frame)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..buffer.area.height)
            .map(|y| (0..buffer.area.width).map(|x| buffer[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn line_with<'a>(text: &'a str, needle: &str) -> &'a str {
        text.lines().find(|l| l.contains(needle)).unwrap_or_else(|| panic!("no line with {needle:?} in\n{text}"))
    }

    #[test]
    fn lists_each_entry_plugged_or_missing_and_the_keyboards_it_does_not_describe() {
        // Red if entries were matched by USB address: the pad at 1-1.2 has address 250.
        let (mut page, _) = setup("list", vec![pad(250, "1-1.2"), pad(251, "1-1.9")]);
        let text = screen(&mut page);
        assert!(text.contains("Test controller"), "{text}");
        let lines: Vec<&str> = text.lines().collect();
        let p1 = lines.iter().position(|l| l.contains("Player 1")).unwrap();
        assert!(lines[p1].contains("port 1-1.2"));
        assert!(lines[p1 + 1].contains("plugged at 1:250"), "{text}");
        let p2 = lines.iter().position(|l| l.contains("Player 2")).unwrap();
        assert!(lines[p2 + 1].contains("not plugged in"), "{text}");
        let p3 = lines.iter().position(|l| l.contains("Player 3")).unwrap();
        assert!(lines[p3 + 1].contains("no keyboard assigned"), "{text}");
        assert!(text.contains("Not in this system (1)"), "{text}");
        assert!(line_with(&text, "port 1-1.9").contains("at 1:251"));
    }

    #[test]
    fn upload_all_tries_every_plugged_entry_and_never_a_keyboard_outside_the_file() {
        // Red if the loop stopped at the first failure (Player 2 would get no result), or
        // if it walked the plugged devices instead of the entries (1:252 would be tried).
        let (mut page, _) = setup("upload", vec![pad(250, "1-1.2"), pad(251, "1-1.4"), pad(252, "1-1.9")]);
        page.handle_key(key(KeyCode::Char('u')));
        let text = screen(&mut page);
        assert!(line_with(&text, "upload to 1:250 failed").contains('✗'), "{text}");
        assert!(text.contains("upload to 1:251 failed"), "{text}");
        assert!(!text.contains("1:252 failed"), "{text}");
        assert!(text.contains("0 uploaded, 2 failed, 1 not plugged in."), "{text}");
    }

    #[test]
    fn a_permission_refusal_is_retried_with_sudo_and_recorded() {
        let (mut page, dir) = setup("sudo", vec![pad(250, "1-1.2"), pad(251, "1-1.4")]);
        page.results[0] = Some(Err("upload to 1:250 failed: claim interface: Access denied (insufficient permissions)".into()));
        page.results[1] = Some(Err("upload to 1:251 failed: no endpoint".into()));
        page.note_denied();
        let text = screen(&mut page);
        assert!(text.contains("S retries 1 with sudo"), "{text}");
        page.handle_key(key(KeyCode::Char('S')));
        let jobs = page.take_sudo_request().expect("S asks the app for sudo");
        // Red if every failure is retried: only the refused one needs sudo.
        assert_eq!(jobs.len(), 1);
        assert_eq!((jobs[0].index, jobs[0].address), (0, (1, 250)));
        let written = std::fs::read_to_string(&jobs[0].mapping_path).unwrap();
        assert!(written.contains("\"d\""), "the entry's mapping goes to the upload command: {written}");
        let path = jobs[0].mapping_path.clone();

        page.sudo_finished(jobs.into_iter().map(|j| (j, Ok(()))).collect());
        let text = screen(&mut page);
        assert!(text.contains("uploaded with sudo to 1:250"), "{text}");
        assert!(!path.exists(), "the temporary mapping is removed");
        assert!(uploaded_record(&dir, &pad(250, "1-1.2")).exists(), "recorded like a normal upload");
        assert!(page.take_sudo_request().is_none() && page.denied.is_empty());
    }

    #[test]
    fn refuses_a_mapping_for_another_model_and_a_keyboard_claimed_twice() {
        let (mut page, dir) = setup("refuse", vec![]);
        let mut mono = pad(250, "1-1.2");
        mono.models[0].model = "ch57x-3".into();
        page.devices = vec![mono, pad(251, "1-1.4")];
        // Player 3 claims Player 2's port too.
        let text = SYSTEM.replace("port: null", "port: \"1-1.4\"");
        std::fs::write(dir.join("system.yaml"), text).unwrap();
        page.reload();
        page.handle_key(key(KeyCode::Char('u')));
        let text = screen(&mut page);
        assert!(text.contains("the mapping is for ch57x-2, the keyboard is a ch57x-3"), "{text}");
        assert!(text.contains("also claimed by Player 3"), "{text}");
        assert!(text.contains("also claimed by Player 2"), "{text}");
        assert!(!text.contains("upload to"), "nothing was sent: {text}");
    }

    #[test]
    fn assign_gives_the_entry_the_port_of_a_plugged_keyboard_and_saves_the_file() {
        let (mut page, dir) = setup("assign", vec![pad(250, "1-1.2"), pad(252, "1-1.9")]);
        page.handle_key(key(KeyCode::Down));
        page.handle_key(key(KeyCode::Down));
        page.handle_key(key(KeyCode::Char('a')));
        assert!(screen(&mut page).contains("Pick a keyboard (1)"));
        page.handle_key(key(KeyCode::Enter));
        let text = screen(&mut page);
        assert!(text.contains("Player 3 is the keyboard at port 1-1.9"), "{text}");
        let saved = std::fs::read_to_string(dir.join("system.yaml")).unwrap();
        assert!(saved.starts_with("# Two players, one spare entry.\n# Second comment line.\n"), "{saved}");
        let (file, _) = SystemFile::load(&dir.join("system.yaml")).unwrap();
        assert_eq!(file.keyboards[2].port.as_deref(), Some("1-1.9"));
        assert_eq!(file.keyboards[0].port.as_deref(), Some("1-1.2"));
        assert!(text.contains("Not in this system (0)"), "{text}");
    }

    #[test]
    fn says_whether_each_keyboard_matches_what_was_last_uploaded_to_it() {
        // The record is the editor's: `.uploaded/<model>-port<port>.yaml`. Red if the
        // system page read a record of its own.
        let (mut page, dir) = setup("compare", vec![pad(250, "1-1.2"), pad(251, "1-1.4")]);
        let file = page.file.clone().unwrap();
        std::fs::create_dir_all(dir.join(".uploaded")).unwrap();
        file.keyboards[0].mapping.save(&dir.join(".uploaded/ch57x-2-port1-1.2.yaml")).unwrap();
        file.keyboards[2].mapping.save(&dir.join(".uploaded/ch57x-2-port1-1.4.yaml")).unwrap();
        let text = screen(&mut page);
        let lines: Vec<&str> = text.lines().collect();
        let p1 = lines.iter().position(|l| l.contains("Player 1")).unwrap();
        assert!(lines[p1 + 1].contains("matches last upload"), "{text}");
        let p2 = lines.iter().position(|l| l.contains("Player 2")).unwrap();
        assert!(lines[p2 + 1].contains("differs from last upload"), "{text}");
    }

    #[test]
    fn a_saved_file_reads_back_the_same() {
        let dir = std::env::temp_dir().join(format!("ch57x-system-roundtrip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("system.yaml");
        std::fs::write(&path, SYSTEM).unwrap();
        let (file, header) = SystemFile::load(&path).unwrap();
        file.save(&path, &header).unwrap();
        assert_eq!(SystemFile::load(&path).unwrap(), (file, header));
    }

    #[test]
    fn remembers_the_file_only_when_it_opens() {
        // Red if the page writes `.system` before checking that the file opened.
        let dir = std::env::temp_dir().join(format!("ch57x-system-last-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("system.yaml");
        std::fs::write(&good, SYSTEM).unwrap();
        SystemPage::with_devices(DevelOptions::default(), dir.clone(), good.clone(), vec![]);
        SystemPage::with_devices(DevelOptions::default(), dir.clone(), dir.join("typo.yaml"), vec![]);
        assert_eq!(std::fs::read_to_string(last_path_file(&dir)).unwrap(), good.display().to_string());
    }

    #[test]
    fn the_example_system_file_is_valid() {
        let file: SystemFile = serde_yaml::from_str(include_str!("../../example-system.yaml")).unwrap();
        assert_eq!(file.keyboards.len(), 2);
        for entry in &file.keyboards {
            entry.mapping.validate().unwrap_or_else(|e| panic!("{}: {e:#}", entry.name));
        }
    }

    #[test]
    fn the_mythic_keys_sample_is_valid() {
        let file: SystemFile = serde_yaml::from_str(include_str!("../../samples/mythic-keys.yaml")).unwrap();
        // 5 player pads and the next-turn button.
        assert_eq!(file.keyboards.len(), 6);
        for entry in &file.keyboards {
            entry.mapping.validate().unwrap_or_else(|e| panic!("{}: {e:#}", entry.name));
        }
    }

    #[test]
    fn one_by_one_uploads_only_a_keyboard_that_is_alone() {
        // Red if two plugged keyboards were enough to upload (either could be the one
        // asked for), or if the mode moved on while the uploaded keyboard is still plugged.
        assert_eq!(one_by_one_act(Step::Plug, 0), Act::Wait);
        assert_eq!(one_by_one_act(Step::Plug, 1), Act::Upload);
        assert_eq!(one_by_one_act(Step::Plug, 2), Act::TooMany);
        assert_eq!(one_by_one_act(Step::Clear, 1), Act::Wait);
        assert_eq!(one_by_one_act(Step::Clear, 0), Act::AskPlug);
        assert_eq!(one_by_one_act(Step::Uploaded, 1), Act::Wait);
        assert_eq!(one_by_one_act(Step::Uploaded, 0), Act::Next);
    }

    #[test]
    fn one_by_one_gives_the_asked_entry_to_the_keyboard_plugged_in_whatever_its_port() {
        // Red if the mode still matched entries by port: 1-9.9 is no entry's port, so
        // nothing would be tried. Red too if it uploaded at first sight (a pad that is
        // still enumerating), or wrote the port into the file.
        let (mut page, dir) = setup("one-any-port", vec![]);
        page.handle_key(key(KeyCode::Char('o')));
        assert!(page.wants_tick());
        let text = screen(&mut page);
        assert!(text.contains("One by one, 1/3: plug in Player 1's keyboard"), "{text}");
        assert!(text.contains("plug this keyboard in, alone"), "{text}");

        page.devices = vec![pad(250, "1-9.9")];
        page.tick();
        assert!(page.results[0].is_none(), "uploaded at first sight");
        assert!(screen(&mut page).contains("keyboard seen at 1:250"));
        page.tick();
        let text = screen(&mut page);
        assert!(text.contains("upload to 1:250 failed"), "{text}");
        assert!(text.contains("Player 1 was not uploaded"), "{text}");
        assert_eq!(std::fs::read_to_string(dir.join("system.yaml")).unwrap(), SYSTEM);

        // Still plugged in: not tried again until it is unplugged and plugged back.
        page.results[0] = None;
        page.tick();
        page.tick();
        assert!(page.results[0].is_none(), "tried again without a replug");
        page.devices = vec![];
        page.tick();
        page.devices = vec![pad(251, "1-9.9")];
        page.tick();
        page.tick();
        assert!(screen(&mut page).contains("upload to 1:251 failed"));
    }

    #[test]
    fn one_by_one_uploads_nothing_while_several_keyboards_are_plugged_in() {
        // Red if the first of several keyboards were taken for the asked one.
        let (mut page, _) = setup("one-many", vec![]);
        page.handle_key(key(KeyCode::Char('o')));
        page.devices = vec![pad(250, "1-1.2"), pad(251, "1-1.4")];
        page.tick();
        page.tick();
        let text = screen(&mut page);
        assert!(text.contains("2 keyboards plugged in. Leave only Player 1's."), "{text}");
        assert!(page.results.iter().all(Option::is_none), "{text}");
    }

    #[test]
    fn one_by_one_started_with_keyboards_plugged_in_waits_for_them_to_leave() {
        // Red if a keyboard that was already there were taken for the first entry's:
        // nobody plugged it in for that entry.
        let (mut page, _) = setup("one-clear", vec![pad(250, "1-1.2")]);
        page.handle_key(key(KeyCode::Char('o')));
        page.tick();
        page.tick();
        let text = screen(&mut page);
        assert!(text.contains("Unplug them all, then plug in Player 1's."), "{text}");
        assert!(page.results.iter().all(Option::is_none), "{text}");
        page.devices = vec![];
        page.tick();
        assert!(screen(&mut page).contains("plug in Player 1's keyboard"));
    }

    #[test]
    fn one_by_one_starts_at_the_selected_entry_skips_on_s_and_ends_after_the_last() {
        // Red if it always started at the first entry, if `s` did not move on, or if the
        // mode kept asking past the last entry.
        let (mut page, dir) = setup("one-skip", vec![]);
        page.handle_key(key(KeyCode::Down));
        page.handle_key(key(KeyCode::Char('o')));
        assert!(screen(&mut page).contains("One by one, 2/3: plug in Player 2's keyboard"));
        page.handle_key(key(KeyCode::Char('s')));
        assert!(screen(&mut page).contains("One by one, 3/3: plug in Player 3's keyboard"));
        page.handle_key(key(KeyCode::Char('s')));
        assert!(!page.wants_tick());
        let text = screen(&mut page);
        assert!(text.contains("One by one finished: 0 uploaded, 2 skipped."), "{text}");
        assert_eq!(std::fs::read_to_string(dir.join("system.yaml")).unwrap(), SYSTEM);
    }

    #[test]
    fn one_by_one_asks_for_the_next_entry_once_the_uploaded_keyboard_is_unplugged() {
        // Red if the next entry were asked for while the uploaded keyboard is still
        // plugged in: it would receive the next player's keys too.
        let (mut page, _) = setup("one-next", vec![pad(250, "1-9.9")]);
        page.one = Some(OneByOne { index: 0, step: Step::Uploaded, seen: None, uploaded: 1, skipped: 0, progress: vec![], led: None });
        page.tick();
        page.tick();
        let text = screen(&mut page);
        assert!(text.contains("Player 1 is uploaded. Unplug it; next is Player 2."), "{text}");
        assert!(page.results.iter().all(Option::is_none), "{text}");
        page.devices = vec![];
        page.tick();
        assert!(screen(&mut page).contains("One by one, 2/3: plug in Player 2's keyboard"));
    }

    #[test]
    fn one_by_one_refuses_a_keyboard_of_another_model_than_the_mapping_names() {
        // Red if the mode skipped the model check that "upload all" does.
        let mut mono = pad(250, "1-9.9");
        mono.models[0].model = "ch57x-3".into();
        let (mut page, _) = setup("one-model", vec![]);
        page.handle_key(key(KeyCode::Char('o')));
        page.devices = vec![mono];
        page.tick();
        page.tick();
        let text = screen(&mut page);
        assert!(text.contains("the mapping is for ch57x-2, the keyboard is a ch57x-3"), "{text}");
    }

    #[test]
    fn one_by_one_stops_on_esc_and_stays_on_the_page() {
        // Red if Esc left the System page while the mode runs.
        let (mut page, _) = setup("one-esc", vec![]);
        page.handle_key(key(KeyCode::Char('o')));
        assert!(matches!(page.handle_key(key(KeyCode::Esc)), Outcome::Stay));
        assert!(!page.wants_tick());
        assert!(screen(&mut page).contains("One by one stopped"));
    }

    #[test]
    fn each_entry_shows_what_its_mapping_sends() {
        // Red if the line showed another entry's mapping, or dropped the knob: the page
        // is where one checks which keys a player's keyboard gets before uploading.
        let (mut page, _) = setup("sends", vec![]);
        let text = screen(&mut page);
        let lines: Vec<&str> = text.lines().collect();
        let p2 = lines.iter().position(|l| l.contains("Player 2")).unwrap();
        assert!(lines[p2 + 2].contains("sends  keys h · i · f13   knob ↺ g · press f14 · ↻ f"), "{text}");
        page.handle_key(key(KeyCode::Char('o')));
        assert!(line_with(&screen(&mut page), "keys d · e · f13").contains("knob ↺ c"));
    }

    #[test]
    fn sends_numbers_the_layers_and_marks_unset_actions() {
        let mapping = EditableConfig::parse("rows: 1\ncolumns: 2\nknobs: 0\nlayers:\n  - buttons: [[\"a\", null]]\n  - buttons: [[\"b\", \"c\"]]\n").unwrap();
        assert_eq!(sends(&mapping), "layer 1: keys a · –  |  layer 2: keys b · c");
    }

    #[test]
    fn one_by_one_retries_a_permission_refusal_with_sudo_then_waits_for_the_unplug() {
        // Red if the mode had no sudo retry (a pad macOS keeps could never be programmed
        // one by one), or if a sudo upload that worked did not move the mode on.
        let (mut page, _) = setup("one-sudo", vec![]);
        page.handle_key(key(KeyCode::Down));
        page.handle_key(key(KeyCode::Char('o')));
        page.devices = vec![pad(250, "1-9.9")];
        page.one.as_mut().unwrap().step = Step::Clear;
        page.results[1] = Some(Err("upload to 1:250 failed: claim interface: Access denied (insufficient permissions)".into()));
        page.one_by_one_status(None);
        assert!(screen(&mut page).contains("S retries with sudo"));
        page.handle_key(key(KeyCode::Char('S')));
        let jobs = page.take_sudo_request().expect("S asks the app for sudo");
        assert_eq!(jobs.len(), 1);
        assert_eq!((jobs[0].index, jobs[0].name.as_str(), jobs[0].address), (1, "Player 2", (1, 250)));
        assert!(std::fs::read_to_string(&jobs[0].mapping_path).unwrap().contains("\"h\""));
        let outcomes = jobs.into_iter().map(|job| (job, Ok(()))).collect();
        page.sudo_finished(outcomes);
        let text = screen(&mut page);
        assert!(text.contains("Player 2 is uploaded. Unplug it; next is Player 3."), "{text}");
        page.devices = vec![];
        page.tick();
        assert!(screen(&mut page).contains("One by one, 3/3: plug in Player 3's keyboard"));
    }

    #[test]
    fn one_led_setting_becomes_the_commands_of_each_model() {
        // Red if a ch57x-2 got the ch57x-1 words (its firmware only takes a mode number),
        // if "off" used the unchecked mode 0 instead of 3, or if a ch57x-1 kept the LEDs of
        // its other two layers.
        let words = |commands: Vec<Vec<String>>| commands.iter().map(|c| c.join(" ")).collect::<Vec<_>>();
        assert_eq!(words(led_commands("off", "ch57x-1").unwrap()), ["0 off", "1 off", "2 off"]);
        assert_eq!(words(led_commands("press blue", "ch57x-1").unwrap()), ["0 press blue", "1 press blue", "2 press blue"]);
        assert_eq!(words(led_commands("press", "ch57x-1").unwrap()), ["0 press green", "1 press green", "2 press green"]);
        assert_eq!(words(led_commands("off", "ch57x-2").unwrap()), ["3"]);
        assert_eq!(words(led_commands("press blue", "ch57x-2").unwrap()), ["1"]);
        assert!(led_commands("off", "ch57x-3").unwrap().is_empty());
        assert!(led_commands("off", "tezuo").unwrap().is_empty());
        assert!(led_commands("press white", "ch57x-1").unwrap_err().contains("unknown colour"));
        assert!(led_commands("blink", "ch57x-1").unwrap_err().contains("not off, press"));
    }

    const LED_SYSTEM: &str = r#"name: Leds
led: off
keyboards:
  - name: Player 1
    port: "1-1.2"
    mapping:
      rows: 1
      columns: 1
      knobs: 0
      layers:
        - buttons: [["d"]]
  - name: Player 2
    port: "1-1.4"
    led: "press red"
    mapping:
      rows: 1
      columns: 1
      knobs: 0
      layers:
        - buttons: [["h"]]
  - name: Player 3
    port: "1-1.5"
    led: sparkle
    mapping:
      rows: 1
      columns: 1
      knobs: 0
      layers:
        - buttons: [["l"]]
"#;

    fn led_setup(name: &str, devices: Vec<ListedDevice>) -> (SystemPage, PathBuf) {
        let (_, dir) = setup(name, vec![]);
        let path = dir.join("leds.yaml");
        std::fs::write(&path, LED_SYSTEM).unwrap();
        (SystemPage::with_devices(DevelOptions::default(), dir, path.clone(), devices), path)
    }

    #[test]
    fn a_keyboard_takes_the_led_setting_of_the_file_unless_it_has_its_own() {
        // Red if a keyboard's own `led` did not replace the file's, or if the page did
        // not show which LED setting an upload will send.
        let (mut page, _) = led_setup("led-show", vec![]);
        let text = screen(&mut page);
        assert!(line_with(&text, "keys d").contains("led off"), "{text}");
        assert!(line_with(&text, "keys h").contains("led press red"), "{text}");
    }

    #[test]
    fn an_unknown_led_setting_is_refused_before_anything_is_uploaded() {
        // Red if the mapping were uploaded first: the keyboard would be half configured.
        let (mut page, _) = led_setup("led-refuse", vec![pad(250, "1-1.5")]);
        page.handle_key(key(KeyCode::Char('u')));
        let text = screen(&mut page);
        assert!(text.contains("not uploaded: led: \"sparkle\" is not off, press or press <colour>"), "{text}");
        assert!(!text.contains("1:250 failed"), "{text}");
    }

    #[test]
    fn assigning_a_keyboard_keeps_the_led_settings_in_the_file() {
        // Red if `save` dropped `led`: assigning a port would silently turn the setting off.
        let (mut page, path) = led_setup("led-save", vec![pad(250, "1-9.9")]);
        page.handle_key(key(KeyCode::Char('a')));
        page.handle_key(key(KeyCode::Enter));
        let (file, _) = SystemFile::load(&path).unwrap();
        assert_eq!(file.led.as_deref(), Some("off"));
        assert_eq!(file.keyboards[0].port.as_deref(), Some("1-9.9"));
        assert_eq!(file.keyboards[1].led.as_deref(), Some("press red"));
    }

    #[test]
    fn the_two_mythic_keys_samples_differ_only_by_their_leds() {
        // Red if one sample's keys were changed and not the other's.
        let off: SystemFile = serde_yaml::from_str(include_str!("../../samples/mythic-keys.yaml")).unwrap();
        let press: SystemFile = serde_yaml::from_str(include_str!("../../samples/mythic-keys-led-press.yaml")).unwrap();
        assert_eq!(off.led.as_deref(), Some("off"));
        assert_eq!(off.keyboards.len(), press.keyboards.len());
        for (a, b) in off.keyboards.iter().zip(&press.keyboards) {
            assert_eq!((&a.name, &a.mapping), (&b.name, &b.mapping));
            assert!(a.led.is_none(), "{}", a.name);
            let led = b.led.as_deref().or(press.led.as_deref()).unwrap_or_else(|| panic!("{} has no led", b.name));
            assert!(led.starts_with("press"), "{}: {led}", b.name);
            b.mapping.validate().unwrap_or_else(|e| panic!("{}: {e:#}", b.name));
        }
    }

    #[test]
    fn a_sudo_retry_sends_the_leds_too_after_the_mapping() {
        // Red if the sudo job only uploaded the keys: a pad macOS keeps (the ch57x-1)
        // would never get the LED setting of the file. Red too if the LED went first.
        let mut pad1 = pad(250, "1-9.9");
        pad1.models[0].model = "ch57x-1".into();
        let (mut page, _) = led_setup("led-sudo", vec![]);
        page.handle_key(key(KeyCode::Char('o')));
        page.devices = vec![pad1];
        page.one.as_mut().unwrap().step = Step::Clear;
        page.results[0] = Some(Err("upload to 1:250 failed: claim interface: Access denied (insufficient permissions)".into()));
        page.handle_key(key(KeyCode::Char('S')));
        let jobs = page.take_sudo_request().expect("S asks the app for sudo");
        assert!(jobs[0].upload_command().join(" ").starts_with("--address 1:250 upload "));
        assert_eq!(jobs[0].port.as_deref(), Some("1-9.9"));
        // The LED commands go to the address the pad has after the upload, not before.
        let commands: Vec<String> = jobs[0].led_commands((1, 7)).into_iter().map(|(args, _)| args.join(" ")).collect();
        assert_eq!(commands, ["--address 1:7 led --model ch57x-1 0 off", "--address 1:7 led --model ch57x-1 1 off", "--address 1:7 led --model ch57x-1 2 off"]);
        let outcomes = jobs.into_iter().map(|job| (job, Ok(()))).collect();
        page.sudo_finished(outcomes);
        assert!(screen(&mut page).contains("uploaded with sudo to 1:250, LED off"));
    }

    #[test]
    fn a_sudo_retry_of_a_file_without_led_only_uploads() {
        // Red if a file that says nothing about LEDs changed them.
        let (mut page, _) = setup("sudo-no-led", vec![pad(250, "1-1.2")]);
        page.results[0] = Some(Err("upload to 1:250 failed: claim interface: Access denied (insufficient permissions)".into()));
        page.note_denied();
        page.handle_key(key(KeyCode::Char('S')));
        let jobs = page.take_sudo_request().unwrap();
        assert!(jobs[0].led_commands((1, 250)).is_empty());
    }

    #[test]
    fn a_keyboard_is_found_again_by_its_port_after_its_address_changed() {
        // Red if the LED commands kept the address from before the upload: a ch57x-1
        // restarts after an upload and comes back at another address (1:5 then 1:6, seen
        // 2026-12-27), so "led" answered "device not found".
        let devices = vec![pad(6, "1-1.1.3"), pad(9, "1-1.1.4")];
        assert_eq!(address_on_port(&devices, "1-1.1.3"), Some((1, 6)));
        assert_eq!(address_on_port(&devices, "1-1.1.4"), Some((1, 9)));
        assert_eq!(address_on_port(&devices, "1-1.1.1"), None);
    }

    fn pending_led(port: &str) -> PendingLed {
        PendingLed {
            text: "uploaded to the ch57x-2 at 1:249".into(),
            model: "ch57x-2".into(),
            setting: "off".into(),
            commands: led_commands("off", "ch57x-2").unwrap(),
            port: Some(port.into()),
            before: (1, 249),
            looks: 0,
        }
    }

    #[test]
    fn one_by_one_shows_each_step_of_the_keyboard_being_programmed() {
        // Red if the page said nothing between "plug it in" and the final result.
        let (mut page, _) = setup("one-steps", vec![]);
        page.handle_key(key(KeyCode::Char('o')));
        page.devices = vec![pad(250, "1-9.9")];
        page.tick();
        let text = screen(&mut page);
        assert!(text.contains("✓ keyboard seen at 1:250 (ch57x-2)"), "{text}");
        assert!(text.contains("… sending the keys"), "{text}");
        page.tick();
        let text = screen(&mut page);
        assert!(text.contains("✗ keys not sent to 1:250"), "{text}");
        assert!(!text.contains("… sending the keys"), "{text}");
    }

    #[test]
    fn one_by_one_sends_the_leds_to_the_address_the_keyboard_came_back_at() {
        // Red if the LEDs went at once (a pad that restarts is still listed at the address
        // it is about to lose), or to the address from before the upload (1:249).
        let (mut page, _) = setup("one-led-back", vec![pad(250, "1-9.9")]);
        page.handle_key(key(KeyCode::Char('o')));
        page.one.as_mut().unwrap().led = Some(pending_led("1-9.9"));
        for _ in 1..LED_SETTLE_LOOKS {
            page.tick();
            assert!(page.results[0].is_none(), "LEDs sent before the keyboard settled");
        }
        page.tick();
        let text = screen(&mut page);
        assert!(text.contains("keyboard list refreshed: back at 1:250 (was 1:249)"), "{text}");
        assert!(text.contains("but its LED is not set (led 3 at 1:250"), "{text}");
        assert!(text.contains("✗ led 3 not sent"), "{text}");
    }

    #[test]
    fn one_by_one_gives_up_the_leds_of_a_keyboard_that_does_not_come_back() {
        // Red if the mode waited for ever: the page would be stuck on a pad that was
        // unplugged before its LEDs were sent.
        let (mut page, _) = setup("one-led-gone", vec![]);
        page.handle_key(key(KeyCode::Char('o')));
        page.one.as_mut().unwrap().led = Some(pending_led("1-9.9"));
        for _ in 1..LED_GIVE_UP_LOOKS {
            page.tick();
        }
        assert!(page.results[0].is_none());
        assert!(screen(&mut page).contains("looking at the USB ports until the keyboard is back (look"));
        page.tick();
        let text = screen(&mut page);
        assert!(text.contains("the keyboard did not come back on its port"), "{text}");
        assert!(page.one.as_ref().unwrap().led.is_none());
    }
}
