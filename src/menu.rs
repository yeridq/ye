mod mcp;
mod output;
mod view;

use crate::{cli::Cli, storage, workflow};
use butterfly::{FPS, Screen, art};
use clap::{CommandFactory, Parser};
use crossterm::{
    cursor::{Hide, MoveTo, Show},
    event::{
        self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEventKind,
        KeyModifiers,
    },
    execute,
    style::{Color, Print, SetBackgroundColor, SetForegroundColor},
    terminal::{self, Clear, ClearType, DisableLineWrap, EnableLineWrap},
};
use output::Output;
use std::{
    env,
    io::{self, IsTerminal},
    process::Command,
    time::{Duration, Instant},
};

fn setup_requested() -> bool {
    env::args_os()
        .skip(1)
        .eq([std::ffi::OsString::from("setup")])
}

fn mcp_requested() -> bool {
    env::args_os().skip(1).eq([std::ffi::OsString::from("mcp")])
}

pub fn requested() -> bool {
    (env::args_os().len() == 1 || setup_requested() || mcp_requested())
        && io::stdin().is_terminal()
        && io::stdout().is_terminal()
        && (env::var("TERM").as_deref() != Ok("dumb") || env::var_os("WT_SESSION").is_some())
}

struct Entry {
    name: String,
    help: String,
    usage: String,
}

fn commands() -> Vec<Entry> {
    let mut cli = Cli::command();
    cli.build();
    let mut entries = cli
        .get_subcommands_mut()
        .filter(|cmd| !cmd.is_hide_set() && !matches!(cmd.get_name(), "codex" | "help"))
        .map(|cmd| Entry {
            name: cmd.get_name().into(),
            usage: cmd.render_usage().to_string().replace("Usage: ", ""),
            help: cmd.get_about().map(|s| s.to_string()).unwrap_or_default(),
        })
        .collect::<Vec<_>>();
    entries.push(Entry {
        name: "help".into(),
        usage: "ye --help".into(),
        help: "Show Ye help".into(),
    });
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    entries.extend(crate::tools::names().map(|name| {
        Entry {
            name: format!("tool {name}"),
            usage: format!("ye tool {name} [ARG...]"),
            help: crate::tools::list(false, Some(name))
                .map(|report| report.text)
                .unwrap_or_default(),
        }
    }));
    entries
}

const GROUPS: &[&str] = &["all", "git", "files", "checks", "agents", "shell"];

fn switches() -> impl Iterator<Item = &'static str> {
    GROUPS[..1]
        .iter()
        .chain(workflow::PARTS)
        .chain(&GROUPS[1..])
        .copied()
}

fn status(state: &workflow::State, part: &str) -> Option<bool> {
    let members = workflow::members(part).ok()?;
    let count = members.iter().filter(|name| state.enabled(name)).count();
    if count == 0 {
        Some(false)
    } else if count == members.len() {
        Some(true)
    } else {
        None
    }
}

const HOME: &[(&str, &str, &str)] = &[
    ("Commands", "Browse and run Ye commands", "/"),
    ("Switches", "Turn integrations on or off", ""),
    ("Statistics", "View command usage", "stats"),
    ("Doctor", "Check local tools and storage", "doctor"),
    ("Setup", "Configure agent hooks", "setup"),
    ("Settings", "Estimates, statistics and updates", "settings"),
    ("MCP", "Connect coding agents", "mcp"),
];

const MCP_INDEX: usize = 6;
const CONNECTIONS: usize = 4;

#[derive(Default)]
enum UpdateSetting {
    #[default]
    Current,
    Portable,
    ConfirmInstall,
    Installed(std::path::PathBuf),
    Unavailable(String),
}

impl UpdateSetting {
    fn load() -> anyhow::Result<(Self, bool)> {
        if let Some(on) = crate::updates::menu_automatic()? {
            Ok((Self::Current, on))
        } else if let Some((dir, on)) = crate::updates::manage::default_updates()? {
            Ok((Self::Installed(dir), on))
        } else {
            Ok((Self::Portable, false))
        }
    }
}

#[derive(Default)]
struct Settings {
    first_run: bool,
    selected: usize,
    enabled: [bool; 4],
    updates: UpdateSetting,
    read_only: bool,
    project_path: String,
    repository: bool,
}

impl Settings {
    const AUTO_UPDATE: usize = 3;

    fn navigate(&mut self, backwards: bool) {
        let count = self.enabled.len();
        let step = if backwards { count - 1 } else { 1 };
        self.selected = (self.selected + step) % count;
        if self.selected == 1 && !self.enabled[0] {
            self.selected = (self.selected + step) % count;
        }
    }
}

type SwitchData = (crate::impact::Profile, Option<[String; 2]>);

#[derive(Default)]
struct Prompt {
    notice: crate::updates::notice::Notice,
    line: String,
    cursor: usize,
    selection: usize,
    history: Vec<String>,
    index: usize,
    draft: String,
    error: String,
    state: workflow::State,
    hooks: [String; 2],
    setup: Option<usize>,
    recommended: usize,
    switch: usize,
    hovered_switch: Option<&'static str>,
    profile: crate::impact::Profile,
    switch_job: Option<std::thread::JoinHandle<SwitchData>>,
    settings: Option<Settings>,
    mcp: Option<mcp::Panel>,
    home: usize,
    home_pointer: Option<(u16, u16)>,
    home_keyboard: bool,
    in_switches: bool,
    output: Option<Output>,
}

impl Prompt {
    fn hooks(state: &workflow::State) -> [String; 2] {
        ["codex", "claude"].map(|name| {
            if state.enabled(name) {
                workflow::hooks::status(name).unwrap_or_else(|e| e.to_string())
            } else {
                "off".into()
            }
        })
    }

    fn refresh(&mut self) {
        self.refresh_switches(false);
        self.hooks = Self::hooks(&self.state);
    }

    fn refresh_switches(&mut self, hooks: bool) {
        let state = hooks.then(|| self.state.clone());
        self.switch_job = std::thread::Builder::new()
            .spawn(move || {
                (
                    crate::impact::Profile::global(),
                    state.as_ref().map(Self::hooks),
                )
            })
            .ok();
    }

    fn start_setup(&mut self) {
        let current = ["codex", "claude"].map(|a| self.state.enabled(a));
        let detected = crate::mcp::install::CLIENTS.map(|client| {
            use crate::mcp::install::{Status, status};
            matches!(
                status(client),
                Ok(Status::Ready | Status::Installed | Status::Custom)
            )
        });
        let index = |agents| {
            workflow::Preset::ALL
                .iter()
                .position(|p| p.agents() == agents)
                .unwrap_or(0)
        };
        self.recommended = index(detected);
        self.setup = Some(index(current));
        self.error.clear();
    }

    fn reviewing(&self) -> bool {
        self.setup == Some(CONNECTIONS) && self.hooks[0].starts_with("approval pending")
    }

    fn setup_key(&mut self, key: KeyCode, size: (u16, u16)) {
        if key != KeyCode::Esc && !view::setup_fits(size) {
            return;
        }
        let row = self.setup.unwrap();
        self.error.clear();
        if key == KeyCode::Esc || row == CONNECTIONS && key == KeyCode::Enter && !self.reviewing() {
            self.setup = None;
            if key == KeyCode::Enter {
                self.first_run_estimates();
            }
            return;
        }
        if key == KeyCode::F(5) {
            self.refresh();
            return;
        }
        if row == CONNECTIONS {
            if matches!(key, KeyCode::Char('a' | 'A') | KeyCode::Enter)
                && self.hooks[0].starts_with("approval pending")
            {
                if let Err(e) = workflow::hooks::approve_codex() {
                    self.error = format!("{e:#}");
                }
                self.refresh();
            }
            return;
        }
        match key {
            KeyCode::Up => self.setup = Some((row + 3) % 4),
            KeyCode::Down | KeyCode::Tab => self.setup = Some((row + 1) % 4),
            KeyCode::Char(n @ '1'..='4') => self.setup = Some(n as usize - '1' as usize),
            KeyCode::Enter => {
                let result = workflow::setup(&workflow::Preset::ALL[row].agents());
                match result {
                    Ok(state) => {
                        self.state = state;
                        self.refresh();
                        self.setup = Some(CONNECTIONS);
                    }
                    Err(e) => self.error = format!("{e:#}"),
                }
            }
            _ => {}
        }
    }

    fn activate(&mut self, key: KeyCode) {
        let part = switches().nth(self.switch).unwrap();
        let on = match key {
            KeyCode::Left => false,
            KeyCode::Right => true,
            _ => status(&self.state, part) != Some(true),
        };
        match workflow::toggle(part, on) {
            Ok(state) => {
                self.state = state;
                self.error.clear();
                self.refresh();
                if on
                    && matches!(part, "codex" | "agents" | "all")
                    && self.hooks[0].starts_with("approval pending")
                {
                    self.setup = Some(CONNECTIONS);
                }
            }
            Err(e) => self.error = format!("{e:#}"),
        }
    }

    fn open_home_item(&mut self, index: usize) -> Option<Action> {
        self.home = index;
        self.error.clear();
        let command = HOME[index].2;
        self.set(command.into());
        match command {
            "mcp" => {
                self.set(String::new());
                self.in_switches = false;
                self.mcp = Some(mcp::Panel::open());
                None
            }
            "settings" => {
                self.set(String::new());
                self.open_settings();
                None
            }
            "setup" => {
                self.set(String::new());
                self.refresh();
                self.start_setup();
                None
            }
            "/" => None,
            "" => {
                self.in_switches = true;
                if self.switch_job.is_none() {
                    self.refresh_switches(true);
                }
                None
            }
            _ => Some(Action::Run(vec![command.into()])),
        }
    }

    fn open_settings(&mut self) {
        self.error.clear();
        let mut settings = Settings::default();
        if let Ok(root) = storage::project() {
            settings.repository = root.join(".git").exists();
            settings.project_path = storage::project_label(&root);
        }
        if env::var_os("YE_NO_STORE").is_some_and(|v| v == "1") {
            settings.read_only = true;
            self.error = "YE_NO_STORE is active. Collection is off.".into();
        } else {
            match (
                crate::impact::enabled(),
                crate::impact::workspace_enabled(),
                storage::tracking_enabled(),
            ) {
                (Ok(global), Ok(workspace), Ok(tracking)) => {
                    settings.enabled[..3].copy_from_slice(&[global, workspace, tracking]);
                }
                (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => {
                    self.error = format!("Cannot load settings · {e}");
                    settings.read_only = true;
                }
            }
        }
        match UpdateSetting::load() {
            Ok((target, on)) => {
                settings.updates = target;
                settings.enabled[Settings::AUTO_UPDATE] = on;
            }
            Err(e) => settings.updates = UpdateSetting::Unavailable(e.to_string()),
        }
        self.settings = Some(settings);
    }

    fn first_run_estimates(&mut self) {
        if !env::var_os("YE_NO_STORE").is_some_and(|v| v == "1")
            && matches!(crate::impact::preference(), Ok(None))
        {
            self.settings = Some(Settings {
                first_run: true,
                ..Default::default()
            });
        }
    }

    fn settings_key(&mut self, key: KeyCode) {
        let Some(settings) = &mut self.settings else {
            return;
        };
        if matches!(settings.updates, UpdateSetting::ConfirmInstall) {
            match key {
                KeyCode::Esc | KeyCode::Left => settings.updates = UpdateSetting::Portable,
                KeyCode::Char('i' | 'I') if !settings.read_only => {
                    match crate::updates::manage::install_with_updates() {
                        Ok(dir) => {
                            settings.updates = UpdateSetting::Installed(dir);
                            settings.enabled[Settings::AUTO_UPDATE] = true;
                            self.error.clear();
                        }
                        Err(e) => {
                            settings.updates = UpdateSetting::Portable;
                            self.error = format!("{e:#}");
                        }
                    }
                }
                _ => {}
            }
            return;
        }
        if settings.first_run {
            match key {
                KeyCode::Char(' ') => settings.enabled[0] = !settings.enabled[0],
                KeyCode::Left => settings.enabled[0] = false,
                KeyCode::Right => settings.enabled[0] = true,
                KeyCode::Enter | KeyCode::Esc => {
                    let on = key == KeyCode::Enter && settings.enabled[0];
                    if let Err(e) = crate::impact::set_enabled(on)
                        && key != KeyCode::Esc
                    {
                        self.error = format!("Cannot save preference · {e}");
                        return;
                    }
                    self.settings = None;
                    self.error.clear();
                    self.refresh_switches(false);
                }
                _ => {}
            }
            return;
        }
        match key {
            KeyCode::Esc => {
                self.settings = None;
                self.error.clear();
                self.refresh_switches(false);
            }
            KeyCode::Up | KeyCode::Down | KeyCode::Tab => settings.navigate(key == KeyCode::Up),
            KeyCode::Enter | KeyCode::Char(' ') | KeyCode::Left | KeyCode::Right
                if !settings.read_only =>
            {
                let row = settings.selected;
                let on = match key {
                    KeyCode::Left => false,
                    KeyCode::Right => true,
                    _ => !settings.enabled[row],
                };
                let result = if row == 0 {
                    crate::impact::set_enabled(on)
                } else if row == 2 {
                    storage::set_tracking(on)
                } else if row == Settings::AUTO_UPDATE {
                    if settings.enabled[row] == on {
                        return;
                    }
                    match &settings.updates {
                        UpdateSetting::Portable => {
                            self.error.clear();
                            settings.updates = UpdateSetting::ConfirmInstall;
                            return;
                        }
                        UpdateSetting::Current => crate::updates::set_automatic(on, None),
                        UpdateSetting::Installed(dir) => {
                            crate::updates::set_automatic_in(dir, on, None)
                        }
                        _ => return,
                    }
                } else {
                    use crate::cli::Mode;
                    crate::impact::control(if on { Mode::On } else { Mode::Off })
                };
                match result {
                    Ok(()) => {
                        settings.enabled[row] = on;
                        self.error.clear();
                    }
                    Err(e) => self.error = format!("Cannot save settings · {e}"),
                }
            }
            _ => {}
        }
    }

    fn set(&mut self, line: String) {
        self.cursor = line.len();
        self.line = line;
        self.selection = 0;
    }

    fn insert(&mut self, text: &str) {
        self.line.insert_str(self.cursor, text);
        self.cursor += text.len();
        self.selection = 0;
    }

    fn matches<'a>(&self, entries: &'a [Entry]) -> Vec<&'a Entry> {
        if self.line.is_empty()
            || (self.line.contains(char::is_whitespace)
                && !self.line.trim_start_matches('/').starts_with("tool "))
        {
            return vec![];
        }
        let prefix = self.line.trim_start_matches('/').to_ascii_lowercase();
        entries
            .iter()
            .filter(|entry| entry.name.to_ascii_lowercase().starts_with(&prefix))
            .collect()
    }

    fn key(&mut self, key: KeyCode, entries: &[Entry]) {
        self.error.clear();
        let matches = self.matches(entries);
        let prev = self.line[..self.cursor]
            .chars()
            .next_back()
            .map_or(0, char::len_utf8);
        let next = self.line[self.cursor..]
            .chars()
            .next()
            .map_or(0, char::len_utf8);
        match key {
            KeyCode::Char(c) if !c.is_control() => self.insert(c.encode_utf8(&mut [0; 4])),
            KeyCode::Left => self.cursor -= prev,
            KeyCode::Right => self.cursor += next,
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.line.len(),
            KeyCode::Backspace | KeyCode::Delete => {
                let (from, to) = if key == KeyCode::Backspace {
                    (self.cursor - prev, self.cursor)
                } else {
                    (self.cursor, self.cursor + next)
                };
                self.line.replace_range(from..to, "");
                self.cursor = from;
                self.selection = 0;
            }
            KeyCode::Tab if self.line.is_empty() => self.set("/".into()),
            KeyCode::Tab => {
                if let Some(entry) = matches.get(self.selection) {
                    self.set(format!("/{} ", entry.name));
                }
            }
            KeyCode::Up | KeyCode::Down
                if !matches.is_empty() && self.index == self.history.len() =>
            {
                let step = if key == KeyCode::Up {
                    matches.len() - 1
                } else {
                    1
                };
                self.selection = (self.selection + step) % matches.len();
            }
            KeyCode::Up | KeyCode::Down => {
                if self.index == self.history.len() {
                    self.draft = self.line.clone();
                }
                self.index = if key == KeyCode::Up {
                    self.index.saturating_sub(1)
                } else {
                    (self.index + 1).min(self.history.len())
                };
                self.set(self.history.get(self.index).unwrap_or(&self.draft).clone());
            }
            KeyCode::Esc => {
                self.set(String::new());
                self.index = self.history.len();
            }
            _ => {}
        }
    }
}

#[derive(Debug, PartialEq)]
enum Action {
    Run(Vec<String>),
    Quit,
}

fn parse(line: &str) -> Result<Action, String> {
    let line = line.trim();
    let line = line.strip_prefix('/').unwrap_or(line);
    let (name, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    match name {
        "exit" | "quit" => return Ok(Action::Quit),
        "help" => return Ok(Action::Run(vec!["--help".into()])),
        _ => {}
    }
    let line = if name == "ye" { rest } else { line };
    #[cfg(windows)]
    let line = {
        let mut escaped = String::new();
        let mut quote = None;
        for ch in line.chars() {
            match ch {
                '\'' | '"' if quote.is_none() => quote = Some(ch),
                c if Some(c) == quote => quote = None,
                '\\' if quote != Some('\'') => escaped.push('\\'),
                _ => {}
            }
            escaped.push(ch);
        }
        escaped
    };
    let args = shell_words::split(&line).map_err(|_| "Close the open quote first".to_owned())?;
    if args.is_empty() {
        return Err("Type / to browse commands".into());
    }
    if matches!(args[0].as_str(), "chat" | "codex") {
        return Err("Use the agents switch to control integrations".into());
    }
    Ok(Action::Run(args))
}

#[derive(Default)]
struct MouseCapture {
    active: bool,
}

impl MouseCapture {
    fn set(&mut self, capture: bool) -> io::Result<()> {
        if self.active != capture {
            if capture {
                execute!(io::stdout(), event::EnableMouseCapture)?;
            } else {
                execute!(io::stdout(), event::DisableMouseCapture)?;
            }
            self.active = capture;
        }
        Ok(())
    }
}

impl Drop for MouseCapture {
    fn drop(&mut self) {
        let _ = self.set(false);
    }
}

fn tick(time: Duration) -> u64 {
    (time.as_nanos() * FPS as u128 / 1_000_000_000) as u64
}

fn next_frame(time: Duration) -> Duration {
    Duration::from_nanos(((tick(time) + 1) * 1_000_000_000).div_ceil(FPS))
}

fn choose(
    screen: &mut Screen,
    started: Instant,
    data: &[u8],
    entries: &[Entry],
    prompt: &mut Prompt,
    session: Option<&std::path::Path>,
) -> io::Result<Action> {
    let dir = env::current_dir()?.display().to_string();
    let mut size = terminal::size()?;
    let mut aspect = Screen::aspect();
    let mut mouse = MouseCapture::default();
    let mut last_profile = Instant::now();
    let mut animation = view::Animation::new(data);
    let mut redraw = true;
    let mut wake = None;
    let mut queued = 0;
    loop {
        let capture = prompt.mcp.is_some()
            || prompt.settings.is_some()
            || prompt.setup == Some(CONNECTIONS)
            || prompt.setup.is_none() && prompt.line.is_empty() && prompt.output.is_none();
        mouse.set(capture)?;
        if queued == 0 || queued >= 128 || !event::poll(Duration::ZERO)? {
            queued = 0;
            if redraw || wake.is_some_and(|deadline| Instant::now() >= deadline) {
                let switches = capture
                    && prompt.in_switches
                    && prompt.mcp.is_none()
                    && prompt.settings.is_none()
                    && prompt.setup.is_none();
                if prompt
                    .switch_job
                    .as_ref()
                    .is_some_and(|job| job.is_finished())
                {
                    if let Ok((profile, hooks)) = prompt.switch_job.take().unwrap().join() {
                        prompt.profile = profile;
                        if let Some(hooks) = hooks {
                            prompt.hooks = hooks;
                        }
                    }
                    last_profile = Instant::now();
                } else if switches
                    && prompt.switch_job.is_none()
                    && last_profile.elapsed() >= Duration::from_secs(2)
                {
                    prompt.refresh_switches(false);
                    last_profile = Instant::now();
                }
                if let Some(output) = &mut prompt.output {
                    output.update(size);
                }
                prompt.notice.poll();
                let time = started.elapsed();
                let (grid, cells) =
                    view::render(size, aspect, time, &mut animation, &dir, entries, prompt);
                screen.draw(size, &grid, cells)?;
                redraw = false;
                wake = if animation.visible
                    || prompt.switch_job.is_some()
                    || prompt.output.as_ref().is_some_and(Output::running)
                {
                    Some(started + next_frame(time))
                } else if prompt.notice.pending() {
                    Some(Instant::now() + Duration::from_millis(200))
                } else if switches {
                    Some(last_profile + Duration::from_secs(2))
                } else {
                    None
                };
            }
            if let Some(deadline) = wake
                && !event::poll(deadline.saturating_duration_since(Instant::now()))?
            {
                continue;
            }
        }
        let event = event::read()?;
        queued += 1;
        if matches!(event, Event::Key(key) if key.kind == KeyEventKind::Release) {
            continue;
        }
        if matches!(event, Event::FocusGained | Event::FocusLost)
            || matches!(event, Event::Mouse(_) if !mouse.active)
        {
            continue;
        }
        redraw = true;
        if matches!(event, Event::Resize(..) | Event::Paste(_) | Event::Key(_)) {
            prompt.hovered_switch = None;
            prompt.home_pointer = None;
            prompt.home_keyboard = false;
        }
        match event {
            Event::Resize(_, _) => {
                size = terminal::size()?;
                aspect = Screen::aspect();
            }
            Event::Mouse(m) if mouse.active => {
                let click = m.kind == event::MouseEventKind::Down(event::MouseButton::Left);
                if let Some(panel) = &mut prompt.mcp {
                    if click && let Some((row, action)) = view::mcp_at(size, m.column, m.row) {
                        panel.select(row);
                        if action {
                            panel.key(KeyCode::Enter);
                        }
                    }
                    continue;
                }
                if let Some(settings) = &mut prompt.settings {
                    if matches!(settings.updates, UpdateSetting::ConfirmInstall) {
                        continue;
                    }
                    if click && let Some(row) = view::setting_at(size, m.column, m.row, settings) {
                        settings.selected = row;
                        prompt.settings_key(KeyCode::Char(' '));
                    }
                    continue;
                }
                if prompt.setup == Some(CONNECTIONS) {
                    if click && view::setup_action_at(size, prompt.reviewing(), m.column, m.row) {
                        prompt.setup_key(KeyCode::Enter, size);
                    }
                    continue;
                }
                if !prompt.in_switches {
                    prompt.home_pointer = Some((m.column, m.row));
                    prompt.home_keyboard = false;
                    continue;
                }
                let hit = view::switch_at(size, prompt.switch, m.column, m.row);
                if m.kind == event::MouseEventKind::Moved {
                    prompt.hovered_switch = hit.map(|(_, name)| name);
                } else if click && let Some((index, "codex" | "claude")) = hit {
                    prompt.hovered_switch = None;
                    prompt.switch = index;
                    prompt.activate(KeyCode::Enter);
                }
            }
            Event::Paste(text)
                if prompt.mcp.is_none()
                    && prompt.settings.is_none()
                    && prompt.output.is_none()
                    && prompt.setup.is_none() =>
            {
                prompt.insert(&text.replace(char::is_control, " "))
            }
            Event::Key(key) => match key.code {
                KeyCode::Char('c' | 'd') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    return Ok(Action::Quit);
                }
                code if prompt.mcp.is_some() => {
                    if key.kind == KeyEventKind::Press && prompt.mcp.as_mut().unwrap().key(code) {
                        prompt.mcp = None;
                    }
                }
                code if prompt.settings.is_some() => {
                    if key.kind == KeyEventKind::Press {
                        prompt.settings_key(code);
                    }
                }
                _ if prompt.setup.is_some() && key.kind == KeyEventKind::Repeat => {}
                code if prompt.setup.is_some() => prompt.setup_key(code, size),
                code if prompt.output.is_some() => {
                    let output = prompt.output.as_mut().unwrap();
                    match code {
                        KeyCode::Char('a' | 'A') if output.stats && !output.running() => {
                            *output = Output::load_statistics(!output.all, session, false);
                        }
                        KeyCode::Char('h' | 'H') if output.stats && !output.running() => {
                            *output = Output::load_statistics(output.all, session, true);
                        }
                        KeyCode::Char('q') => return Ok(Action::Quit),
                        KeyCode::Esc | KeyCode::Enter | KeyCode::Tab
                            if code == KeyCode::Esc || !output.running() =>
                        {
                            prompt.output = None;
                            prompt.state = workflow::State::load().map_err(io::Error::other)?;
                            prompt.refresh();
                            if code == KeyCode::Tab {
                                prompt.set("/".into());
                            }
                        }
                        _ => output.key(code),
                    }
                }
                KeyCode::F(5) if prompt.line.is_empty() => {
                    prompt.in_switches = true;
                    prompt.refresh_switches(true);
                }
                KeyCode::Esc if prompt.line.is_empty() && prompt.in_switches => {
                    prompt.in_switches = false;
                    prompt.switch_job = None;
                    prompt.error.clear();
                }
                KeyCode::Up | KeyCode::Down if prompt.line.is_empty() && !prompt.in_switches => {
                    let step = if key.code == KeyCode::Up {
                        HOME.len() - 1
                    } else {
                        1
                    };
                    prompt.home_keyboard = true;
                    prompt.home = (prompt.home + step) % HOME.len();
                }
                KeyCode::Enter | KeyCode::Char('1'..='7')
                    if prompt.line.is_empty() && !prompt.in_switches =>
                {
                    let index = match key.code {
                        KeyCode::Char(n) => n as usize - '1' as usize,
                        _ => prompt.home,
                    };
                    if let Some(action) = prompt.open_home_item(index) {
                        return Ok(action);
                    }
                }
                KeyCode::Up | KeyCode::Down if prompt.line.is_empty() => {
                    let count = switches().count();
                    let step = if key.code == KeyCode::Up {
                        count - 1
                    } else {
                        1
                    };
                    prompt.switch = (prompt.switch + step) % count;
                    prompt.error.clear();
                }
                KeyCode::Left | KeyCode::Right | KeyCode::Enter | KeyCode::Char(' ')
                    if prompt.line.is_empty() && prompt.in_switches =>
                {
                    prompt.activate(key.code);
                }
                KeyCode::Esc if prompt.line.is_empty() => return Ok(Action::Quit),
                KeyCode::Char(' ') if prompt.line.is_empty() => {}
                KeyCode::Enter
                    if matches!(prompt.line.trim(), "switches" | "/switches" | "ye switches") =>
                {
                    prompt.open_home_item(1);
                }
                KeyCode::Enter if matches!(prompt.line.trim(), "mcp" | "/mcp" | "ye mcp") => {
                    prompt.open_home_item(MCP_INDEX);
                }
                KeyCode::Enter if matches!(prompt.line.trim(), "setup" | "/setup" | "ye setup") => {
                    prompt.open_home_item(4);
                }
                KeyCode::Enter if !prompt.line.trim().is_empty() => {
                    let matches = prompt.matches(entries);
                    if let Some(entry) = matches.get(prompt.selection)
                        && (prompt.line.starts_with('/') || prompt.selection > 0)
                        && entry.name != prompt.line.trim_start_matches('/')
                    {
                        prompt.key(KeyCode::Tab, entries);
                        continue;
                    }
                    match parse(&prompt.line) {
                        Ok(action) => return Ok(action),
                        Err(msg) => prompt.error = msg,
                    }
                }
                code => prompt.key(code, entries),
            },
            _ => {}
        }
    }
}

fn needs_terminal(args: &[String]) -> bool {
    use crate::cli::Action::*;
    let Ok(cli) = Cli::try_parse_from(std::iter::once("ye").chain(args.iter().map(String::as_str)))
    else {
        return false;
    };
    cli.raw
        || args.iter().any(|arg| arg == "-")
        || match cli.action {
            Native { .. } | Run(_) | Test(_) | Rerun { .. } => true,
            Ops(crate::ops::Ops::Py(_) | crate::ops::Ops::Uv(_)) => true,
            Route(opts) => !opts.plan,
            Batch { file } => file.is_none(),
            Compact { input } => input == "-",
            Filter(opts) => opts.file.as_os_str() == "-",
            Logs(opts) => opts.input == "-",
            Jq { file, .. } => file.as_os_str() == "-",
            Shortcut(argv) => crate::route::git_passthrough(&argv),
            _ => false,
        }
}

fn terminal_command(screen: &mut Screen, mut cmd: Command, prompt: &Prompt) -> io::Result<KeyCode> {
    screen.invalidate();
    let line = &prompt.line;
    let off = status(&prompt.state, "all") == Some(false);
    let color = |rgb: art::Color| {
        let [r, g, b] = if off { view::gray(rgb) } else { rgb };
        Color::Rgb { r, g, b }
    };
    let (pad, _, _) = view::layout(terminal::size()?, false);
    execute!(
        io::stdout(),
        DisableBracketedPaste,
        EnableLineWrap,
        Show,
        SetBackgroundColor(color(art::NIGHT)),
        Clear(ClearType::All),
        MoveTo(pad as u16, 0),
        SetForegroundColor(color(view::ROSE)),
        Print(format!("ye › {line}")),
        SetForegroundColor(color(view::WHITE)),
        MoveTo(0, 2)
    )?;
    terminal::disable_raw_mode()?;
    match cmd.status() {
        Ok(status) if !status.success() => eprintln!("ye: {status}"),
        Err(err) => eprintln!("ye: {err}"),
        _ => {}
    }
    println!("\n\n\n");
    terminal::enable_raw_mode()?;
    let (pad, right, body) = view::layout(terminal::size()?, false);
    execute!(
        io::stdout(),
        EnableBracketedPaste,
        DisableLineWrap,
        Hide,
        MoveTo(pad as u16, body as u16),
        SetForegroundColor(color(view::LINE)),
        Print("─".repeat(right - pad)),
        MoveTo(pad as u16, body as u16 + 1),
        SetForegroundColor(color(view::SOFT)),
        Print("Esc / Enter back    q quit Ye")
    )?;
    loop {
        if let Event::Key(key) = event::read()?
            && key.kind != KeyEventKind::Release
            && matches!(key.code, KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q'))
        {
            return Ok(key.code);
        }
    }
}

pub fn run() -> io::Result<()> {
    let data = art::decode()?;
    let entries = commands();
    ctrlc::set_handler(|| {}).map_err(io::Error::other)?;
    let mut screen = Screen::open()?;
    execute!(io::stdout(), EnableBracketedPaste)?;
    let result = session(&mut screen, &data, &entries);
    execute!(io::stdout(), DisableBracketedPaste)?;
    result
}

fn session(screen: &mut Screen, data: &[u8], entries: &[Entry]) -> io::Result<()> {
    let started = Instant::now();
    let stats = if env::var_os("YE_NO_STORE").is_some_and(|v| v == "1") {
        None
    } else {
        tempfile::tempdir().ok()
    };
    let mut prompt = Prompt {
        state: workflow::State::load().map_err(io::Error::other)?,
        ..Prompt::default()
    };
    prompt.refresh();
    if mcp_requested() {
        prompt.open_home_item(MCP_INDEX);
    } else {
        if !setup_requested() {
            prompt.notice = crate::updates::notice::Notice::menu();
        }
        let reconnect = prompt.hooks.iter().any(|s| s.starts_with("disconnected"));
        if prompt.state.fresh || setup_requested() || reconnect {
            prompt.start_setup();
        }
        if !setup_requested() && !reconnect && prompt.hooks[0].starts_with("approval pending") {
            prompt.setup = Some(CONNECTIONS);
        }
    }
    loop {
        let Action::Run(args) = choose(
            screen,
            started,
            data,
            entries,
            &mut prompt,
            stats.as_ref().map(|dir| dir.path()),
        )?
        else {
            return Ok(());
        };
        if args.first().is_some_and(|arg| arg == "update")
            && !args.iter().any(|arg| arg == "--check")
        {
            prompt.notice.latest = None;
            prompt.notice.failed = false;
        }
        let mut cmd = Command::new(env::current_exe()?);
        cmd.args(&args).env_remove(storage::MENU_STATS);
        if let Some(stats) = &stats {
            cmd.env(storage::MENU_STATS, stats.path());
        }
        if needs_terminal(&args) {
            if terminal_command(screen, cmd, &prompt)? == KeyCode::Char('q') {
                return Ok(());
            }
            prompt.state = workflow::State::load().map_err(io::Error::other)?;
            prompt.refresh();
        } else {
            prompt.output = Some(Output::start(
                cmd,
                &args,
                &prompt.line,
                stats.as_ref().map(|dir| dir.path()),
            ));
        }
        prompt.history.push(std::mem::take(&mut prompt.line));
        prompt.index = prompt.history.len();
        prompt.cursor = 0;
        prompt.selection = 0;
        prompt.error.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_stay_on_schedule_after_late_wakeups() {
        for ms in [0, 2, 33, 34, 48, 92, 467, 1226, 120_000] {
            let time = Duration::from_millis(ms);
            let deadline = next_frame(time);
            assert!(deadline > time);
            assert_eq!(tick(deadline), tick(time) + 1);
            assert_eq!(tick(deadline - Duration::from_nanos(1)), tick(time));
        }
        assert_eq!(
            next_frame(Duration::from_millis(48)),
            next_frame(Duration::from_millis(34))
        );
    }

    #[test]
    fn portable_updates_require_separate_confirmation() {
        let mut prompt = Prompt {
            settings: Some(Settings {
                selected: Settings::AUTO_UPDATE,
                updates: UpdateSetting::Portable,
                ..Default::default()
            }),
            ..Default::default()
        };
        for key in [KeyCode::Enter, KeyCode::Char(' '), KeyCode::Right] {
            prompt.settings_key(key);
            prompt.settings_key(KeyCode::Enter);
            let settings = prompt.settings.as_ref().unwrap();
            assert!(matches!(settings.updates, UpdateSetting::ConfirmInstall));
            assert!(!settings.enabled[Settings::AUTO_UPDATE]);
            prompt.settings_key(KeyCode::Esc);
            assert!(matches!(
                prompt.settings.as_ref().unwrap().updates,
                UpdateSetting::Portable
            ));
        }
        prompt.settings.as_mut().unwrap().read_only = true;
        prompt.settings_key(KeyCode::Right);
        assert!(matches!(
            prompt.settings.as_ref().unwrap().updates,
            UpdateSetting::Portable
        ));
    }

    #[test]
    fn setup_selects_agents_and_can_be_skipped() {
        let mut p = Prompt::default();
        p.open_home_item(4);
        assert_eq!(p.setup, Some(0));
        p.setup_key(KeyCode::Down, (80, 12));
        assert_eq!(p.setup, Some(1));
        p.setup_key(KeyCode::Char('4'), (80, 14));
        assert_eq!(p.setup, Some(3));
        p.setup_key(KeyCode::Up, (80, 9));
        assert_eq!(p.setup, Some(3));
        p.setup_key(KeyCode::Down, (25, 12));
        assert_eq!(p.setup, Some(3));
        p.setup_key(KeyCode::Esc, (80, 9));
        assert!(p.setup.is_none() && p.state.all_off());
        p.setup = Some(CONNECTIONS);
        p.setup_key(KeyCode::Enter, (80, 9));
        assert_eq!(p.setup, Some(CONNECTIONS));
        p.setup_key(KeyCode::Enter, (80, 12));
        assert!(p.setup.is_none());
    }

    #[test]
    fn home_opens_commands_and_switches() {
        let mut p = Prompt::default();
        assert!(!p.in_switches);
        assert_eq!(p.open_home_item(0), None);
        assert_eq!(p.line, "/");
        assert_eq!(p.open_home_item(1), None);
        assert!(p.in_switches && p.line.is_empty());
        assert!(p.switch_job.is_some());
    }

    #[test]
    fn statistics_stays_in_the_menu_for_shortcuts_and_typed_commands() {
        let mut prompt = Prompt::default();
        let session = tempfile::tempdir().unwrap();
        for action in [
            prompt.open_home_item(2).unwrap(),
            parse("stats").unwrap(),
            parse("/stats").unwrap(),
            parse("ye stats").unwrap(),
        ] {
            let Action::Run(args) = action else { panic!() };
            assert!(!needs_terminal(&args));
            let output =
                Output::start(Command::new("unused"), &args, "stats", Some(session.path()));
            assert!(output.stats && output.all && output.running() && !output.failed);
        }
    }

    #[test]
    fn terminal_input_and_native_streams_are_preserved() {
        for line in [
            "batch",
            "jq .",
            "logs",
            "filter",
            "read --raw Cargo.toml",
            "native -- git status",
            "py -3",
            "uv run python",
        ] {
            let Action::Run(args) = parse(line).unwrap() else {
                panic!()
            };
            assert!(needs_terminal(&args), "{line}");
        }
    }

    #[test]
    fn only_cli_commands_are_accepted() {
        assert_eq!(parse("/status"), parse("ye status"));
        assert_eq!(parse("diff"), parse("/diff"));
        assert_eq!(
            parse(r#"/read "two words.rs" 1-3"#),
            Ok(Action::Run(vec![
                "read".into(),
                "two words.rs".into(),
                "1-3".into()
            ]))
        );
        assert!(parse("/chat hello").is_err());
        assert!(parse("ye codex hello").is_err());
        assert!(!commands().iter().any(|entry| entry.name == "chat"));
        assert!(switches().all(|name| status(&workflow::State::default(), name) == Some(false)));
        assert!(parse("ye").is_err());
        assert!(parse("read '").is_err());
        #[cfg(windows)]
        for line in [r#"read "C:\my dir\a""#, r"read 'C:\my dir\a'"] {
            assert_eq!(
                parse(line),
                Ok(Action::Run(vec!["read".into(), r"C:\my dir\a".into()]))
            );
        }
    }

    #[test]
    fn completion_and_history_preserve_the_draft() {
        let entries = commands();
        let mut p = Prompt::default();
        p.insert("/statu");
        p.key(KeyCode::Tab, &entries);
        assert_eq!(p.line, "/status ");
        p.history.push(p.line.clone());
        p.index = 1;
        p.set("/read 日a".into());
        p.key(KeyCode::Left, &entries);
        p.key(KeyCode::Backspace, &entries);
        p.key(KeyCode::Up, &entries);
        assert_eq!(p.line, "/status ");
        p.key(KeyCode::Down, &entries);
        assert_eq!(p.line, "/read a");
    }
}
