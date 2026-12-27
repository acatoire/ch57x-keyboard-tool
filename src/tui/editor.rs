//! Editor page: pick a detected keyboard, edit its mapping, save and upload it.

use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, MouseEvent};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, List, ListItem, ListState, Paragraph, Wrap};

use super::keytest;
use super::layout::KeyLayout;
use super::mapping::{EditableConfig, KNOB_PARTS, check_action, key_name_typed};
use super::{ACCENT, Feedback, draw_prompt, help_line, title_line};
use crate::list::ListedDevice;
use crate::options::DevelOptions;

const CELL_WIDTH: usize = 18;

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Stay,
    Back,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Devices,
    Grid,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InputKind {
    Cell,
    OpenPath,
    NewLayout,
}

struct Input {
    kind: InputKind,
    text: String,
}

/// The mapping file attached to the selected keyboard.
struct Doc {
    path: PathBuf,
    config: Option<EditableConfig>,
    layer: usize,
    row: usize,
    col: usize,
    dirty: bool,
    /// What this tool last uploaded to the selected keyboard, and how long ago. The pad
    /// cannot be read back (its protocol only writes), so this record is the only way to
    /// know what it holds.
    on_pad: Option<OnPad>,
}

struct OnPad {
    config: EditableConfig,
    age: String,
}

pub struct Editor {
    devel: DevelOptions,
    dir: PathBuf,
    devices: Vec<ListedDevice>,
    device_list: ListState,
    focus: Focus,
    doc: Option<Doc>,
    input: Option<Input>,
    status: Line<'static>,
    /// Test area: what the terminal received while testing, newest first.
    test: Option<Vec<TestEvent>>,
    /// Turn mouse capture on in test mode (off in unit tests: no real terminal).
    capture_mouse: bool,
    /// The last key was refused because of unsaved changes: pressing it again discards them.
    discard_armed: bool,
    /// The computer's layout: how typed characters become keys, and how cells are shown.
    layout: KeyLayout,
}

struct TestEvent {
    action: String,
    /// Cells of the current layer that send this action, as (row, col).
    cells: Vec<(usize, usize)>,
}

const TEST_LOG_LEN: usize = 8;

impl Editor {
    pub fn new(devel: DevelOptions, dir: PathBuf) -> Self {
        let mut editor = Self::with_devices(devel, dir, vec![]);
        editor.capture_mouse = true;
        editor.rescan();
        editor
    }

    pub fn with_devices(devel: DevelOptions, dir: PathBuf, devices: Vec<ListedDevice>) -> Self {
        let mut editor = Self {
            devel,
            dir: dir.clone(),
            devices: vec![],
            device_list: ListState::default(),
            focus: Focus::Devices,
            doc: None,
            input: None,
            status: Line::default(),
            test: None,
            capture_mouse: false,
            discard_armed: false,
            layout: KeyLayout::load(&dir),
        };
        editor.set_devices(devices);
        editor
    }

    fn rescan(&mut self) {
        match crate::list::list_devices(false) {
            Ok(devices) => self.set_devices(devices.into_iter().filter(|d| !d.models.is_empty()).collect()),
            Err(err) => self.error(format!("USB scan failed: {err:#}")),
        }
    }

    fn set_devices(&mut self, devices: Vec<ListedDevice>) {
        self.devices = devices;
        if self.devices.is_empty() {
            self.device_list.select(None);
            self.doc = None;
            self.info("No keyboard found. Plug one in (USB data cable), then press l to rescan.".to_string());
        } else {
            self.device_list.select(Some(0));
            self.info(format!("{} keyboard(s) found.", self.devices.len()));
            self.open_default();
        }
    }

    fn selected_device(&self) -> Option<&ListedDevice> {
        self.device_list.selected().and_then(|i| self.devices.get(i))
    }

    /// `<model>-<port path>.yaml` in `--dir`: the port path is the only stable id of
    /// keyboards without a serial number.
    fn default_path(&self, device: &ListedDevice) -> PathBuf {
        self.dir.join(device_file_name(device))
    }

    fn uploaded_path(&self, device: &ListedDevice) -> PathBuf {
        uploaded_record(&self.dir, device)
    }

    fn read_on_pad(&self) -> Option<OnPad> {
        let path = self.uploaded_path(self.selected_device()?);
        let config = EditableConfig::load(&path).ok()?;
        let age = std::fs::metadata(&path).and_then(|m| m.modified()).ok().map_or_else(String::new, ago);
        Some(OnPad { config, age })
    }

    fn open_default(&mut self) {
        if let Some(device) = self.selected_device() {
            let path = self.default_path(device);
            self.open(path);
        }
    }

    fn open(&mut self, path: PathBuf) {
        let mut converted = false;
        let config = if path.exists() {
            match EditableConfig::load(&path) {
                Ok(mut config) => {
                    let changed = config.convert_symbols();
                    if changed.is_empty() {
                        self.info(format!("Loaded {}.", path.display()));
                    } else {
                        let list = changed.iter().map(|(from, to)| format!("`{from}` → `{to}`")).collect::<Vec<_>>().join(", ");
                        self.info(format!("Loaded, and changed {list} (key names). s to save."));
                    }
                    converted = !changed.is_empty();
                    Some(config)
                }
                Err(err) => {
                    self.error(format!("Cannot read {}: {err:#}", path.display()));
                    None
                }
            }
        } else {
            self.info(format!("No mapping yet at {}: press n to create one, o to open another file.", path.display()));
            None
        };
        let on_pad = self.read_on_pad();
        self.doc = Some(Doc { path, config, layer: 0, row: 0, col: 0, dirty: converted, on_pad });
    }

    fn info(&mut self, text: String) {
        self.status = Line::from(text);
    }

    fn ok(&mut self, text: String) {
        self.status = Line::from(format!("✓ {text}")).green();
    }

    fn error(&mut self, text: String) {
        self.status = Line::from(format!("✗ {text}")).red();
    }

    fn is_dirty(&self) -> bool {
        self.doc.as_ref().is_some_and(|d| d.dirty)
    }

    pub fn is_testing(&self) -> bool {
        self.test.is_some()
    }

    fn start_test(&mut self) {
        if self.doc.as_ref().is_none_or(|d| d.config.is_none()) {
            self.error("Nothing to test: load or create a mapping first.".to_string());
            return;
        }
        self.test = Some(vec![]);
        self.set_mouse_capture(true);
        self.info("Test mode: press the pad's keys and turn its knob. Esc stops.".to_string());
    }

    fn stop_test(&mut self) {
        self.test = None;
        self.set_mouse_capture(false);
        self.info("Test mode stopped.".to_string());
    }

    fn set_mouse_capture(&self, on: bool) {
        use ratatui::crossterm::event::{DisableMouseCapture, EnableMouseCapture};
        if !self.capture_mouse {
            return;
        }
        let _ = if on {
            ratatui::crossterm::execute!(std::io::stdout(), EnableMouseCapture)
        } else {
            ratatui::crossterm::execute!(std::io::stdout(), DisableMouseCapture)
        };
    }

    /// Records what arrived and finds the cells of the current layer that send it.
    fn record(&mut self, action: String) {
        let wanted = keytest::normalize(&action, &self.layout);
        let cells = self
            .doc
            .as_ref()
            .and_then(|d| d.config.as_ref().map(|c| &c.layers[d.layer]))
            .map(|layer| {
                (0..layer.grid_rows())
                    .flat_map(|row| (0..layer.grid_row_len(row)).map(move |col| (row, col)))
                    .filter(|&(row, col)| layer.cell(row, col).is_some_and(|v| keytest::normalize(v, &self.layout) == wanted))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(log) = &mut self.test {
            log.insert(0, TestEvent { action, cells });
            log.truncate(TEST_LOG_LEN);
        }
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent) {
        if self.test.is_some()
            && let Some(action) = keytest::mouse_action(mouse)
        {
            self.record(action);
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Outcome {
        if self.test.is_some() {
            if key.code == KeyCode::Esc {
                self.stop_test();
            } else if let Some(action) = keytest::key_action(key, &self.layout) {
                self.record(action);
            }
            return Outcome::Stay;
        }
        if self.input.is_some() {
            self.handle_input_key(key);
            return Outcome::Stay;
        }
        // A refused key only counts as "discard" when pressed again right away.
        let armed = std::mem::take(&mut self.discard_armed);

        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                if self.is_dirty() && !armed {
                    self.discard_armed = true;
                    self.error("Unsaved changes: s to save, or Esc again to leave without saving.".to_string());
                    return Outcome::Stay;
                }
                return Outcome::Back;
            }
            KeyCode::Tab | KeyCode::BackTab => {
                self.focus = match self.focus {
                    Focus::Devices if self.doc.as_ref().is_some_and(|d| d.config.is_some()) => Focus::Grid,
                    _ => Focus::Devices,
                };
                return Outcome::Stay;
            }
            KeyCode::Char('s') => self.save(),
            KeyCode::Char('u') => self.upload(),
            KeyCode::Char('r') => self.reload(),
            KeyCode::Char('o') => self.start_input(InputKind::OpenPath),
            KeyCode::Char('n') => self.start_input(InputKind::NewLayout),
            KeyCode::Char('t') => self.start_test(),
            KeyCode::Char('L') => {
                self.layout = self.layout.next();
                match self.layout.save(&self.dir) {
                    Ok(()) => self.info(format!("Your keyboard: {}. Cells show what they type with it; L again to change.", self.layout.label())),
                    Err(err) => self.error(format!("Layout {} not saved: {err}", self.layout.label())),
                }
            }
            _ => match self.focus {
                Focus::Devices => self.handle_devices_key(key, armed),
                Focus::Grid => self.handle_grid_key(key),
            },
        }
        Outcome::Stay
    }

    fn handle_devices_key(&mut self, key: KeyEvent, armed: bool) {
        let moved = match key.code {
            KeyCode::Up | KeyCode::Char('k') => Some(-1),
            KeyCode::Down | KeyCode::Char('j') => Some(1),
            _ => None,
        };
        if let Some(delta) = moved {
            if self.devices.is_empty() {
                return;
            }
            if self.is_dirty() && !armed {
                self.discard_armed = true;
                self.error("Unsaved changes: s to save, or an arrow again to switch without saving.".to_string());
                return;
            }
            let current = self.device_list.selected().unwrap_or(0) as isize;
            let next = (current + delta).clamp(0, self.devices.len() as isize - 1) as usize;
            if next != current as usize {
                self.device_list.select(Some(next));
                self.open_default();
            }
            return;
        }
        match key.code {
            KeyCode::Char('l') => {
                if self.is_dirty() {
                    self.error("Unsaved changes: s to save or r to reload before rescanning.".to_string());
                } else {
                    self.rescan();
                }
            }
            KeyCode::Enter | KeyCode::Right if self.doc.as_ref().is_some_and(|d| d.config.is_some()) => {
                self.focus = Focus::Grid;
            }
            _ => {}
        }
    }

    fn handle_grid_key(&mut self, key: KeyEvent) {
        let Some(doc) = &mut self.doc else { return };
        let Some(config) = &mut doc.config else { return };
        let layer_count = config.layers.len();
        let layer = &mut config.layers[doc.layer];
        let rows = layer.grid_rows();
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => doc.row = doc.row.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => doc.row = (doc.row + 1).min(rows.saturating_sub(1)),
            KeyCode::Left | KeyCode::Char('h') => {
                if doc.col == 0 {
                    self.focus = Focus::Devices;
                } else {
                    doc.col -= 1;
                }
            }
            KeyCode::Right | KeyCode::Char('l') => doc.col += 1,
            KeyCode::Char(']') | KeyCode::PageDown => doc.layer = (doc.layer + 1) % layer_count,
            KeyCode::Char('[') | KeyCode::PageUp => doc.layer = (doc.layer + layer_count - 1) % layer_count,
            KeyCode::Delete | KeyCode::Backspace => {
                layer.set_cell(doc.row, doc.col, None);
                doc.dirty = true;
            }
            KeyCode::Char('+') => {
                // Same grid shape as the current layer, every action unset.
                let mut new_layer = config.layers[doc.layer].clone();
                new_layer.buttons.iter_mut().flatten().for_each(|c| *c = None);
                new_layer.knobs.iter_mut().for_each(|k| *k = Default::default());
                config.layers.push(new_layer);
                doc.layer = config.layers.len() - 1;
                doc.dirty = true;
            }
            KeyCode::Char('-') => {
                if layer_count > 1 {
                    config.layers.remove(doc.layer);
                    doc.layer = doc.layer.min(config.layers.len() - 1);
                    doc.dirty = true;
                }
            }
            KeyCode::Enter | KeyCode::Char('e') => {
                self.start_input(InputKind::Cell);
                return;
            }
            _ => {}
        }
        self.clamp_cursor();
    }

    fn clamp_cursor(&mut self) {
        let Some(doc) = &mut self.doc else { return };
        let Some(config) = &doc.config else { return };
        doc.layer = doc.layer.min(config.layers.len().saturating_sub(1));
        let layer = &config.layers[doc.layer];
        doc.row = doc.row.min(layer.grid_rows().saturating_sub(1));
        doc.col = doc.col.min(layer.grid_row_len(doc.row).saturating_sub(1));
    }

    fn start_input(&mut self, kind: InputKind) {
        let text = match kind {
            InputKind::Cell => {
                let Some(doc) = &self.doc else { return };
                let Some(config) = &doc.config else { return };
                config.layers[doc.layer].cell(doc.row, doc.col).map(|v| self.layout.display(v)).unwrap_or_default()
            }
            InputKind::OpenPath => match &self.doc {
                Some(doc) => doc.path.display().to_string(),
                None => return,
            },
            InputKind::NewLayout => {
                if self.doc.is_none() {
                    return;
                }
                match self.doc.as_ref().and_then(|d| d.config.as_ref()) {
                    Some(c) => format!("{} {} {} {}", c.rows, c.columns, c.knobs, c.layers.len()),
                    None => "1 3 1 1".to_string(),
                }
            }
        };
        self.input = Some(Input { kind, text });
    }

    fn handle_input_key(&mut self, key: KeyEvent) {
        let Some(input) = &mut self.input else { return };
        match key.code {
            KeyCode::Esc => self.input = None,
            KeyCode::Backspace => {
                input.text.pop();
            }
            KeyCode::Char(c) => input.text.push(c),
            KeyCode::Enter => {
                let input = self.input.take().unwrap();
                self.commit_input(input);
            }
            _ => {}
        }
    }

    fn commit_input(&mut self, input: Input) {
        match input.kind {
            InputKind::Cell => {
                let Some(doc) = &mut self.doc else { return };
                let Some(config) = &mut doc.config else { return };
                // A character is stored as the key that types it with the chosen layout.
                let typed = input.text.trim().to_string();
                let converted = key_name_typed(&typed, &self.layout);
                let value = converted.clone().unwrap_or(typed.clone());
                config.layers[doc.layer].set_cell(doc.row, doc.col, Some(value.clone()));
                doc.dirty = true;
                match (converted, check_action(&value)) {
                    (Some(name), _) => self.info(format!("`{typed}` stored as key `{name}` (types `{typed}` in {}). s to save.", self.layout.label())),
                    (None, Ok(())) => self.info("Changed. s to save, u to save and upload.".to_string()),
                    (None, Err(err)) => self.error(format!("Kept, but {err}")),
                }
            }
            InputKind::OpenPath => {
                let path = PathBuf::from(input.text.trim());
                let path = if path.is_absolute() { path } else { self.dir.join(path) };
                self.open(path);
            }
            InputKind::NewLayout => match parse_layout(&input.text) {
                Ok((rows, columns, knobs, layers)) => {
                    let model = self.selected_device().and_then(|d| d.models.first()).map(|m| m.model.clone());
                    if let Some(doc) = &mut self.doc {
                        doc.config = Some(EditableConfig::new(model, rows, columns, knobs, layers));
                        doc.layer = 0;
                        doc.row = 0;
                        doc.col = 0;
                        doc.dirty = true;
                        self.focus = Focus::Grid;
                        self.info(format!("New empty mapping, {rows}×{columns} buttons, {knobs} knob(s), {layers} layer(s). s to save."));
                    }
                }
                Err(err) => self.error(format!("{err:#}")),
            },
        }
    }

    fn save(&mut self) {
        let Some(doc) = &mut self.doc else { return };
        let Some(config) = &doc.config else {
            self.error("Nothing to save: press n to create a mapping.".to_string());
            return;
        };
        if let Err(err) = config.save(&doc.path) {
            self.error(format!("{err:#}"));
            return;
        }
        doc.dirty = false;
        let path = doc.path.display().to_string();
        if let Some(problem) = config.first_invalid() {
            self.error(format!("Saved {path}, but {problem}"));
            return;
        }
        match config.validate() {
            Ok(()) => self.ok(format!("Saved {path}. Config is valid.")),
            Err(err) => self.error(format!("Saved {path}, but it is not valid: {err:#}")),
        }
    }

    fn upload(&mut self) {
        let Some(device) = self.selected_device() else {
            self.error("No keyboard selected.".to_string());
            return;
        };
        let address = (device.bus, device.address);
        if self.doc.as_ref().is_none_or(|d| d.config.is_none()) {
            self.error("Nothing to upload: press n to create a mapping.".to_string());
            return;
        }
        // u always saves first: the file on disk is what the pad gets.
        self.save();
        if self.is_dirty() {
            return; // save failed and said why
        }
        let path = self.doc.as_ref().map(|d| short_path(&d.path, &self.dir)).unwrap_or_default();
        let config = self.doc.as_ref().and_then(|d| d.config.as_ref()).unwrap();
        if let Some(problem) = config.first_invalid() {
            self.error(format!("Saved {path}, not uploaded: {problem}"));
            return;
        }
        let sent = config.clone();
        let device = device_of(&self.devices, address);
        match upload_mapping(&self.devel, &self.dir, device, &sent) {
            Ok(Uploaded { model, recorded }) => {
                if let Some(doc) = &mut self.doc {
                    doc.on_pad = Some(OnPad { config: sent, age: "just now".to_string() });
                }
                match recorded {
                    Ok(()) => self.ok(format!("Saved {path} and uploaded it to the {model} keyboard at {}:{} 🎉 Try its keys (t).", address.0, address.1)),
                    Err(err) => self.error(format!("Uploaded, but could not record it for later comparison: {err:#}")),
                }
            }
            Err(err) => self.error(format!("Saved {path}, but the upload failed: {err:#}")),
        }
    }

    fn reload(&mut self) {
        let Some(doc) = &self.doc else { return };
        let path = doc.path.clone();
        self.open(path);
        self.clamp_cursor();
    }

    pub fn draw(&mut self, frame: &mut Frame) {
        let [header, body, status, footer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(frame.area());
        frame.render_widget(title_line("Edit keyboard configs", "mapping of each detected keyboard"), header);

        let [left, right] = Layout::horizontal([Constraint::Length(34), Constraint::Min(0)]).areas(body);
        self.draw_devices(frame, left);
        self.draw_doc(frame, right);

        frame.render_widget(Paragraph::new(self.status.clone()), status);
        let keys: &[(&str, &str)] = match (self.test.is_some(), self.focus) {
            (true, _) => &[("pad keys / knob", "show what arrives"), ("Esc", "stop testing")],
            (false, Focus::Devices) => &[("↑↓", "keyboard"), ("Tab/Enter", "edit"), ("l", "rescan"), ("n", "new"), ("o", "open file"), ("u", "save + upload"), ("t", "test"), ("L", "layout"), ("Esc", "home")],
            (false, Focus::Grid) => &[("arrows", "move"), ("Enter", "edit"), ("Del", "clear"), ("[ ]", "layer"), ("+ -", "layers"), ("s", "save"), ("u", "save + upload"), ("t", "test"), ("L", "layout"), ("Tab", "keyboards"), ("Esc", "home")],
        };
        frame.render_widget(help_line(keys), footer);

        if let Some(input) = &self.input {
            let (title, hint, feedback) = match input.kind {
                InputKind::Cell => (
                    "Action",
                    format!(
                        "{}\nType the character you want, read with your {} keyboard (L changes it), or a key name.\nExamples: b, ctrl-c, alt-tab,f4 (sequence), volumeup, click, wheel(-1). Every name: Home › 3 Show keys.",
                        self.cell_name(),
                        self.layout.label()
                    ),
                    match (check_action(&input.text), key_name_typed(&input.text, &self.layout)) {
                        (_, _) if input.text.trim().is_empty() => Feedback::Ok("no action".to_string()),
                        (_, Some(name)) => Feedback::Ok(format!("Enter stores it as key `{name}`")),
                        (Ok(()), None) => Feedback::Ok("valid action".to_string()),
                        (Err(err), None) => Feedback::Error(err),
                    },
                ),
                InputKind::OpenPath => ("Open mapping file", format!("Path of a mapping file, relative to {}.", self.dir.display()), Feedback::None),
                InputKind::NewLayout => (
                    "New mapping: describe the pad",
                    NEW_LAYOUT_HINT.to_string(),
                    match parse_layout(&input.text) {
                        Ok(layout) => Feedback::Ok(describe_layout(layout)),
                        Err(err) => Feedback::Error(err.to_string()),
                    },
                ),
            };
            draw_prompt(frame, title, &hint, &input.text, feedback);
        }
    }

    fn draw_devices(&mut self, frame: &mut Frame, area: Rect) {
        let items: Vec<ListItem> = self
            .devices
            .iter()
            .map(|d| {
                let models = d.models.iter().map(|m| m.model.as_str()).collect::<Vec<_>>().join("/");
                ListItem::new(Text::from(vec![
                    Line::from(vec![
                        Span::raw(format!("{}:{} ", d.vendor_id.trim_start_matches("0x"), d.product_id.trim_start_matches("0x"))).bold(),
                        Span::raw(models).fg(ACCENT),
                    ]),
                    Line::from(format!("  port {} · addr {}:{}", d.port_path.as_deref().unwrap_or("-"), d.bus, d.address)).dark_gray(),
                    Line::from(format!("  {}", d.serial_number.as_deref().map_or("no serial number".to_string(), |s| format!("serial {s}")))).dark_gray(),
                ]))
            })
            .collect();
        let border = if self.focus == Focus::Devices { Style::new().fg(ACCENT) } else { Style::new() };
        let list = List::new(items)
            .block(Block::bordered().title(" Keyboards ").border_style(border))
            .highlight_style(Style::new().fg(ACCENT).reversed())
            .highlight_symbol("▶ ");
        frame.render_stateful_widget(list, area, &mut self.device_list);
    }

    fn draw_doc(&self, frame: &mut Frame, area: Rect) {
        let border = if self.focus == Focus::Grid { Style::new().fg(ACCENT) } else { Style::new() };
        let Some(doc) = &self.doc else {
            let block = Block::bordered().title(" Mapping ").border_style(border);
            frame.render_widget(Paragraph::new("Select a keyboard on the left.").block(block), area);
            return;
        };
        let title = format!(" {}{} ", short_path(&doc.path, &self.dir), if doc.dirty { " ●" } else { "" });
        let block = Block::bordered().title(title).border_style(border);
        let Some(config) = &doc.config else {
            let text = vec![
                Line::from("No mapping loaded for this keyboard."),
                Line::default(),
                Line::from(vec![Span::raw("n").fg(ACCENT).bold(), Span::raw("  create a new mapping (rows, columns, knobs, layers)")]),
                Line::from(vec![Span::raw("o").fg(ACCENT).bold(), Span::raw("  open another mapping file, e.g. one shared by identical pads")]),
            ];
            frame.render_widget(Paragraph::new(text).block(block), area);
            return;
        };

        let layer = &config.layers[doc.layer];
        let mut lines = vec![
            Line::from(vec![
                Span::raw("model ").dark_gray(),
                Span::raw(config.model.clone().unwrap_or_else(|| "(unset)".to_string())).bold(),
                Span::raw("   orientation ").dark_gray(),
                Span::raw(config.orientation.clone()),
                Span::raw(format!("   {}×{} buttons, {} knob(s)", config.rows, config.columns, config.knobs)).dark_gray(),
                Span::raw("   your keyboard ").dark_gray(),
                Span::raw(self.layout.label()).fg(ACCENT),
            ]),
            layer_tabs(config.layers.len(), doc.layer),
            on_pad_line(config, doc.on_pad.as_ref()),
            Line::default(),
        ];
        let diff: Vec<(usize, usize, usize)> = doc.on_pad.as_ref().map(|p| config.diff_cells(&p.config)).unwrap_or_default();
        let changed = |row: usize, col: usize| diff.contains(&(doc.layer, row, col));

        for row in 0..layer.grid_rows() {
            let label = if row < layer.buttons.len() {
                format!("row {:<6}", row + 1)
            } else {
                format!("knob {:<5}", row - layer.buttons.len() + 1)
            };
            let mut spans = vec![Span::raw(label).dark_gray()];
            for col in 0..layer.grid_row_len(row) {
                let selected = self.test.is_none() && self.focus == Focus::Grid && row == doc.row && col == doc.col;
                let hit = self.test.as_ref().and_then(|log| log.first()).is_some_and(|e| e.cells.contains(&(row, col)));
                spans.push(cell_span(layer.cell(row, col), &self.layout, selected, hit, changed(row, col)));
                spans.push(Span::raw(" "));
            }
            if row == layer.buttons.len().saturating_sub(1) && !layer.knobs.is_empty() {
                lines.push(Line::from(spans));
                let mut parts = vec![Span::raw(" ".repeat(11))];
                for part in KNOB_PARTS {
                    parts.push(Span::raw(format!("{part:^width$} ", width = CELL_WIDTH)).dark_gray());
                }
                lines.push(Line::default());
                lines.push(Line::from(parts));
                continue;
            }
            lines.push(Line::from(spans));
        }

        lines.push(Line::default());
        if self.test.is_none() {
            let value = layer.cell(doc.row, doc.col);
            let mut detail = vec![Span::raw(self.cell_name()).bold(), Span::raw(": ")];
            match value {
                None => detail.push(Span::raw("(none)")),
                Some(v) => {
                    let shown = self.layout.display(v);
                    detail.push(Span::raw(shown.clone()));
                    if shown != v {
                        detail.push(Span::raw(format!("   key `{v}`, types `{shown}` in {}", self.layout.label())).dark_gray());
                    }
                }
            }
            lines.push(Line::from(detail));
            if let Some(Err(err)) = value.map(check_action) {
                lines.push(Line::from(format!("✗ {err}")).red());
            }
            if let Some(on_pad) = doc.on_pad.as_ref().filter(|_| changed(doc.row, doc.col)) {
                let was = on_pad.config.layers.get(doc.layer).and_then(|l| {
                    (doc.row < l.grid_rows() && doc.col < l.grid_row_len(doc.row)).then(|| l.cell(doc.row, doc.col)).flatten()
                });
                lines.push(Line::from(format!("On the keyboard: {}", was.map_or("(none)".to_string(), |v| self.layout.display(v)))).yellow());
            }
        }

        let area = match &self.test {
            Some(log) => {
                let [top, bottom] = Layout::vertical([Constraint::Min(0), Constraint::Length(TEST_LOG_LEN as u16 + 6)]).areas(area);
                self.draw_test(frame, bottom, log, layer);
                top
            }
            None => area,
        };
        frame.render_widget(Paragraph::new(lines).block(block).wrap(Wrap { trim: false }), area);
    }

    fn draw_test(&self, frame: &mut Frame, area: Rect, log: &[TestEvent], layer: &super::mapping::EditableLayer) {
        let mut lines = vec![];
        if log.is_empty() {
            lines.push(Line::from("Press the keys of the pad (it must hold this mapping: u uploads it)."));
        }
        for (i, event) in log.iter().enumerate() {
            let what = if event.cells.is_empty() {
                Span::raw("no cell of this layer sends it").yellow()
            } else {
                let names: Vec<String> = event.cells.iter().map(|&(row, col)| self.cell_label(layer, row, col)).collect();
                Span::raw(format!("← {}", names.join(", "))).green()
            };
            let action = Span::raw(format!("{:<16}", self.layout.display(&event.action))).bold();
            let action = if i == 0 { action.fg(ACCENT) } else { action.dark_gray() };
            lines.push(Line::from(vec![Span::raw("  "), action, what]));
        }
        let media: Vec<String> = (0..layer.grid_rows())
            .flat_map(|row| (0..layer.grid_row_len(row)).map(move |col| (row, col)))
            .filter_map(|(row, col)| layer.cell(row, col).filter(|v| keytest::is_media(v)).map(|v| v.to_string()))
            .collect();
        let mut notes = vec![Line::default()];
        if !media.is_empty() {
            notes.push(Line::from(format!("Media keys never reach a terminal ({}): check the volume or player instead.", media.join(", "))).dark_gray());
        }
        notes.push(Line::from(format!("Read with your {} keyboard: if letters land on the wrong cells, press Esc then L to change it.", self.layout.label())).dark_gray());
        lines.extend(notes);
        let block = Block::bordered()
            .title(" Test — press the pad's keys, turn its knob · Esc stops ")
            .border_style(Style::new().fg(Color::Green));
        frame.render_widget(Paragraph::new(lines).block(block).wrap(Wrap { trim: false }), area);
    }

    fn cell_label(&self, layer: &super::mapping::EditableLayer, row: usize, col: usize) -> String {
        if row < layer.buttons.len() {
            if layer.buttons.len() == 1 { format!("button {}", col + 1) } else { format!("button r{} c{}", row + 1, col + 1) }
        } else {
            format!("knob {} {}", row - layer.buttons.len() + 1, KNOB_PARTS[col.min(2)])
        }
    }

    fn cell_name(&self) -> String {
        let Some(doc) = &self.doc else { return String::new() };
        let Some(config) = &doc.config else { return String::new() };
        let layer = &config.layers[doc.layer];
        if doc.row < layer.buttons.len() {
            format!("Layer {} · button row {} col {}", doc.layer + 1, doc.row + 1, doc.col + 1)
        } else {
            format!("Layer {} · knob {} {}", doc.layer + 1, doc.row - layer.buttons.len() + 1, KNOB_PARTS[doc.col.min(2)])
        }
    }
}

/// `<model>-<serial or port path>.yaml`: the port path is the only stable id of
/// keyboards without a serial number.
pub fn device_file_name(device: &ListedDevice) -> String {
    let model = device.models.first().map_or("keyboard", |m| m.model.as_str());
    let place = match (&device.serial_number, &device.port_path) {
        (Some(serial), _) => serial.clone(),
        (None, Some(port)) => format!("port{port}"),
        (None, None) => format!("bus{}-addr{}", device.bus, device.address),
    };
    format!("{model}-{place}.yaml")
}

/// `<dir>/.uploaded/<device file name>`: what this tool last uploaded to that keyboard,
/// kept per keyboard (not per mapping file) since the pad cannot be read back.
pub fn uploaded_record(dir: &Path, device: &ListedDevice) -> PathBuf {
    dir.join(".uploaded").join(device_file_name(device))
}

pub struct Uploaded {
    pub model: String,
    /// Whether the upload could be recorded in `.uploaded/` for later comparison.
    pub recorded: Result<()>,
}

/// Validates `config`, uploads it to `device` (by USB address), then records it.
pub fn upload_mapping(devel: &DevelOptions, dir: &Path, device: &ListedDevice, config: &EditableConfig) -> Result<Uploaded> {
    config.validate()?;
    let mut devel = devel.clone();
    devel.address = Some((device.bus, device.address));
    let model = crate::upload(&devel, config.to_config()?)?.model;
    let record = uploaded_record(dir, device);
    let recorded = std::fs::create_dir_all(record.parent().unwrap_or(dir)).map_err(anyhow::Error::from).and_then(|()| config.save(&record));
    Ok(Uploaded { model: model.to_string(), recorded })
}

fn device_of(devices: &[ListedDevice], address: (u8, u8)) -> &ListedDevice {
    devices.iter().find(|d| (d.bus, d.address) == address).expect("the selected device")
}

/// "5 min ago", "3 h ago", "2 days ago".
pub fn ago(time: std::time::SystemTime) -> String {
    let secs = time.elapsed().map_or(0, |d| d.as_secs());
    match secs {
        0..60 => "just now".to_string(),
        60..3600 => format!("{} min ago", secs / 60),
        3600..86400 => format!("{} h ago", secs / 3600),
        _ => format!("{} days ago", secs / 86400),
    }
}

fn cell_span(value: Option<&str>, layout: &KeyLayout, selected: bool, hit: bool, changed: bool) -> Span<'static> {
    let shown = value.map(|v| layout.display(v));
    let text = match &shown {
        None => "·".to_string(),
        Some(v) if v.chars().count() > CELL_WIDTH - 2 => format!("{}…", v.chars().take(CELL_WIDTH - 3).collect::<String>()),
        Some(v) => v.clone(),
    };
    let mut style = match value {
        None => Style::new().fg(Color::DarkGray),
        Some(v) if check_action(v).is_err() => Style::new().fg(Color::Red),
        Some(_) => Style::new(),
    };
    if changed {
        style = style.fg(Color::Yellow).underlined();
    }
    if selected {
        style = style.fg(Color::Black).bg(ACCENT).bold();
    }
    if hit {
        style = style.fg(Color::Black).bg(Color::Green).bold();
    }
    Span::styled(format!("[{text:^width$}]", width = CELL_WIDTH - 2), style)
}

/// What the keyboard holds compared with the mapping on screen.
fn on_pad_line(config: &EditableConfig, on_pad: Option<&OnPad>) -> Line<'static> {
    let Some(on_pad) = on_pad else {
        let text = if config.model.as_deref() == Some("tezuo") {
            "Keyboard: not uploaded from this tool yet. The `read` command shows what the button holds."
        } else {
            "Keyboard: not uploaded from this tool yet, so its content is unknown (a pad cannot be read back)."
        };
        return Line::from(text).dark_gray();
    };
    let diff = config.diff_cells(&on_pad.config);
    let orientation = config.orientation != on_pad.config.orientation;
    if diff.is_empty() && !orientation {
        return Line::from(format!("Keyboard: same as this mapping (uploaded {}).", on_pad.age)).green();
    }
    let mut what = vec![];
    if !diff.is_empty() {
        let layers: std::collections::BTreeSet<usize> = diff.iter().map(|&(l, _, _)| l + 1).collect();
        let layers = layers.iter().map(|l| l.to_string()).collect::<Vec<_>>().join(", ");
        what.push(format!("{} cell(s) differ, in yellow (layer {layers})", diff.len()));
    }
    if orientation {
        what.push(format!("orientation was {}", on_pad.config.orientation));
    }
    Line::from(format!("Keyboard: {} since the upload {}. u to upload.", what.join("; "), on_pad.age)).yellow()
}

fn layer_tabs(count: usize, current: usize) -> Line<'static> {
    let mut spans = vec![Span::raw("layer ").dark_gray()];
    for i in 0..count {
        let span = Span::raw(format!(" {} ", i + 1));
        spans.push(if i == current { span.fg(Color::Black).bg(ACCENT).bold() } else { span.dark_gray() });
    }
    Line::from(spans)
}

fn short_path(path: &Path, dir: &Path) -> String {
    path.strip_prefix(dir).unwrap_or(path).display().to_string()
}

const NEW_LAYOUT_HINT: &str = "\
Type 4 numbers separated by spaces: rows columns knobs layers
Hold the pad with its knob(s) on the right, then count:
  rows     lines of buttons
  columns  buttons in each line
  knobs    knobs (0 if none)
  layers   key layers: 1, or 3 if the pad has a layer button
3 buttons in a line + 1 knob: 1 3 1 1      single button, no knob: 1 1 0 1";

fn describe_layout((rows, columns, knobs, layers): (u8, u8, u8, u8)) -> String {
    let plural = |n: u8, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
    let buttons = if rows == 1 {
        format!("{} in a line", plural(columns, "button"))
    } else {
        format!("{} of {}", plural(rows, "line"), plural(columns, "button"))
    };
    format!("{buttons}, {}, {}", plural(knobs, "knob"), plural(layers, "layer"))
}

fn parse_layout(text: &str) -> Result<(u8, u8, u8, u8)> {
    let numbers: Vec<u8> = text
        .split_whitespace()
        .map(|n| n.parse::<u8>().map_err(|_| anyhow!("{n:?} is not a number")))
        .collect::<Result<_>>()?;
    let (rows, columns, knobs, layers) = match numbers[..] {
        [r, c, k] => (r, c, k, 1),
        [r, c, k, l] => (r, c, k, l),
        _ => return Err(anyhow!("expected: rows columns knobs [layers]")),
    };
    if rows == 0 || columns == 0 {
        return Err(anyhow!("rows and columns must be at least 1"));
    }
    if layers == 0 || layers > 16 {
        return Err(anyhow!("layers must be between 1 and 16"));
    }
    Ok((rows, columns, knobs, layers))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::list::ListedModel;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::KeyModifiers;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn typed(editor: &mut Editor, text: &str) {
        for c in text.chars() {
            editor.handle_key(key(KeyCode::Char(c)));
        }
    }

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

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ch57x-editor-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn screen(editor: &mut Editor) -> String {
        let mut terminal = Terminal::new(TestBackend::new(130, 36)).unwrap();
        terminal.draw(|frame| editor.draw(frame)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..buffer.area.height)
            .map(|y| (0..buffer.area.width).map(|x| buffer[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn create_edit_and_save_a_mapping() {
        let dir = temp_dir("create");
        let mut editor = Editor::with_devices(DevelOptions::default(), dir.clone(), vec![pad(4, "1-1.3"), pad(5, "1-1.4")]);
        let path = dir.join("ch57x-2-port1-1.3.yaml");
        assert!(screen(&mut editor).contains("No mapping loaded"));

        // New 1×3 + 1 knob mapping, one layer (prefilled).
        editor.handle_key(key(KeyCode::Char('n')));
        editor.handle_key(key(KeyCode::Enter));
        // Button 1 = ctrl-c, button 3 = d, knob press = mute.
        editor.handle_key(key(KeyCode::Enter));
        typed(&mut editor, "ctrl-c");
        editor.handle_key(key(KeyCode::Enter));
        editor.handle_key(key(KeyCode::Right));
        editor.handle_key(key(KeyCode::Right));
        editor.handle_key(key(KeyCode::Enter));
        typed(&mut editor, "d");
        editor.handle_key(key(KeyCode::Enter));
        editor.handle_key(key(KeyCode::Down));
        editor.handle_key(key(KeyCode::Left));
        editor.handle_key(key(KeyCode::Enter));
        typed(&mut editor, "mute");
        editor.handle_key(key(KeyCode::Enter));

        // Leaving with unsaved changes asks first: one Esc warns, any other key cancels.
        assert_eq!(editor.handle_key(key(KeyCode::Esc)), Outcome::Stay);
        editor.handle_key(key(KeyCode::Up));
        assert_eq!(editor.handle_key(key(KeyCode::Esc)), Outcome::Stay);
        editor.handle_key(key(KeyCode::Char('s')));
        let text = screen(&mut editor);
        assert!(text.contains("Config is valid"), "{text}");

        let saved = EditableConfig::load(&path).unwrap();
        assert_eq!(saved.model.as_deref(), Some("ch57x-2"));
        assert_eq!(saved.layers[0].buttons[0], vec![Some("ctrl-c".into()), None, Some("d".into())]);
        assert_eq!(saved.layers[0].knobs[0].press.as_deref(), Some("mute"));
        assert_eq!(editor.handle_key(key(KeyCode::Esc)), Outcome::Back);

        // The other pad has its own file.
        let mut editor = Editor::with_devices(DevelOptions::default(), dir.clone(), vec![pad(4, "1-1.3"), pad(5, "1-1.4")]);
        assert!(screen(&mut editor).contains("ctrl-c"), "file of pad 1 is loaded");
        editor.handle_key(key(KeyCode::Down));
        assert!(screen(&mut editor).contains("ch57x-2-port1-1.4.yaml"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn compares_the_mapping_with_the_last_upload_to_that_keyboard() {
        let dir = temp_dir("on-pad");
        let mut uploaded = EditableConfig::new(Some("ch57x-2".into()), 1, 3, 1, 1);
        uploaded.layers[0].set_cell(0, 0, Some("a".into()));
        uploaded.layers[0].set_cell(0, 1, Some("b".into()));
        let mut current = uploaded.clone();
        current.layers[0].set_cell(0, 1, Some("x".into()));
        current.save(&dir.join("ch57x-2-port1-1.3.yaml")).unwrap();

        // Never uploaded: unknown.
        let mut editor = Editor::with_devices(DevelOptions::default(), dir.clone(), vec![pad(4, "1-1.3")]);
        assert!(screen(&mut editor).contains("not uploaded from this tool yet"));

        // Red if the record is ignored: the line would still say unknown.
        std::fs::create_dir_all(dir.join(".uploaded")).unwrap();
        uploaded.save(&dir.join(".uploaded/ch57x-2-port1-1.3.yaml")).unwrap();
        let mut editor = Editor::with_devices(DevelOptions::default(), dir.clone(), vec![pad(4, "1-1.3")]);
        let text = screen(&mut editor);
        assert!(text.contains("1 cell(s) differ, in yellow (layer 1)"), "{text}");
        editor.handle_key(key(KeyCode::Tab));
        editor.handle_key(key(KeyCode::Right));
        assert!(screen(&mut editor).contains("On the keyboard: b"));

        // Same content: says so.
        current.save(&dir.join(".uploaded/ch57x-2-port1-1.3.yaml")).unwrap();
        let mut editor = Editor::with_devices(DevelOptions::default(), dir.clone(), vec![pad(4, "1-1.3")]);
        assert!(screen(&mut editor).contains("Keyboard: same as this mapping"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn upload_saves_the_file_first_even_when_the_upload_fails() {
        let dir = temp_dir("upload-saves");
        // Address 250 matches no real device: nothing reaches a plugged-in pad.
        let mut editor = Editor::with_devices(DevelOptions::default(), dir.clone(), vec![pad(250, "9-9")]);
        editor.handle_key(key(KeyCode::Char('n')));
        editor.handle_key(key(KeyCode::Enter));
        editor.handle_key(key(KeyCode::Enter));
        typed(&mut editor, "b");
        editor.handle_key(key(KeyCode::Enter));
        editor.handle_key(key(KeyCode::Char('u')));
        // Red if u stops saving: the file would not exist.
        let saved = std::fs::read_to_string(dir.join("ch57x-2-port9-9.yaml")).unwrap();
        assert!(saved.contains("\"b\""), "{saved}");
        assert!(!editor.is_dirty());
        let status: String = editor.status.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(status.starts_with("✗ Saved ch57x-2-port9-9.yaml, but the upload failed"), "{status}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn esc_twice_leaves_without_saving() {
        let dir = temp_dir("discard");
        let mut editor = Editor::with_devices(DevelOptions::default(), dir.clone(), vec![pad(4, "1-1.3")]);
        editor.handle_key(key(KeyCode::Char('n')));
        editor.handle_key(key(KeyCode::Enter));
        assert_eq!(editor.handle_key(key(KeyCode::Esc)), Outcome::Stay);
        assert!(screen(&mut editor).contains("Esc again to leave without saving"));
        assert_eq!(editor.handle_key(key(KeyCode::Esc)), Outcome::Back);
        assert!(!dir.join("ch57x-2-port1-1.3.yaml").exists(), "nothing was written");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn invalid_action_is_flagged_and_blocks_nothing_but_validation() {
        let dir = temp_dir("invalid");
        let mut editor = Editor::with_devices(DevelOptions::default(), dir.clone(), vec![pad(4, "1-1.3")]);
        editor.handle_key(key(KeyCode::Char('n')));
        editor.handle_key(key(KeyCode::Enter));
        editor.handle_key(key(KeyCode::Enter));
        typed(&mut editor, "notakey");
        assert!(screen(&mut editor).contains('✗'), "the prompt shows the error while typing");
        editor.handle_key(key(KeyCode::Enter));
        editor.handle_key(key(KeyCode::Char('s')));
        let status: String = editor.status.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(status.contains("Layer 1 · button row 1 col 1: `notakey`"), "{status}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn azerty_mac_stores_the_key_that_types_the_character_and_shows_the_character() {
        let dir = temp_dir("azerty");
        std::fs::write(dir.join(".layout"), "azerty mac\n").unwrap();
        let mut editor = Editor::with_devices(DevelOptions::default(), dir.clone(), vec![pad(4, "1-1.3")]);
        editor.handle_key(key(KeyCode::Char('n')));
        editor.handle_key(key(KeyCode::Enter));
        editor.handle_key(key(KeyCode::Enter));
        typed(&mut editor, "cmd-a");
        editor.handle_key(key(KeyCode::Enter));
        let layer = &editor.doc.as_ref().unwrap().config.as_ref().unwrap().layers[0];
        // Red if the character is stored as typed: `a` is the key that types `q` here.
        assert_eq!(layer.buttons[0][0].as_deref(), Some("cmd-q"));
        let text = screen(&mut editor);
        assert!(text.contains("[     cmd-a      ]"), "the grid shows what it types: {text}");
        assert!(text.contains("key `cmd-q`, types `cmd-a` in AZERTY · Mac"), "{text}");
        // Editing again starts from what is shown, and stores the same key.
        editor.handle_key(key(KeyCode::Enter));
        editor.handle_key(key(KeyCode::Enter));
        let layer = &editor.doc.as_ref().unwrap().config.as_ref().unwrap().layers[0];
        assert_eq!(layer.buttons[0][0].as_deref(), Some("cmd-q"));
        // L cycles the layout and saves it.
        editor.handle_key(key(KeyCode::Char('L')));
        assert_eq!(std::fs::read_to_string(dir.join(".layout")).unwrap(), "qwerty pc\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_typed_symbol_is_stored_under_its_key_name() {
        let dir = temp_dir("symbol");
        let mut editor = Editor::with_devices(DevelOptions::default(), dir.clone(), vec![pad(4, "1-1.3")]);
        editor.handle_key(key(KeyCode::Char('n')));
        editor.handle_key(key(KeyCode::Enter));
        editor.handle_key(key(KeyCode::Down));
        editor.handle_key(key(KeyCode::Enter));
        typed(&mut editor, "+");
        assert!(screen(&mut editor).contains("Enter stores it as key `numpadplus`"));
        editor.handle_key(key(KeyCode::Enter));
        let layer = &editor.doc.as_ref().unwrap().config.as_ref().unwrap().layers[0];
        assert_eq!(layer.knobs[0].ccw.as_deref(), Some("numpadplus"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn layers_can_be_added_and_removed() {
        let dir = temp_dir("layers");
        let mut editor = Editor::with_devices(DevelOptions::default(), dir.clone(), vec![pad(4, "1-1.3")]);
        editor.handle_key(key(KeyCode::Char('n')));
        editor.handle_key(key(KeyCode::Enter));
        editor.handle_key(key(KeyCode::Char('+')));
        editor.handle_key(key(KeyCode::Char('+')));
        let layers = |e: &Editor| e.doc.as_ref().unwrap().config.as_ref().unwrap().layers.len();
        assert_eq!(layers(&editor), 3);
        editor.handle_key(key(KeyCode::Char('-')));
        assert_eq!(layers(&editor), 2);
        editor.handle_key(key(KeyCode::Char('s')));
        assert!(EditableConfig::load(&dir.join("ch57x-2-port1-1.3.yaml")).unwrap().validate().is_ok());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn test_mode_shows_which_cell_sent_a_key() {
        let dir = temp_dir("test-mode");
        let mut config = EditableConfig::new(Some("ch57x-2".into()), 1, 3, 1, 1);
        config.layers[0].set_cell(0, 0, Some("b".into()));
        config.layers[0].set_cell(0, 1, Some("ctrl-c".into()));
        config.layers[0].set_cell(1, 2, Some("volumeup".into()));
        config.save(&dir.join("ch57x-2-port1-1.3.yaml")).unwrap();

        let mut editor = Editor::with_devices(DevelOptions::default(), dir.clone(), vec![pad(4, "1-1.3")]);
        editor.handle_key(key(KeyCode::Char('t')));
        assert!(editor.is_testing());
        // While testing, keys are recorded, not taken as commands (`s` would save).
        editor.handle_key(key(KeyCode::Char('b')));
        editor.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        editor.handle_key(key(KeyCode::Char('x')));
        let text = screen(&mut editor);
        assert!(text.contains("← button 2"), "ctrl-c comes from button 2:\n{text}");
        assert!(text.contains("← button 1"), "{text}");
        assert!(text.contains("no cell of this layer sends it"), "{text}");
        assert!(text.contains("Media keys never reach a terminal (volumeup)"), "{text}");

        editor.handle_key(key(KeyCode::Esc));
        assert!(!editor.is_testing());
        assert_eq!(editor.handle_key(key(KeyCode::Esc)), Outcome::Back, "nothing was changed by the test");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn parses_layouts() {
        assert_eq!(parse_layout("1 3 1").unwrap(), (1, 3, 1, 1));
        assert_eq!(parse_layout("3 4 2 3").unwrap(), (3, 4, 2, 3));
        assert!(parse_layout("0 3 1").is_err());
        assert!(parse_layout("1 3").is_err());
        assert!(parse_layout("a b c").is_err());
        assert_eq!(describe_layout((1, 3, 1, 1)), "3 buttons in a line, 1 knob, 1 layer");
        assert_eq!(describe_layout((3, 4, 2, 3)), "3 lines of 4 buttons, 2 knobs, 3 layers");
    }
}
