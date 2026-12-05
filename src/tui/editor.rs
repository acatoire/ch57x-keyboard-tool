//! Editor page: pick a detected keyboard, edit its mapping, save and upload it.

use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, List, ListItem, ListState, Paragraph, Wrap};

use super::mapping::{EditableConfig, KNOB_PARTS, check_action};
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
}

impl Editor {
    pub fn new(devel: DevelOptions, dir: PathBuf) -> Self {
        let mut editor = Self::with_devices(devel, dir, vec![]);
        editor.rescan();
        editor
    }

    pub fn with_devices(devel: DevelOptions, dir: PathBuf, devices: Vec<ListedDevice>) -> Self {
        let mut editor = Self {
            devel,
            dir,
            devices: vec![],
            device_list: ListState::default(),
            focus: Focus::Devices,
            doc: None,
            input: None,
            status: Line::default(),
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
        let model = device.models.first().map_or("keyboard", |m| m.model.as_str());
        let place = match (&device.serial_number, &device.port_path) {
            (Some(serial), _) => serial.clone(),
            (None, Some(port)) => format!("port{port}"),
            (None, None) => format!("bus{}-addr{}", device.bus, device.address),
        };
        self.dir.join(format!("{model}-{place}.yaml"))
    }

    fn open_default(&mut self) {
        if let Some(device) = self.selected_device() {
            let path = self.default_path(device);
            self.open(path);
        }
    }

    fn open(&mut self, path: PathBuf) {
        let config = if path.exists() {
            match EditableConfig::load(&path) {
                Ok(config) => {
                    self.info(format!("Loaded {}.", path.display()));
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
        self.doc = Some(Doc { path, config, layer: 0, row: 0, col: 0, dirty: false });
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

    pub fn handle_key(&mut self, key: KeyEvent) -> Outcome {
        if self.input.is_some() {
            self.handle_input_key(key);
            return Outcome::Stay;
        }

        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                if self.is_dirty() {
                    self.error("Unsaved changes: s to save, r to reload from disk, then leave.".to_string());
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
            _ => match self.focus {
                Focus::Devices => self.handle_devices_key(key),
                Focus::Grid => self.handle_grid_key(key),
            },
        }
        Outcome::Stay
    }

    fn handle_devices_key(&mut self, key: KeyEvent) {
        let moved = match key.code {
            KeyCode::Up | KeyCode::Char('k') => Some(-1),
            KeyCode::Down | KeyCode::Char('j') => Some(1),
            _ => None,
        };
        if let Some(delta) = moved {
            if self.devices.is_empty() {
                return;
            }
            if self.is_dirty() {
                self.error("Unsaved changes: s to save or r to reload before switching keyboard.".to_string());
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
                config.layers[doc.layer].cell(doc.row, doc.col).unwrap_or_default().to_string()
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
                config.layers[doc.layer].set_cell(doc.row, doc.col, Some(input.text.clone()));
                doc.dirty = true;
                match check_action(&input.text) {
                    Ok(()) => self.info("Changed. s to save, u to save and upload.".to_string()),
                    Err(err) => self.error(format!("Kept, but not a valid action: {err}")),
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
        self.save();
        let config = self.doc.as_ref().and_then(|d| d.config.as_ref()).unwrap();
        let result = config.validate().and_then(|()| config.to_config()).and_then(|config| {
            let mut devel = self.devel.clone();
            devel.address = Some(address);
            crate::upload(&devel, config)
        });
        match result {
            Ok(model) => self.ok(format!("Uploaded to the {model} keyboard at {}:{} 🎉 Try its keys.", address.0, address.1)),
            Err(err) => self.error(format!("Upload failed: {err:#}")),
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
        let keys: &[(&str, &str)] = match self.focus {
            Focus::Devices => &[("↑↓", "keyboard"), ("Tab/Enter", "edit"), ("l", "rescan"), ("n", "new"), ("o", "open file"), ("u", "upload"), ("Esc", "home")],
            Focus::Grid => &[("arrows", "move"), ("Enter", "edit"), ("Del", "clear"), ("[ ]", "layer"), ("+ -", "add/remove layer"), ("s", "save"), ("u", "upload"), ("Tab", "keyboards"), ("Esc", "home")],
        };
        frame.render_widget(help_line(keys), footer);

        if let Some(input) = &self.input {
            let (title, hint, feedback) = match input.kind {
                InputKind::Cell => (
                    "Action",
                    format!(
                        "{}\nExamples: b, ctrl-c, alt-tab,f4 (sequence), volumeup, click, wheel(-1).\nLeave empty for no action. Every name: Home › 3 Show keys.",
                        self.cell_name()
                    ),
                    match check_action(&input.text) {
                        Ok(()) if input.text.trim().is_empty() => Feedback::Ok("no action".to_string()),
                        Ok(()) => Feedback::Ok("valid action".to_string()),
                        Err(err) => Feedback::Error(err),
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
            ]),
            layer_tabs(config.layers.len(), doc.layer),
            Line::default(),
        ];

        for row in 0..layer.grid_rows() {
            let label = if row < layer.buttons.len() {
                format!("row {:<6}", row + 1)
            } else {
                format!("knob {:<5}", row - layer.buttons.len() + 1)
            };
            let mut spans = vec![Span::raw(label).dark_gray()];
            for col in 0..layer.grid_row_len(row) {
                let selected = self.focus == Focus::Grid && row == doc.row && col == doc.col;
                spans.push(cell_span(layer.cell(row, col), selected));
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
        let value = layer.cell(doc.row, doc.col);
        lines.push(Line::from(vec![Span::raw(self.cell_name()).bold(), Span::raw(": "), Span::raw(value.unwrap_or("(none)").to_string())]));
        if let Some(Err(err)) = value.map(check_action) {
            lines.push(Line::from(format!("✗ {err}")).red());
        }

        frame.render_widget(Paragraph::new(lines).block(block).wrap(Wrap { trim: false }), area);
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

fn cell_span(value: Option<&str>, selected: bool) -> Span<'static> {
    let text = match value {
        None => "·".to_string(),
        Some(v) if v.chars().count() > CELL_WIDTH - 2 => format!("{}…", v.chars().take(CELL_WIDTH - 3).collect::<String>()),
        Some(v) => v.to_string(),
    };
    let mut style = match value {
        None => Style::new().fg(Color::DarkGray),
        Some(v) if check_action(v).is_err() => Style::new().fg(Color::Red),
        Some(_) => Style::new(),
    };
    if selected {
        style = style.fg(Color::Black).bg(ACCENT).bold();
    }
    Span::styled(format!("[{text:^width$}]", width = CELL_WIDTH - 2), style)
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

        // Leaving with unsaved changes is refused.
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
        assert!(screen(&mut editor).contains("not valid"));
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
