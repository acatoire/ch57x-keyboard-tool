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
    pub keyboards: Vec<SystemEntry>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct SystemEntry {
    pub name: String,
    #[serde(default)]
    pub port: Option<String>,
    #[serde(default)]
    pub serial: Option<String>,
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
        out += "keyboards:\n";
        for entry in &self.keyboards {
            out += &format!("  - name: {}\n", quote(&entry.name));
            match &entry.serial {
                Some(serial) => out += &format!("    serial: {}\n", quote(serial)),
                None => out += &format!("    port: {}\n", entry.port.as_deref().map_or("null".to_string(), quote)),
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
}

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
            let at = format!("{}:{}", device.bus, device.address);
            let result = match self.refusal(index, &device) {
                Some(reason) => Err(format!("not uploaded: {reason}")),
                None => match upload_mapping(&self.devel, &self.dir, &device, &file.keyboards[index].mapping) {
                    Ok(Uploaded { model, recorded: Ok(()) }) => Ok(format!("uploaded to the {model} at {at}")),
                    Ok(Uploaded { model, recorded: Err(err) }) => Ok(format!("uploaded to the {model} at {at}, not recorded: {err:#}")),
                    Err(err) => Err(format!("upload to {at} failed: {err:#}")),
                },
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
            jobs.push(SudoJob { index, name: entry.name.clone(), address: (device.bus, device.address), mapping_path });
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
                    match recorded {
                        Ok(()) => Ok(format!("uploaded with sudo to {at}")),
                        Err(err) => Ok(format!("uploaded with sudo to {at}, not recorded: {err:#}")),
                    }
                }
                Err(err) => {
                    failed += 1;
                    Err(format!("sudo upload to {at} failed: {err}"))
                }
            });
        }
        self.denied.clear();
        let text = format!("With sudo: {uploaded} uploaded, {failed} failed.");
        self.status = if failed == 0 { Line::from(format!("✓ {text}")).green() } else { Line::from(format!("✗ {text}")).red() };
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
        match key.code {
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
                    let mut second = match self.device_for(file, i) {
                        Some(device) => vec![
                            Span::raw(format!("  ● plugged at {}:{} · ", device.bus, device.address)).green(),
                            self.on_pad(entry, device),
                        ],
                        None if entry.port.is_none() && entry.serial.is_none() => vec![Span::raw("  ○ no keyboard assigned: a to pick one").dark_gray()],
                        None => vec![Span::raw("  ○ not plugged in").dark_gray()],
                    };
                    let mut lines = vec![first];
                    if let Some(result) = &self.results[i] {
                        let line = match result {
                            Ok(text) => Span::raw(format!("  ✓ {text}")).green(),
                            Err(text) => Span::raw(format!("  ✗ {text}")).red(),
                        };
                        lines.push(Line::from(std::mem::take(&mut second)));
                        lines.push(Line::from(line));
                    } else {
                        lines.push(Line::from(second));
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
        } else {
            vec![("↑↓", "select"), ("u", "upload all"), ("a", "assign a keyboard"), ("l", "rescan + reload"), ("Esc", "back")]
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
}
