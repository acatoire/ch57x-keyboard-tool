//! LED page: pick a keyboard, then one of the LED modes its model knows, each with a
//! line saying what it turns on. Applied to that keyboard only (by USB address).

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, List, ListItem, ListState, Paragraph, Wrap};

use super::editor::Outcome;
use super::{ACCENT, help_line, title_line};
use crate::config::KeyboardModel;
use crate::list::ListedDevice;
use crate::options::DevelOptions;

/// Colours of the 0x8840 / 0x8842 LEDs; white exists for the backlight only.
const COLORS: &[(&str, Color)] = &[
    ("red", Color::Red),
    ("orange", Color::Rgb(255, 140, 0)),
    ("yellow", Color::Yellow),
    ("green", Color::Green),
    ("cyan", Color::Cyan),
    ("blue", Color::Blue),
    ("purple", Color::Magenta),
    ("white", Color::White),
];

pub struct LedChoice {
    pub label: &'static str,
    pub help: &'static str,
    /// The `led` command word for 884x modes, or the mode number for 8890.
    kind: ChoiceKind,
}

enum ChoiceKind {
    Mode884x { word: &'static str, colour: bool, white: bool },
    Mode8890(u8),
    /// Any 8890 mode number, 0 to 255, picked on the page: a value nobody tried may hold an effect.
    Mode8890Any,
}

/// The LED modes a model knows, as the tool implements them.
pub fn choices(model: KeyboardModel) -> Vec<LedChoice> {
    match model {
        KeyboardModel::Ch57x_1 => vec![
            LedChoice { label: "Off", help: "All LEDs off.", kind: ChoiceKind::Mode884x { word: "off", colour: false, white: false } },
            LedChoice {
                label: "Backlight",
                help: "Always on, every key lit in the chosen colour (white allowed).",
                kind: ChoiceKind::Mode884x { word: "backlight", colour: true, white: true },
            },
            LedChoice {
                label: "Light on press",
                help: "Dark at rest; the key you press lights up in the chosen colour.",
                kind: ChoiceKind::Mode884x { word: "press", colour: true, white: false },
            },
            LedChoice {
                label: "Shock",
                help: "Dark at rest; a light effect spreads from the key you press.",
                kind: ChoiceKind::Mode884x { word: "shock", colour: true, white: false },
            },
            LedChoice {
                label: "Shock 2",
                help: "Dark at rest; a second light effect when a key is pressed.",
                kind: ChoiceKind::Mode884x { word: "shock2", colour: true, white: false },
            },
        ],
        KeyboardModel::Ch57x_2 => {
            // Effects seen on two 1189:8890 pads (2026-12-05). The protocol sends only the mode
            // number: the effects are fixed in the pad's firmware and cannot be changed.
            vec![
                LedChoice { label: "Mode 0", help: "Probably off. Not checked yet.", kind: ChoiceKind::Mode8890(0) },
                LedChoice {
                    label: "Mode 1",
                    help: "Reacts to keys: a key lights a random colour, which changes on release, blinks, then goes out.",
                    kind: ChoiceKind::Mode8890(1),
                },
                LedChoice {
                    label: "Mode 2",
                    help: "Rainbow chaser, always on (green, red, blue, purple…); keys do not change it.",
                    kind: ChoiceKind::Mode8890(2),
                },
                LedChoice { label: "Mode 3", help: "Off, keys do nothing: the firmware seems to know modes 0 to 2 only.", kind: ChoiceKind::Mode8890(3) },
                LedChoice { label: "Mode 4", help: "Off, keys do nothing (like mode 3).", kind: ChoiceKind::Mode8890(4) },
                LedChoice { label: "Mode 5", help: "Off, keys do nothing (like mode 3).", kind: ChoiceKind::Mode8890(5) },
                LedChoice {
                    label: "Search modes",
                    help: "Every value from 0 to 255: Enter sends the number, then moves to the next. ←→ ±1, [ ] ±10.",
                    kind: ChoiceKind::Mode8890Any,
                },
            ]
        }
        KeyboardModel::Ch57x_3 | KeyboardModel::Tezuo => vec![],
    }
}

impl LedChoice {
    pub fn uses_colour(&self) -> bool {
        matches!(self.kind, ChoiceKind::Mode884x { colour: true, .. })
    }

    fn allows_white(&self) -> bool {
        matches!(self.kind, ChoiceKind::Mode884x { white: true, .. })
    }

    fn picks_number(&self) -> bool {
        matches!(self.kind, ChoiceKind::Mode8890Any)
    }

    pub fn uses_layer(&self) -> bool {
        matches!(self.kind, ChoiceKind::Mode884x { .. })
    }

    /// Arguments of the `led` command. `layer` is 1-based as shown on screen; `number` is
    /// the value of "Search modes".
    pub fn args(&self, colour: &str, layer: u8, number: u8) -> Vec<String> {
        match &self.kind {
            ChoiceKind::Mode884x { word, colour: with_colour, .. } => {
                let mut args = vec![(layer - 1).to_string(), word.to_string()];
                if *with_colour {
                    args.push(colour.to_string());
                }
                args
            }
            ChoiceKind::Mode8890(mode) => vec![mode.to_string()],
            ChoiceKind::Mode8890Any => vec![number.to_string()],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Keyboards,
    Choices,
}

pub struct LedPage {
    devel: DevelOptions,
    devices: Vec<ListedDevice>,
    device_list: ListState,
    choice_list: ListState,
    focus: Focus,
    colour: usize,
    layer: u8,
    /// The value of "Search modes" (8890): the next mode Enter sends.
    number: u8,
    status: Line<'static>,
}

impl LedPage {
    pub fn new(devel: DevelOptions) -> Self {
        let devices = match crate::list::list_devices(false) {
            Ok(devices) => devices.into_iter().filter(|d| !d.models.is_empty()).collect(),
            Err(_) => vec![],
        };
        Self::with_devices(devel, devices)
    }

    pub fn with_devices(devel: DevelOptions, devices: Vec<ListedDevice>) -> Self {
        let status = if devices.is_empty() {
            Line::from("No keyboard found. Plug one in, then come back to this page.")
        } else {
            Line::from("Pick a keyboard, then a mode, and press Enter to apply it.")
        };
        let focus = if devices.len() == 1 { Focus::Choices } else { Focus::Keyboards };
        Self {
            devel,
            device_list: ListState::default().with_selected((!devices.is_empty()).then_some(0)),
            devices,
            choice_list: ListState::default().with_selected(Some(0)),
            focus,
            colour: 0,
            layer: 1,
            number: 0,
            status,
        }
    }

    fn model(&self) -> Option<KeyboardModel> {
        let device = self.device_list.selected().and_then(|i| self.devices.get(i))?;
        device.models.first()?.model.parse().ok()
    }

    fn choices(&self) -> Vec<LedChoice> {
        self.model().map(choices).unwrap_or_default()
    }

    fn selected_choice(&self) -> Option<LedChoice> {
        let index = self.choice_list.selected()?;
        self.choices().into_iter().nth(index)
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Outcome {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => return Outcome::Back,
            KeyCode::Tab | KeyCode::BackTab => {
                self.focus = if self.focus == Focus::Keyboards { Focus::Choices } else { Focus::Keyboards };
            }
            KeyCode::Up | KeyCode::Char('k') => self.move_selection(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_selection(1),
            KeyCode::Left | KeyCode::Char('h') if self.picking_number() => self.number = self.number.wrapping_sub(1),
            KeyCode::Right | KeyCode::Char('l') if self.picking_number() => self.number = self.number.wrapping_add(1),
            KeyCode::Char('[') if self.picking_number() => self.number = self.number.wrapping_sub(10),
            KeyCode::Char(']') if self.picking_number() => self.number = self.number.wrapping_add(10),
            KeyCode::Left | KeyCode::Char('h') => self.change_colour(-1),
            KeyCode::Right | KeyCode::Char('l') => self.change_colour(1),
            KeyCode::Char('[') => self.layer = if self.layer == 1 { 3 } else { self.layer - 1 },
            KeyCode::Char(']') => self.layer = if self.layer == 3 { 1 } else { self.layer + 1 },
            KeyCode::Enter => {
                if self.focus == Focus::Keyboards {
                    self.focus = Focus::Choices;
                } else {
                    self.apply();
                }
            }
            _ => {}
        }
        Outcome::Stay
    }

    /// After a search mode was sent: the next Enter tries the next number.
    fn searched(&mut self, address: (u8, u8)) -> Line<'static> {
        let sent = self.number;
        self.number = self.number.wrapping_add(1);
        Line::from(format!("✓ Mode {sent} sent to the keyboard at {}:{}. Look at its LED; Enter tries mode {}.", address.0, address.1, self.number)).green()
    }

    fn picking_number(&self) -> bool {
        self.focus == Focus::Choices && self.selected_choice().is_some_and(|c| c.picks_number())
    }

    fn move_selection(&mut self, delta: isize) {
        let (list, len) = match self.focus {
            Focus::Keyboards => (&mut self.device_list, self.devices.len()),
            Focus::Choices => {
                let len = self.choices().len();
                (&mut self.choice_list, len)
            }
        };
        if len == 0 {
            return;
        }
        let current = list.selected().unwrap_or(0) as isize;
        list.select(Some((current + delta).clamp(0, len as isize - 1) as usize));
        if self.focus == Focus::Keyboards {
            self.choice_list.select(Some(0));
        }
        self.fix_colour();
    }

    fn change_colour(&mut self, delta: isize) {
        let Some(choice) = self.selected_choice() else { return };
        if !choice.uses_colour() {
            return;
        }
        let count = if choice.allows_white() { COLORS.len() } else { COLORS.len() - 1 };
        self.colour = (self.colour as isize + delta).rem_euclid(count as isize) as usize;
    }

    /// White is for the backlight only: leave it when another mode is picked.
    fn fix_colour(&mut self) {
        if let Some(choice) = self.selected_choice()
            && !choice.allows_white()
            && self.colour == COLORS.len() - 1
        {
            self.colour = 0;
        }
    }

    fn apply(&mut self) {
        let Some(device) = self.device_list.selected().and_then(|i| self.devices.get(i)) else { return };
        let Some(choice) = self.selected_choice() else {
            self.status = Line::from("✗ This keyboard model has no known LED control.").red();
            return;
        };
        let address = (device.bus, device.address);
        let args = choice.args(COLORS[self.colour].0, self.layer, self.number);
        let mut devel = self.devel.clone();
        devel.address = Some(address);
        self.status = match crate::set_led(&devel, self.model(), args.clone()) {
            // Searching: the next Enter tries the next number.
            Ok(()) if choice.picks_number() => self.searched(address),
            Ok(()) => Line::from(format!("✓ {} sent to the keyboard at {}:{} (led {}). Look at its LED.", choice.label, address.0, address.1, args.join(" "))).green(),
            Err(err) => Line::from(format!("✗ LED command failed: {err:#}")).red(),
        };
    }

    pub fn draw(&mut self, frame: &mut Frame) {
        let [header, body, status, footer] =
            Layout::vertical([Constraint::Length(1), Constraint::Min(0), Constraint::Length(1), Constraint::Length(1)]).areas(frame.area());
        frame.render_widget(title_line("LED mode", "what each mode turns on, for the selected keyboard"), header);
        let [left, right] = Layout::horizontal([Constraint::Length(34), Constraint::Min(0)]).areas(body);
        self.draw_keyboards(frame, left);
        self.draw_choices(frame, right);
        frame.render_widget(Paragraph::new(self.status.clone()), status);
        // Only the keys the selected mode uses.
        let choice = self.selected_choice();
        let mut keys = vec![("↑↓", "choose")];
        if choice.as_ref().is_some_and(LedChoice::uses_colour) {
            keys.push(("←→", "colour"));
        }
        if choice.as_ref().is_some_and(LedChoice::picks_number) {
            keys.push(("←→", "mode ±1"));
            keys.push(("[ ]", "±10"));
        }
        if choice.as_ref().is_some_and(LedChoice::uses_layer) {
            keys.push(("[ ]", "layer"));
        }
        keys.extend([("Enter", "apply"), ("Tab", "keyboards/modes"), ("Esc", "home")]);
        frame.render_widget(help_line(&keys), footer);
    }

    fn draw_keyboards(&mut self, frame: &mut Frame, area: Rect) {
        let items: Vec<ListItem> = self
            .devices
            .iter()
            .map(|d| {
                let model = d.models.first().map_or("?", |m| m.model.as_str()).to_string();
                ListItem::new(Text::from(vec![
                    Line::from(vec![
                        Span::raw(format!("{}:{} ", d.vendor_id.trim_start_matches("0x"), d.product_id.trim_start_matches("0x"))).bold(),
                        Span::raw(model).fg(ACCENT),
                    ]),
                    Line::from(format!("  port {} · addr {}:{}", d.port_path.as_deref().unwrap_or("-"), d.bus, d.address)).dark_gray(),
                ]))
            })
            .collect();
        let border = if self.focus == Focus::Keyboards { Style::new().fg(ACCENT) } else { Style::new() };
        let list = List::new(items)
            .block(Block::bordered().title(" Keyboards ").border_style(border))
            .highlight_style(Style::new().fg(ACCENT).reversed())
            .highlight_symbol("▶ ");
        frame.render_stateful_widget(list, area, &mut self.device_list);
    }

    fn draw_choices(&mut self, frame: &mut Frame, area: Rect) {
        let border = if self.focus == Focus::Choices { Style::new().fg(ACCENT) } else { Style::new() };
        let choices = self.choices();
        if choices.is_empty() {
            let text = match self.model() {
                Some(model) => format!(
                    "The tool knows no LED control for {model} keyboards yet.\n\nIts LED cannot be changed from here: it keeps what the firmware does at power-up."
                ),
                None => "No keyboard selected.".to_string(),
            };
            frame.render_widget(Paragraph::new(text).block(Block::bordered().title(" Modes ").border_style(border)).wrap(Wrap { trim: false }), area);
            return;
        }

        let [list_area, detail_area] = Layout::vertical([Constraint::Min(0), Constraint::Length(6)]).areas(area);
        let items: Vec<ListItem> = choices
            .iter()
            .map(|c| ListItem::new(Text::from(vec![Line::from(c.label).bold(), Line::from(format!("  {}", c.help)).dark_gray()])))
            .collect();
        let list = List::new(items)
            .block(Block::bordered().title(" Modes ").border_style(border))
            .highlight_style(Style::new().fg(ACCENT).reversed())
            .highlight_symbol("▶ ");
        frame.render_stateful_widget(list, list_area, &mut self.choice_list);

        // What Enter will send.
        let mut lines = vec![];
        if let Some(choice) = self.selected_choice() {
            let mut spans = vec![Span::raw("Will apply: ").dark_gray(), Span::raw(choice.label).bold()];
            if choice.uses_colour() {
                let (name, colour) = COLORS[self.colour];
                spans.push(Span::raw("  colour ").dark_gray());
                spans.push(Span::raw(" ● ").fg(colour));
                spans.push(Span::raw(name).bold());
                spans.push(Span::raw("  (←→)").dark_gray());
            }
            if choice.uses_layer() {
                spans.push(Span::raw(format!("  layer {} (on [ ])", self.layer)).dark_gray());
            }
            if choice.picks_number() {
                spans.push(Span::raw(format!("  {}", self.number)).bold().fg(ACCENT));
                spans.push(Span::raw("  (←→ ±1, [ ] ±10)").dark_gray());
            }
            lines.push(Line::from(spans));
            lines.push(Line::from(format!("Command: led {}", choice.args(COLORS[self.colour].0, self.layer, self.number).join(" "))).dark_gray());
            if choice.uses_layer() {
                lines.push(Line::from("Each of the 3 layers keeps its own LED mode.").dark_gray());
            }
        }
        frame.render_widget(Paragraph::new(lines).block(Block::bordered().title(" Enter applies ")).wrap(Wrap { trim: false }), detail_area);
    }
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

    fn device(model: &str, vid: &str, pid: &str) -> ListedDevice {
        ListedDevice {
            bus: 1,
            address: 4,
            port_path: Some("1-1.4".into()),
            vendor_id: vid.into(),
            product_id: pid.into(),
            models: vec![ListedModel { model: model.into(), endpoint: "0x02".into(), interface: Some(1) }],
            manufacturer: None,
            product: None,
            serial_number: None,
            open_error: None,
            interfaces: vec![],
        }
    }

    fn screen(page: &mut LedPage) -> String {
        let mut terminal = Terminal::new(TestBackend::new(130, 36)).unwrap();
        terminal.draw(|frame| page.draw(frame)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..buffer.area.height)
            .map(|y| (0..buffer.area.width).map(|x| buffer[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn builds_the_led_arguments_the_cli_takes() {
        let k884x = choices(KeyboardModel::Ch57x_1);
        assert_eq!(k884x[0].args("red", 1, 6), ["0", "off"]);
        assert_eq!(k884x[1].args("white", 2, 6), ["1", "backlight", "white"]);
        assert_eq!(k884x[2].args("blue", 3, 6), ["2", "press", "blue"]);
        let k8890 = choices(KeyboardModel::Ch57x_2);
        assert_eq!(k8890[1].args("red", 1, 6), ["1"]);
        assert!(choices(KeyboardModel::Ch57x_3).is_empty());
    }

    #[test]
    fn explains_each_mode_of_the_selected_keyboard() {
        let mut page = LedPage::with_devices(DevelOptions::default(), vec![device("ch57x-2", "0x1189", "0x8890")]);
        let text = screen(&mut page);
        assert!(text.contains("Reacts to keys"), "{text}");
        assert!(text.contains("Rainbow chaser"), "{text}");
        page.handle_key(key(KeyCode::Down));
        assert!(screen(&mut page).contains("Command: led 1"));
    }

    #[test]
    fn any_mode_number_sends_every_value_from_0_to_255() {
        let mut page = LedPage::with_devices(DevelOptions::default(), vec![device("ch57x-2", "0x1189", "0x8890")]);
        let last = page.choices().len() - 1;
        page.choice_list.select(Some(last));
        assert!(screen(&mut page).contains("Command: led 0"));
        page.handle_key(key(KeyCode::Char(']')));
        page.handle_key(key(KeyCode::Right));
        assert!(screen(&mut page).contains("Command: led 11"));
        // Red if the value stops at 0 instead of reaching the top values (200, 255…).
        for _ in 0..12 {
            page.handle_key(key(KeyCode::Left));
        }
        assert!(screen(&mut page).contains("Command: led 255"), "{}", screen(&mut page));
        // ←→ change the number here, not the colour, which 8890 modes do not have.
        assert_eq!(page.colour, 0);
        // Red if a sent mode does not move the search on: Enter alone walks 255, 0, 1…
        page.status = page.searched((1, 4));
        let text = screen(&mut page);
        assert!(text.contains("Mode 255 sent") && text.contains("Enter tries mode 0") && text.contains("Command: led 0"), "{text}");
    }

    #[test]
    fn colour_and_layer_change_the_command() {
        let mut page = LedPage::with_devices(DevelOptions::default(), vec![device("ch57x-1", "0x1189", "0x8840")]);
        page.handle_key(key(KeyCode::Down)); // Backlight
        page.handle_key(key(KeyCode::Left)); // red -> white (backlight allows it)
        page.handle_key(key(KeyCode::Char(']')));
        assert!(screen(&mut page).contains("Command: led 1 backlight white"), "{}", screen(&mut page));
        page.handle_key(key(KeyCode::Down)); // Light on press: no white
        assert!(screen(&mut page).contains("Command: led 1 press red"), "{}", screen(&mut page));
    }

    #[test]
    fn says_when_a_model_has_no_led_control() {
        let mut page = LedPage::with_devices(DevelOptions::default(), vec![device("ch57x-3", "0x514c", "0x8850")]);
        assert!(screen(&mut page).contains("knows no LED control for ch57x-3"));
        assert_eq!(page.handle_key(key(KeyCode::Esc)), Outcome::Back);
    }
}
