//! `tui` command: a small terminal interface over the other commands.
//!
//! Home page: every command, run in place, output on the right.
//! Editor page: the mapping of each detected keyboard, edited cell by cell,
//! saved and uploaded to that keyboard.
//! System page: one file for several keyboards, all uploaded at once.

mod editor;
mod keytest;
mod layout;
mod led;
mod mapping;
mod system;

use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Clear, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::{DefaultTerminal, Frame};

use crate::config::Config;
use crate::options::{DevelOptions, TuiCommand};

pub fn run(devel: &DevelOptions, command: &TuiCommand) -> Result<()> {
    let mut app = App::new(devel.clone(), command.dir.clone());
    let mut terminal = ratatui::init();
    // A terminal that keeps the previous screen (e.g. after `r` restart) would show
    // through the blank cells of the first frame. Not `terminal.clear()`: it asks the
    // terminal for the cursor position and fails where nothing answers.
    let result = ratatui::crossterm::execute!(
        std::io::stdout(),
        ratatui::crossterm::terminal::Clear(ratatui::crossterm::terminal::ClearType::All)
    )
    .map_err(Into::into)
    .and_then(|()| app.run(&mut terminal));
    ratatui::restore();
    result?;
    if app.restart {
        restart()?;
    }
    Ok(())
}

/// Starts the binary again with the same arguments, so a fresh `cargo build` is picked
/// up without leaving the terminal.
fn restart() -> Result<()> {
    let exe = std::env::current_exe()?;
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        let err = std::process::Command::new(&exe).args(&args).exec();
        Err(anyhow!("restart {}: {err}", exe.display()))
    }
    #[cfg(not(unix))]
    {
        let status = std::process::Command::new(&exe).args(&args).status()?;
        std::process::exit(status.code().unwrap_or(0));
    }
}

const MENU: &[(&str, &str)] = &[
    ("List keyboards", "Keyboards, model, USB address, hubs"),
    ("Edit keyboard configs", "Edit, save, upload each keyboard's mapping"),
    ("Show keys", "Key, modifier, media and mouse names"),
    ("Validate a config file", "Check a mapping file, no keyboard needed"),
    ("Upload a config file", "Write a mapping file to a keyboard"),
    ("LED mode", "Pick a keyboard and an explained LED mode"),
    ("Program a system", "One file for several keyboards, upload them all"),
    ("Quit", "Leave the interface"),
];

const ACCENT: Color = Color::Cyan;

#[derive(Clone, Copy)]
enum PromptAction {
    Validate,
    Upload,
    System,
}

struct Prompt {
    action: PromptAction,
    title: &'static str,
    hint: String,
    input: String,
}

enum Page {
    Home,
    Editor(Box<editor::Editor>),
    Led(Box<led::LedPage>),
    System(Box<system::SystemPage>),
}

/// Result of "List keyboards". Simple view: keyboards, then hubs below, on one page.
/// Advanced view: two tabs, keyboards and hubs, since each takes a lot of room.
struct Scan {
    devices: Vec<crate::list::ListedDevice>,
    hubs: Vec<crate::hubs::ListedHub>,
    /// 0 = keyboards, 1 = hubs.
    tab: usize,
    advanced: bool,
}

impl Scan {
    fn text(&self) -> String {
        if !self.advanced {
            let mut out = crate::list::keyboards_text(&self.devices, false);
            out += "\n── USB hubs ──\n\n";
            out += &crate::hubs::hubs_text(&self.hubs, false);
            return out;
        }
        match self.tab {
            0 => crate::list::keyboards_text(&self.devices, self.advanced),
            _ => crate::hubs::hubs_text(&self.hubs, self.advanced),
        }
    }
}

pub(crate) struct App {
    devel: DevelOptions,
    dir: PathBuf,
    menu: ListState,
    output_title: String,
    output: String,
    scroll: u16,
    scan: Option<Scan>,
    prompt: Option<Prompt>,
    page: Page,
    quit: bool,
    restart: bool,
}

impl App {
    pub(crate) fn new(devel: DevelOptions, dir: PathBuf) -> Self {
        Self {
            devel,
            dir,
            menu: ListState::default().with_selected(Some(0)),
            output_title: "Output".to_string(),
            output: "Pick a command with ↑ ↓ and press Enter.".to_string(),
            scroll: 0,
            scan: None,
            prompt: None,
            page: Page::Home,
            quit: false,
            restart: false,
        }
    }

    fn run(&mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        while !self.quit {
            terminal.draw(|frame| self.draw(frame))?;
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => self.handle_key(key),
                Event::Mouse(mouse) => {
                    if let Page::Editor(editor) = &mut self.page {
                        editor.handle_mouse(mouse);
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub(crate) fn handle_key(&mut self, key: KeyEvent) {
        // While testing a pad, ctrl-c is a key under test, not "quit".
        let testing = matches!(&self.page, Page::Editor(editor) if editor.is_testing());
        if !testing && key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.quit = true;
            return;
        }

        match &mut self.page {
            Page::Editor(editor) => {
                if editor.handle_key(key) == editor::Outcome::Back {
                    self.page = Page::Home;
                }
                return;
            }
            Page::Led(page) => {
                if page.handle_key(key) == editor::Outcome::Back {
                    self.page = Page::Home;
                }
                return;
            }
            Page::System(page) => {
                if page.handle_key(key) == editor::Outcome::Back {
                    self.page = Page::Home;
                }
                return;
            }
            Page::Home => {}
        }

        if self.prompt.is_some() {
            self.handle_prompt_key(key);
            return;
        }

        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => self.quit = true,
            KeyCode::Char('r') => {
                self.restart = true;
                self.quit = true;
            }
            KeyCode::Left | KeyCode::Right | KeyCode::Tab | KeyCode::BackTab
                if self.scan.as_ref().is_some_and(|s| s.advanced) =>
            {
                let scan = self.scan.as_mut().unwrap();
                scan.tab = 1 - scan.tab;
                self.scroll = 0;
            }
            KeyCode::Char('a') if self.scan.is_some() => {
                let scan = self.scan.as_mut().unwrap();
                scan.advanced = !scan.advanced;
                self.scroll = 0;
            }
            KeyCode::Up | KeyCode::Char('k') => self.menu.select_previous(),
            KeyCode::Down | KeyCode::Char('j') => self.menu.select_next(),
            KeyCode::PageUp => self.scroll = self.scroll.saturating_sub(10),
            KeyCode::PageDown => self.scroll = self.scroll.saturating_add(10),
            KeyCode::Enter => self.run_selected(),
            KeyCode::Char(c @ '1'..='9') => {
                let index = c as usize - '1' as usize;
                if index < MENU.len() {
                    self.menu.select(Some(index));
                    self.run_selected();
                }
            }
            _ => {}
        }
    }

    fn handle_prompt_key(&mut self, key: KeyEvent) {
        let Some(prompt) = &mut self.prompt else { return };
        match key.code {
            KeyCode::Esc => self.prompt = None,
            KeyCode::Enter => {
                let prompt = self.prompt.take().unwrap();
                self.run_prompt(prompt.action, prompt.input.trim());
            }
            KeyCode::Backspace => {
                prompt.input.pop();
            }
            KeyCode::Char(c) => prompt.input.push(c),
            _ => {}
        }
    }

    fn run_selected(&mut self) {
        let Some(index) = self.menu.selected() else { return };
        let index = index.min(MENU.len() - 1);
        match index {
            0 => {
                match crate::list::list_devices(false).and_then(|d| Ok((d, crate::hubs::list_hubs()?))) {
                    Ok((devices, hubs)) => {
                        // Keep the tab and view picked last time.
                        let (tab, advanced) = self.scan.as_ref().map_or((0, false), |s| (s.tab, s.advanced));
                        self.scan = Some(Scan { devices, hubs, tab, advanced });
                        self.scroll = 0;
                    }
                    Err(err) => self.show("Keyboards", format!("Error: {err:#}")),
                }
            }
            1 => self.page = Page::Editor(Box::new(editor::Editor::new(self.devel.clone(), self.dir.clone()))),
            2 => self.show("Key names", crate::show_keys_text()),
            3 => self.ask(PromptAction::Validate, "Validate a config file", format!("Path of the mapping file. {}", yaml_files_hint(&self.dir))),
            4 => self.ask(
                PromptAction::Upload,
                "Upload a config file",
                format!("Path of the mapping file, then optionally <bus>:<address> (see List keyboards). {}", yaml_files_hint(&self.dir)),
            ),
            5 => self.page = Page::Led(Box::new(led::LedPage::new(self.devel.clone()))),
            6 => {
                let last = std::fs::read_to_string(system::last_path_file(&self.dir)).unwrap_or_default();
                self.ask(
                    PromptAction::System,
                    "Program a system",
                    format!("Path of the system file (a `keyboards:` list, see example-system.yaml). {}", system_files_hint(&self.dir)),
                );
                if let Some(prompt) = &mut self.prompt {
                    prompt.input = last.trim().to_string();
                }
            }
            _ => self.quit = true,
        }
    }

    fn ask(&mut self, action: PromptAction, title: &'static str, hint: String) {
        self.prompt = Some(Prompt { action, title, hint, input: String::new() });
    }

    fn show(&mut self, title: &str, text: String) {
        self.scan = None;
        self.output_title = title.to_string();
        self.output = text;
        self.scroll = 0;
    }

    fn run_prompt(&mut self, action: PromptAction, input: &str) {
        if let PromptAction::System = action {
            let path = self.resolve(input);
            self.page = Page::System(Box::new(system::SystemPage::new(self.devel.clone(), self.dir.clone(), path)));
            return;
        }
        let result = match action {
            PromptAction::Validate => {
                let path = self.resolve(input);
                load_config_file(&path)
                    .and_then(|config| config.render().map(|_| ()))
                    .map(|()| format!("{}: config is valid 👌", path.display()))
            }
            PromptAction::Upload => self.upload_from_prompt(input),
            PromptAction::System => unreachable!("opens its page above"),
        };
        let title = match action {
            PromptAction::Validate => "Validate",
            PromptAction::Upload => "Upload",
            PromptAction::System => "System",
        };
        self.show(title, result.unwrap_or_else(|err| format!("Error: {err:#}")));
    }

    fn upload_from_prompt(&self, input: &str) -> Result<String> {
        let mut parts = input.split_whitespace();
        let path = self.resolve(parts.next().ok_or_else(|| anyhow!("give the path of a mapping file"))?);
        let mut devel = self.devel.clone();
        if let Some(address) = parts.next() {
            devel.address = Some(parse_address(address)?);
        }
        let config = load_config_file(&path)?;
        let model = crate::upload(&devel, config)?;
        Ok(format!("{} uploaded to the {model} keyboard 🎉", path.display()))
    }

    fn resolve(&self, input: &str) -> PathBuf {
        let path = Path::new(input);
        if path.is_absolute() || path.exists() { path.to_path_buf() } else { self.dir.join(path) }
    }

    pub(crate) fn draw(&mut self, frame: &mut Frame) {
        match &mut self.page {
            Page::Editor(editor) => return editor.draw(frame),
            Page::Led(page) => return page.draw(frame),
            Page::System(page) => return page.draw(frame),
            Page::Home => {}
        }

        let [header, body, footer] =
            Layout::vertical([Constraint::Length(1), Constraint::Min(0), Constraint::Length(1)]).areas(frame.area());
        frame.render_widget(title_line("ch57x-keyboard-tool", "macro keyboard programmer"), header);

        let [left, right] = Layout::horizontal([Constraint::Length(48), Constraint::Min(0)]).areas(body);
        let items: Vec<ListItem> = MENU
            .iter()
            .enumerate()
            .map(|(i, (name, description))| {
                ListItem::new(Text::from(vec![
                    Line::from(vec![Span::raw(format!("{} ", i + 1)).dark_gray(), Span::raw(*name).bold()]),
                    Line::from(format!("  {description}")).dark_gray(),
                ]))
            })
            .collect();
        let menu = List::new(items)
            .block(Block::bordered().title(" Commands "))
            .highlight_style(Style::new().fg(ACCENT).reversed())
            .highlight_symbol("▶ ");
        frame.render_stateful_widget(menu, left, &mut self.menu);

        let (title, text) = match &self.scan {
            Some(scan) => {
                let tab = |i: usize, name: String| {
                    let span = Span::raw(format!(" {name} "));
                    if scan.tab == i { span.fg(Color::Black).bg(ACCENT).bold() } else { span.dark_gray() }
                };
                let title = if scan.advanced {
                    Line::from(vec![
                        Span::raw(" "),
                        tab(0, format!("Keyboards ({})", scan.devices.len())),
                        Span::raw(" "),
                        tab(1, format!("Hubs ({})", scan.hubs.len())),
                        Span::raw("  advanced view ").dark_gray(),
                    ])
                } else {
                    Line::from(vec![
                        Span::raw(format!(" Keyboards ({}) · Hubs ({}) ", scan.devices.len(), scan.hubs.len())),
                        Span::raw(" simple view ").dark_gray(),
                    ])
                };
                (title, scan.text())
            }
            None => (Line::from(format!(" {} ", self.output_title)), self.output.clone()),
        };
        let output = Paragraph::new(text)
            .block(Block::bordered().title(title))
            .wrap(Wrap { trim: false })
            .scroll((self.scroll, 0));
        frame.render_widget(output, right);

        let keys: &[(&str, &str)] = if self.scan.as_ref().is_some_and(|s| s.advanced) {
            &[("↑↓", "select"), ("Enter", "run"), ("←→", "keyboards/hubs"), ("a", "simple view"), ("PgUp/PgDn", "scroll"), ("q", "quit"), ("r", "restart")]
        } else if self.scan.is_some() {
            &[("↑↓", "select"), ("Enter", "run"), ("a", "advanced view"), ("PgUp/PgDn", "scroll"), ("q", "quit"), ("r", "restart")]
        } else {
            &[("↑↓", "select"), ("Enter", "run"), ("1-8", "run directly"), ("PgUp/PgDn", "scroll"), ("q", "quit"), ("r", "restart")]
        };
        frame.render_widget(help_line(keys), footer);

        if let Some(prompt) = &self.prompt {
            draw_prompt(frame, prompt.title, &prompt.hint, &prompt.input, Feedback::None);
        }
    }
}

fn load_config_file(path: &Path) -> Result<Config> {
    let file = std::fs::File::open(path).map_err(|e| anyhow!("open {}: {e}", path.display()))?;
    Ok(serde_yaml::from_reader(std::io::BufReader::new(file))?)
}

fn parse_address(text: &str) -> Result<(u8, u8)> {
    crate::parse::from_str(crate::parse::address, text).map_err(|e| anyhow!("bad address {text:?}, expected <bus>:<address>: {e:?}"))
}

/// The YAML files of `dir` that hold a `keyboards:` list.
fn system_files_hint(dir: &Path) -> String {
    let mut files: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| std::fs::read_to_string(e.path()).is_ok_and(|t| t.lines().any(|l| l.starts_with("keyboards:"))))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| name.ends_with(".yaml") || name.ends_with(".yml"))
        .collect();
    files.sort();
    if files.is_empty() { format!("No system file in {} yet.", dir.display()) } else { format!("In {}: {}", dir.display(), files.join(", ")) }
}

fn yaml_files_hint(dir: &Path) -> String {
    let mut files: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| name.ends_with(".yaml") || name.ends_with(".yml"))
        .collect();
    files.sort();
    if files.is_empty() { String::new() } else { format!("In {}: {}", dir.display(), files.join(", ")) }
}

pub(crate) fn title_line<'a>(title: &'a str, subtitle: &'a str) -> Line<'a> {
    Line::from(vec![Span::raw(format!(" {title} ")).fg(Color::Black).bg(ACCENT).bold(), Span::raw(format!("  {subtitle}")).dark_gray()])
}

pub(crate) fn help_line<'a>(keys: &[(&'a str, &'a str)]) -> Line<'a> {
    let mut spans = vec![Span::raw(" ")];
    for (i, (key, action)) in keys.iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw("  ·  ").dark_gray());
        }
        spans.push(Span::raw(*key).fg(ACCENT).bold());
        spans.push(Span::raw(format!(" {action}")));
    }
    Line::from(spans)
}

/// What the text typed in a prompt means, shown under the input line.
pub(crate) enum Feedback {
    None,
    Ok(String),
    Error(String),
}

/// A one-line input in a box at the middle of the screen. `hint` may hold several lines.
pub(crate) fn draw_prompt(frame: &mut Frame, title: &str, hint: &str, input: &str, feedback: Feedback) {
    const WIDTH: u16 = 84;
    let inner = (WIDTH - 2) as usize;
    let mut lines: Vec<Line> = hint.lines().map(|l| Line::from(l.to_string())).collect();
    lines.push(Line::default());
    lines.push(Line::from(vec![Span::raw("> ").fg(ACCENT), Span::raw(input.to_string()), Span::raw("█").fg(ACCENT)]));
    lines.push(match feedback {
        Feedback::None => Line::default(),
        Feedback::Ok(text) => Line::from(format!("✓ {text}")).green(),
        Feedback::Error(text) => Line::from(format!("✗ {text}")).red(),
    });
    lines.push(help_line(&[("Enter", "ok"), ("Esc", "cancel")]));
    // Height after wrapping, plus the borders.
    let height = lines.iter().map(|l| l.width().max(1).div_ceil(inner)).sum::<usize>() as u16 + 2;

    let area = centered(frame.area(), WIDTH, height);
    frame.render_widget(Clear, area);
    let paragraph = Paragraph::new(lines)
        .block(Block::bordered().title(format!(" {title} ")).border_style(Style::new().fg(ACCENT)))
        .wrap(Wrap { trim: false });
    frame.render_widget(paragraph, area);
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect { x: area.x + (area.width - width) / 2, y: area.y + (area.height - height) / 2, width, height }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn screen(app: &mut App) -> String {
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..buffer.area.height)
            .map(|y| (0..buffer.area.width).map(|x| buffer[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn home_lists_every_command() {
        let mut app = App::new(DevelOptions::default(), PathBuf::from("."));
        let text = screen(&mut app);
        for (name, _) in MENU {
            assert!(text.contains(name), "missing {name} in:\n{text}");
        }
    }

    #[test]
    fn show_keys_runs_in_place() {
        let mut app = App::new(DevelOptions::default(), PathBuf::from("."));
        app.handle_key(key(KeyCode::Char('3')));
        let text = screen(&mut app);
        assert!(text.contains("Key names"), "{text}");
        assert!(text.contains("Modifiers"), "{text}");
    }

    #[test]
    fn validate_prompt_reports_the_result() {
        let dir = std::env::temp_dir().join(format!("ch57x-tui-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let config = mapping::EditableConfig::new(Some("ch57x-2".into()), 1, 3, 1, 1);
        config.save(&dir.join("pad.yaml")).unwrap();

        let mut app = App::new(DevelOptions::default(), dir.clone());
        app.handle_key(key(KeyCode::Char('4')));
        assert!(screen(&mut app).contains("pad.yaml"), "the prompt lists the files of --dir");
        for c in "pad.yaml".chars() {
            app.handle_key(key(KeyCode::Char(c)));
        }
        app.handle_key(key(KeyCode::Enter));
        assert!(app.output.contains("config is valid"), "{}", app.output);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn r_restarts() {
        let mut app = App::new(DevelOptions::default(), PathBuf::from("."));
        assert!(screen(&mut app).contains("r restart"));
        app.handle_key(key(KeyCode::Char('r')));
        assert!(app.quit && app.restart);
    }

    #[test]
    fn list_shows_hubs_below_in_simple_view_and_in_a_tab_in_advanced() {
        let mut app = App::new(DevelOptions::default(), PathBuf::from("."));
        app.scan = Some(Scan { devices: vec![], hubs: vec![], tab: 0, advanced: false });
        let text = screen(&mut app);
        assert!(text.contains("simple view"), "{text}");
        assert!(text.contains("No ch57x keyboard") && text.contains("No USB hub"), "both on one page: {text}");
        // ←→ do nothing in the simple view: there is no tab.
        app.handle_key(key(KeyCode::Right));
        assert_eq!(app.scan.as_ref().unwrap().tab, 0);
        app.handle_key(key(KeyCode::Char('a')));
        let text = screen(&mut app);
        assert!(text.contains("advanced view") && text.contains("No ch57x keyboard") && !text.contains("No USB hub"), "{text}");
        app.handle_key(key(KeyCode::Right));
        let scan = app.scan.as_ref().unwrap();
        assert_eq!((scan.tab, scan.advanced), (1, true));
        assert!(screen(&mut app).contains("No USB hub"));
        // Another command replaces the list.
        app.handle_key(key(KeyCode::Char('3')));
        assert!(app.scan.is_none());
    }

    #[test]
    fn quits_on_q() {
        let mut app = App::new(DevelOptions::default(), PathBuf::from("."));
        app.handle_key(key(KeyCode::Char('q')));
        assert!(app.quit && !app.restart);
    }
}
