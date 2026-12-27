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

/// Leaves the screen, runs each upload as `sudo <this tool> --address … upload <file>` in
/// the terminal (sudo asks for the password there), and the `led` commands of the file the
/// same way, then comes back to the screen.
fn run_with_sudo(terminal: &mut DefaultTerminal, jobs: Vec<system::SudoJob>) -> Result<Vec<(system::SudoJob, Result<(), String>)>> {
    ratatui::restore();
    println!("\nThese uploads need sudo. sudo asks for your password (nothing shows as you type).\n");
    let exe = std::env::current_exe()?;
    let mut outcomes = vec![];
    for job in jobs {
        let address = format!("{}:{}", job.address.0, job.address.1);
        println!("→ {} at {address}", job.name);
        // The upload, then the LED commands of the file: the first failure stops this keyboard.
        let sudo = |args: &[String], what: &str| match std::process::Command::new("sudo").arg(&exe).args(args).status() {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => Err(format!("{what} ended with {status}")),
            Err(err) => Err(format!("could not run sudo: {err}")),
        };
        println!("  sending the keys…");
        let mut outcome = sudo(&job.upload_command(), "sudo upload");
        if outcome.is_ok() {
            println!("  ✓ keys sent");
        }
        if outcome.is_ok() {
            // A ch57x-1 restarts after the upload and after each LED command: it is found
            // again by its port before every command.
            let mut now = job.address;
            for index in 0..job.led_commands(now).len() {
                println!("  looking at the USB ports until the keyboard is back (it may restart)…");
                let before = now;
                now = system::address_after_upload(job.port.as_deref(), before);
                println!("  ✓ keyboard list refreshed: at {}:{} (was {}:{})", now.0, now.1, before.0, before.1);
                let (args, what) = job.led_commands(now).swap_remove(index);
                println!("  sending led {}…", args[args.iter().position(|a| a == "led").map_or(0, |i| i + 1)..].join(" "));
                outcome = sudo(&args, &what);
                if outcome.is_err() {
                    break;
                }
            }
        }
        outcomes.push((job, outcome));
    }
    *terminal = ratatui::init();
    ratatui::crossterm::execute!(std::io::stdout(), ratatui::crossterm::terminal::Clear(ratatui::crossterm::terminal::ClearType::All))?;
    Ok(outcomes)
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

/// "Program a system": the system files found, then "Enter a path…" last.
struct SystemPicker {
    files: Vec<PathBuf>,
    list: ListState,
}

impl SystemPicker {
    fn new(files: Vec<PathBuf>, last: Option<&Path>) -> Self {
        let selected = last.and_then(|last| files.iter().position(|f| f == last)).unwrap_or(0);
        Self { files, list: ListState::default().with_selected(Some(selected)) }
    }

    /// The file under the cursor; `None` on "Enter a path…".
    fn selected(&self) -> Option<&PathBuf> {
        self.list.selected().and_then(|i| self.files.get(i))
    }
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
    picker: Option<SystemPicker>,
    /// Where the tool's own example system files are (`example-system.yaml`, `samples/`).
    examples: PathBuf,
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
            picker: None,
            examples: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
            page: Page::Home,
            quit: false,
            restart: false,
        }
    }

    fn run(&mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        while !self.quit {
            terminal.draw(|frame| self.draw(frame))?;
            // A page that watches the USB ports is woken without a key press.
            if matches!(&self.page, Page::System(page) if page.wants_tick()) && !event::poll(std::time::Duration::from_millis(800))? {
                if let Page::System(page) = &mut self.page {
                    page.tick();
                }
                continue;
            }
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    self.handle_key(key);
                    if let Page::System(page) = &mut self.page
                        && let Some(jobs) = page.take_sudo_request()
                    {
                        let outcomes = run_with_sudo(terminal, jobs)?;
                        page.sudo_finished(outcomes);
                    }
                }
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
        if self.picker.is_some() {
            self.handle_picker_key(key);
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

    fn handle_picker_key(&mut self, key: KeyEvent) {
        let Some(picker) = &mut self.picker else { return };
        let count = picker.files.len() + 1;
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.picker = None,
            KeyCode::Up | KeyCode::Char('k') => picker.list.select_previous(),
            KeyCode::Down | KeyCode::Char('j') => picker.list.select_next(),
            KeyCode::Char('p') => picker.list.select(Some(count - 1)),
            KeyCode::Char(c @ '1'..='9') if (c as usize - '1' as usize) < count => {
                picker.list.select(Some(c as usize - '1' as usize));
                self.open_picked();
            }
            KeyCode::Enter => self.open_picked(),
            _ => {}
        }
    }

    /// Opens the file under the picker's cursor, or asks for a path on the last line.
    fn open_picked(&mut self) {
        let Some(picker) = self.picker.take() else { return };
        match picker.selected() {
            Some(path) => self.open_system(path.clone()),
            None => {
                self.ask(
                    PromptAction::System,
                    "Program a system",
                    format!("Path of the system file (a `keyboards:` list). Relative paths start from {}.", self.dir.display()),
                );
                let last = std::fs::read_to_string(system::last_path_file(&self.dir)).unwrap_or_default();
                if let Some(prompt) = &mut self.prompt {
                    prompt.input = last.trim().to_string();
                }
            }
        }
    }

    fn open_system(&mut self, path: PathBuf) {
        self.page = Page::System(Box::new(system::SystemPage::new(self.devel.clone(), self.dir.clone(), path)));
    }

    /// Lists the system files of `dir`, then the tool's examples, the last opened first selected.
    fn pick_system(&mut self, dir: &Path) {
        let mut files = system_files(dir);
        if dir == self.dir.as_path() {
            files.extend(system_files(&self.examples));
            files.extend(system_files(&self.examples.join("samples")));
        }
        let last = std::fs::read_to_string(system::last_path_file(&self.dir)).ok().map(|t| PathBuf::from(t.trim()));
        self.picker = Some(SystemPicker::new(files, last.as_deref()));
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
                let dir = self.dir.clone();
                self.pick_system(&dir);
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
            // A folder: pick one of its system files rather than fail to read it.
            if path.is_dir() { self.pick_system(&path) } else { self.open_system(path) }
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
        let model = crate::upload(&devel, config)?.model;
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
        if let Some(picker) = &mut self.picker {
            draw_picker(frame, picker);
        }
    }
}

fn draw_picker(frame: &mut Frame, picker: &mut SystemPicker) {
    let mut items: Vec<ListItem> = picker
        .files
        .iter()
        .enumerate()
        .map(|(i, path)| {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let place = path.parent().map(|p| p.display().to_string()).unwrap_or_default();
            ListItem::new(Line::from(vec![
                Span::raw(if i < 9 { format!("{} ", i + 1) } else { "  ".to_string() }).dark_gray(),
                Span::raw(format!("{name:<24}")).bold(),
                Span::raw(format!(" {place}")).dark_gray(),
            ]))
        })
        .collect();
    let n = picker.files.len();
    items.push(ListItem::new(Line::from(vec![
        Span::raw(if n < 9 { format!("{} ", n + 1) } else { "  ".to_string() }).dark_gray(),
        Span::raw("Enter a path…").italic(),
    ])));
    let height = items.len() as u16 + 4;
    let area = centered(frame.area(), 100, height);
    frame.render_widget(Clear, area);
    let [list_area, help_area] = Layout::vertical([Constraint::Min(0), Constraint::Length(1)])
        .areas(Rect { x: area.x + 1, y: area.y + 1, width: area.width.saturating_sub(2), height: area.height.saturating_sub(2) });
    frame.render_widget(Block::bordered().title(" Program a system: pick a file ").border_style(Style::new().fg(ACCENT)), area);
    let list = List::new(items).highlight_style(Style::new().fg(ACCENT).reversed()).highlight_symbol("▶ ");
    frame.render_stateful_widget(list, list_area, &mut picker.list);
    frame.render_widget(help_line(&[("↑↓", "select"), ("Enter", "open"), ("1-9", "open directly"), ("p", "path"), ("Esc", "cancel")]), help_area);
}

fn load_config_file(path: &Path) -> Result<Config> {
    let file = std::fs::File::open(path).map_err(|e| anyhow!("open {}: {e}", path.display()))?;
    Ok(serde_yaml::from_reader(std::io::BufReader::new(file))?)
}

fn parse_address(text: &str) -> Result<(u8, u8)> {
    crate::parse::from_str(crate::parse::address, text).map_err(|e| anyhow!("bad address {text:?}, expected <bus>:<address>: {e:?}"))
}

/// The YAML files of `dir` that hold a `keyboards:` list, sorted by name.
fn system_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "yaml" || x == "yml"))
        .filter(|p| std::fs::read_to_string(p).is_ok_and(|t| t.lines().any(|l| l.starts_with("keyboards:"))))
        .collect();
    files.sort();
    files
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
    fn program_a_system_lists_the_files_then_a_path_line() {
        let base = std::env::temp_dir().join(format!("ch57x-tui-picker-{}", std::process::id()));
        let (dir, examples) = (base.join("mine"), base.join("tool"));
        std::fs::create_dir_all(examples.join("samples")).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let system = "keyboards: []\n";
        std::fs::write(dir.join("club.yaml"), system).unwrap();
        std::fs::write(dir.join("pad.yaml"), "model: ch57x-2\n").unwrap();
        std::fs::write(examples.join("example-system.yaml"), system).unwrap();
        std::fs::write(examples.join("samples/mythic-keys.yaml"), system).unwrap();

        let mut app = App::new(DevelOptions::default(), dir.clone());
        app.examples = examples.clone();
        app.handle_key(key(KeyCode::Char('7')));
        let text = screen(&mut app);
        // Red if the picker lists a mapping file, or leaves out the tool's examples.
        assert!(text.contains("club.yaml") && text.contains("example-system.yaml") && text.contains("mythic-keys.yaml"), "{text}");
        assert!(!text.contains("pad.yaml") && text.contains("Enter a path"), "{text}");
        // 3 opens the third file directly.
        app.handle_key(key(KeyCode::Char('3')));
        assert!(matches!(app.page, Page::System(_)), "a digit opens its file");
        assert!(app.picker.is_none());

        // The last line asks for a path; a folder there lists its system files.
        app.page = Page::Home;
        app.handle_key(key(KeyCode::Char('7')));
        app.handle_key(key(KeyCode::Char('p')));
        app.handle_key(key(KeyCode::Enter));
        assert!(app.prompt.is_some(), "the last line asks for a path");
        let other = base.join("other");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("shop.yaml"), system).unwrap();
        app.prompt.as_mut().unwrap().input = other.display().to_string();
        app.handle_key(key(KeyCode::Enter));
        let picker = app.picker.as_ref().expect("a folder opens the picker, not the page");
        // Red if the page tries to read the folder as a file (the old "Is a directory" error).
        assert_eq!(picker.files, vec![other.join("shop.yaml")]);

        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn quits_on_q() {
        let mut app = App::new(DevelOptions::default(), PathBuf::from("."));
        app.handle_key(key(KeyCode::Char('q')));
        assert!(app.quit && !app.restart);
    }
}
