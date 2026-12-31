mod draw;
mod graph;
mod markdown;
#[cfg(test)]
mod tests;

use std::io;
use std::ops::ControlFlow;
use std::panic;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::cursor::Show;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use tern_sdk::Key;

use crate::app::{App, Effect, Find, Msg, Screen};
use crate::graph::{Camera, Scope};
use crate::mouse::{Act, Report};
use crate::search::TextHit;
use crate::vault::Entry;

const ACCENT: Style = Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD);
const FOLDER: Style = Style::new().fg(Color::Cyan);
const MUTED: Style = Style::new().add_modifier(Modifier::DIM);
const STRONG: Style = Style::new().add_modifier(Modifier::BOLD);
const LINK: Style = Style::new()
    .fg(Color::LightBlue)
    .add_modifier(Modifier::UNDERLINED);
const CODE: Style = Style::new().fg(Color::Yellow);
const ERROR: Style = Style::new().fg(Color::Red);

const WHEEL: isize = 3;
// Terminals send several of these per flick.
const WHEEL_ZOOM: f32 = 1.1;
const INDEX_POLL: Duration = Duration::from_millis(50);
const CONTEXT_ROWS: usize = 2;

pub fn run(app: App) -> io::Result<()> {
    let mut tui = Tui::new(app);
    let _restore = Restore::enter()?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    loop {
        terminal.draw(|frame| tui.draw(frame))?;
        if tui.indexing() && !event::poll(INDEX_POLL)? {
            tui.reload();
            continue;
        }
        let mut flow = tui.handle(event::read()?);
        while flow.is_continue() && event::poll(Duration::ZERO)? {
            flow = tui.handle(event::read()?);
        }
        if flow.is_break() {
            return Ok(());
        }
    }
}

// The graph alone, for a program that reads the terminal itself.
pub struct Graph(Tui);

impl Graph {
    pub fn new(app: App) -> Graph {
        let mut tui = Tui::new(app);
        if let Screen::Graph(scope) = tui.app.screen {
            tui.start(scope);
        }
        Graph(tui)
    }

    pub fn draw(&mut self, frame: &mut ratatui::Frame) {
        self.0.draw(frame);
    }

    pub fn key(&mut self, key: &Key) -> ControlFlow<()> {
        let code = match (key.name.as_str(), key.typed()) {
            ("enter", _) => KeyCode::Enter,
            ("escape", _) => KeyCode::Esc,
            ("backspace", _) => KeyCode::Backspace,
            ("tab", _) => KeyCode::Tab,
            ("up", _) => KeyCode::Up,
            ("down", _) => KeyCode::Down,
            ("left", _) => KeyCode::Left,
            ("right", _) => KeyCode::Right,
            (name, typed) => match typed.unwrap_or(name).chars().next() {
                Some(char) if typed.is_some() || name.len() == char.len_utf8() => {
                    KeyCode::Char(char)
                }
                _ => return ControlFlow::Continue(()),
            },
        };
        let mut modifiers = KeyModifiers::NONE;
        modifiers.set(KeyModifiers::CONTROL, key.ctrl);
        modifiers.set(KeyModifiers::ALT, key.alt);
        self.0.handle(Event::Key(KeyEvent::new(code, modifiers)))
    }

    pub fn pointer(&mut self, report: Report) -> ControlFlow<()> {
        let kind = match report.act {
            Act::Press => MouseEventKind::Down(MouseButton::Left),
            Act::Move { held: true } => MouseEventKind::Drag(MouseButton::Left),
            Act::Move { held: false } => MouseEventKind::Moved,
            Act::Release => MouseEventKind::Up(MouseButton::Left),
            Act::WheelUp => MouseEventKind::ScrollUp,
            Act::WheelDown => MouseEventKind::ScrollDown,
        };
        let cell = |at: u32| u16::try_from(at.saturating_sub(1)).unwrap_or(u16::MAX);
        self.0.handle(Event::Mouse(MouseEvent {
            kind,
            column: cell(report.x),
            row: cell(report.y),
            modifiers: KeyModifiers::NONE,
        }))
    }

    pub fn app(&mut self) -> &mut App {
        &mut self.0.app
    }

    pub fn into_app(self) -> App {
        self.0.app
    }
}

static ENTERED: AtomicBool = AtomicBool::new(false);

struct Restore;

impl Restore {
    fn enter() -> io::Result<Restore> {
        let report = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            restore();
            report(info);
        }));
        enable_raw_mode()?;
        ENTERED.store(true, Ordering::SeqCst);
        let entered = Restore;
        execute!(
            io::stdout(),
            EnterAlternateScreen,
            EnableMouseCapture,
            EnableBracketedPaste
        )?;
        Ok(entered)
    }
}

impl Drop for Restore {
    fn drop(&mut self) {
        restore();
    }
}

fn restore() {
    if !ENTERED.swap(false, Ordering::SeqCst) {
        return;
    }
    let _ = disable_raw_mode();
    let _ = execute!(
        io::stdout(),
        DisableBracketedPaste,
        DisableMouseCapture,
        LeaveAlternateScreen,
        Show
    );
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Row {
    Up,
    Dir(String),
    Note(String),
    Hit(String),
    Text(TextHit),
}

impl Row {
    fn msg(&self) -> Msg {
        match self {
            Row::Up => Msg::Up,
            Row::Dir(dir) => Msg::OpenDir(dir.clone()),
            Row::Note(path) | Row::Hit(path) => Msg::OpenNote(path.clone()),
            Row::Text(hit) => Msg::OpenHit(hit.path.clone(), hit.line),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Rows,
    Graph(Scope),
    Doc,
}

#[derive(Clone, Debug, PartialEq)]
enum Command {
    Send(Msg),
    Key(Key),
    Step(Target, isize),
    Click(usize),
    Pick(usize),
    Grab(Position),
    Drag(Position),
    Drop,
    Link(isize),
    Stop,
    Nothing,
}

#[derive(Clone, Copy, Debug, Default)]
struct Cursor {
    at: usize,
    top: usize,
}

impl Cursor {
    fn step(&mut self, by: isize, len: usize) {
        self.at = self.at.saturating_add_signed(by).min(len.saturating_sub(1));
    }

    fn fit(&mut self, len: usize, height: usize) -> std::ops::Range<usize> {
        self.at = self.at.min(len.saturating_sub(1));
        if self.at < self.top {
            self.top = self.at;
        } else if height > 0 && self.at >= self.top + height {
            self.top = self.at + 1 - height;
        }
        self.top = self.top.min(len.saturating_sub(height));
        self.top..len.min(self.top + height)
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Panes {
    list: Rect,
    note: Rect,
    trail: Rect,
    divider: Option<u16>,
}

struct Doc {
    width: u16,
    text: markdown::Rendered,
}

impl Doc {
    fn row_of(&self, source: &str, line: usize) -> usize {
        let offset: usize = source.split_inclusive('\n').take(line).map(str::len).sum();
        let starts = &self.text.starts;
        let through = starts.partition_point(|start| *start <= offset);
        let Some(block) = through.checked_sub(1).map(|row| starts[row]) else {
            return 0;
        };
        starts.partition_point(|start| *start < block)
    }
}

#[derive(PartialEq, Eq)]
struct Reading {
    note: Option<String>,
    depth: usize,
}

impl Reading {
    fn of(app: &App) -> Reading {
        Reading {
            note: app.note.as_ref().map(|note| note.path.clone()),
            depth: app.history.len(),
        }
    }
}

// A press on the graph: a click until it moves.
struct Grab {
    at: Position,
    camera: Camera,
    moved: bool,
}

struct Tui {
    app: App,
    typing: bool,
    rows: Vec<Row>,
    row: Cursor,
    link: Option<usize>,
    node: usize,
    grab: Option<Grab>,
    names: Vec<(Rect, usize)>,
    scroll: usize,
    reveal: Option<usize>,
    doc: Option<Doc>,
    panes: Panes,
    crumbs: Vec<draw::Crumb>,
}

impl Tui {
    fn new(app: App) -> Tui {
        let mut tui = Tui {
            rows: rows(&app),
            app,
            typing: false,
            row: Cursor::default(),
            link: None,
            node: 0,
            grab: None,
            names: Vec::new(),
            scroll: 0,
            reveal: None,
            doc: None,
            panes: Panes::default(),
            crumbs: Vec::new(),
        };
        tui.row.at = tui.first_row("");
        tui
    }

    fn start(&mut self, scope: Scope) {
        self.names.clear();
        self.node = match scope {
            Scope::All => self.app.current_id().unwrap_or(0),
            Scope::Local => 0,
        };
    }

    fn handle(&mut self, event: Event) -> ControlFlow<()> {
        let command = match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => self.command(&key),
            Event::Mouse(mouse) => self.pointer(&mouse),
            Event::Paste(text) if self.typing => Command::Key(Key {
                text: Some(text),
                ..Key::named("paste")
            }),
            _ => Command::Nothing,
        };
        self.apply(command)
    }

    fn target(&self) -> Target {
        match self.app.screen {
            _ if self.typing => Target::Rows,
            Screen::List => Target::Rows,
            Screen::Graph(scope) => Target::Graph(scope),
            Screen::Note => Target::Doc,
        }
    }

    fn command(&self, key: &KeyEvent) -> Command {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return match key.code {
                KeyCode::Char('c' | 'd') => Command::Send(Msg::Quit),
                _ => Command::Nothing,
            };
        }
        if key.modifiers.contains(KeyModifiers::ALT) {
            return Command::Nothing;
        }
        let target = self.target();
        if let Target::Graph(scope) = target
            && let Some(toward) = direction(key.code)
        {
            return self.node_toward(scope, toward);
        }
        if let Target::Graph(scope) = target {
            match key.code {
                KeyCode::Char('+' | '=') => return self.zoom_picked(scope, Camera::STEP),
                KeyCode::Char('-' | '_') => return self.zoom_picked(scope, 1. / Camera::STEP),
                KeyCode::Char('0') => return Command::Send(Msg::Look(Camera::HOME)),
                _ => {}
            }
        }
        match key.code {
            KeyCode::Up => Command::Step(target, -1),
            KeyCode::Down => Command::Step(target, 1),
            KeyCode::PageUp => Command::Step(target, -self.page(target)),
            KeyCode::PageDown => Command::Step(target, self.page(target)),
            KeyCode::Home => Command::Step(target, isize::MIN),
            KeyCode::End => Command::Step(target, isize::MAX),
            KeyCode::Enter => self.open(target),
            code if self.typing => self.edit(code),
            code => self.browse(code, target),
        }
    }

    fn edit(&self, code: KeyCode) -> Command {
        match code {
            KeyCode::Tab => Command::Send(Msg::Find(match self.app.find {
                Find::Names => Find::Text,
                Find::Text => Find::Names,
            })),
            KeyCode::Char(ch) => Command::Key(typed(ch)),
            KeyCode::Backspace if !self.app.query.is_empty() => {
                Command::Key(Key::named("backspace"))
            }
            KeyCode::Backspace | KeyCode::Esc => Command::Stop,
            _ => Command::Nothing,
        }
    }

    fn browse(&self, code: KeyCode, target: Target) -> Command {
        match code {
            KeyCode::Char('j') => Command::Step(target, 1),
            KeyCode::Char('k') => Command::Step(target, -1),
            KeyCode::Char(' ') => Command::Step(target, self.page(target)),
            KeyCode::Char('g') => Command::Step(target, isize::MIN),
            KeyCode::Char('G') => Command::Step(target, isize::MAX),
            KeyCode::Char('v') if !self.app.vault.notes().is_empty() => {
                Command::Send(if matches!(target, Target::Graph(_)) {
                    Msg::Back
                } else {
                    Msg::Graph(Scope::Local)
                })
            }
            KeyCode::Char('l') | KeyCode::Right if target == Target::Doc => Command::Link(1),
            KeyCode::Char('L') if target == Target::Doc => Command::Link(-1),
            KeyCode::Char('l') | KeyCode::Right => self.open(target),
            KeyCode::Esc | KeyCode::Backspace | KeyCode::Left | KeyCode::Char('h') => {
                Command::Send(Msg::Back)
            }
            KeyCode::Tab => match target {
                Target::Graph(Scope::Local) => Command::Send(Msg::Graph(Scope::All)),
                Target::Graph(Scope::All) if self.app.note.is_some() => {
                    Command::Send(Msg::Graph(Scope::Local))
                }
                Target::Graph(_) => Command::Nothing,
                Target::Rows => Command::Send(Msg::Note),
                Target::Doc => Command::Send(Msg::Files),
            },
            KeyCode::Char('q') => Command::Send(Msg::Quit),
            _ if matches!(target, Target::Graph(_)) => Command::Nothing,
            KeyCode::Char('/') => Command::Send(Msg::Find(Find::Names)),
            KeyCode::Char('?') => Command::Send(Msg::Find(Find::Text)),
            KeyCode::Char('b') if self.sidebar() => Command::Send(Msg::ToggleList),
            _ => Command::Nothing,
        }
    }

    fn sidebar(&self) -> bool {
        !self.app.narrow() && self.app.note.is_some()
    }

    fn indexing(&self) -> bool {
        self.app.text_search() && !self.app.index.ready()
    }

    fn reload(&mut self) {
        let rows = rows(&self.app);
        if rows != self.rows {
            self.rows = rows;
            self.row = Cursor::default();
        }
    }

    fn row_height(&self) -> u16 {
        if self.app.text_search() { 2 } else { 1 }
    }

    fn list_shown(&self) -> bool {
        if self.typing {
            true
        } else if self.app.narrow() {
            self.app.screen == Screen::List
        } else {
            !self.app.list_collapsed()
        }
    }

    fn pointer(&self, mouse: &MouseEvent) -> Command {
        let at = Position::new(mouse.column, mouse.row);
        if self.grab.is_some() {
            match mouse.kind {
                MouseEventKind::Drag(MouseButton::Left) => return Command::Drag(at),
                MouseEventKind::Up(MouseButton::Left) => return Command::Drop,
                _ => {}
            }
        }
        if self.panes.trail.contains(at) {
            return match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => self.crumb(at.x),
                _ => Command::Nothing,
            };
        }
        let (target, area) = if self.panes.list.contains(at) {
            (Target::Rows, self.panes.list)
        } else if !self.panes.note.contains(at) {
            return Command::Nothing;
        } else if let Screen::Graph(scope) = self.app.screen {
            (Target::Graph(scope), self.panes.note)
        } else {
            (Target::Doc, self.panes.note)
        };
        match (mouse.kind, target) {
            (MouseEventKind::ScrollUp, Target::Graph(scope)) => self.zoom_at(scope, WHEEL_ZOOM, at),
            (MouseEventKind::ScrollDown, Target::Graph(scope)) => {
                self.zoom_at(scope, 1. / WHEEL_ZOOM, at)
            }
            (MouseEventKind::ScrollUp, _) => Command::Step(target, -WHEEL),
            (MouseEventKind::ScrollDown, _) => Command::Step(target, WHEEL),
            (MouseEventKind::Down(MouseButton::Left), Target::Graph(_)) => Command::Grab(at),
            (MouseEventKind::Down(MouseButton::Left), Target::Doc) => {
                Command::Send(self.link_at(at).unwrap_or(Msg::Note))
            }
            (MouseEventKind::Down(MouseButton::Left), Target::Rows) => {
                let index = self.row.top + usize::from((at.y - area.y) / self.row_height());
                if index < self.rows.len() {
                    Command::Click(index)
                } else {
                    Command::Nothing
                }
            }
            _ => Command::Nothing,
        }
    }

    // A click on a folder of the trail opens it.
    fn crumb(&self, column: u16) -> Command {
        self.crumbs
            .iter()
            .find(|crumb| crumb.columns.contains(&column))
            .filter(|crumb| self.app.screen != Screen::List || crumb.dir != self.app.dir)
            .map_or(Command::Nothing, |crumb| {
                Command::Send(Msg::OpenDir(crumb.dir.clone()))
            })
    }

    // The links to notes in the order they are read, each with its first row.
    fn links(&self) -> impl DoubleEndedIterator<Item = (usize, usize)> + '_ {
        let spots = self.doc.iter().flat_map(|doc| &doc.text.spots);
        let mut last = None;
        let firsts: Vec<_> = spots
            .filter(|spot| last.replace(spot.link) != Some(spot.link))
            .map(|spot| (spot.link, spot.row))
            .collect();
        firsts.into_iter()
    }

    fn link_at(&self, at: Position) -> Option<Msg> {
        let area = self.panes.note;
        let row = self.scroll + usize::from(at.y - area.y);
        let column = at.x - area.x;
        let spots = &self.doc.as_ref()?.text.spots;
        let spot = spots
            .iter()
            .find(|spot| spot.row == row && spot.columns.contains(&column))?;
        self.follow(spot.link)
    }

    fn follow(&self, link: usize) -> Option<Msg> {
        let path = self.app.note.as_ref()?.links.get(link)?.path.clone();
        path.map(Msg::OpenNote)
    }

    // Moves to the next link from the chosen one, or from what is on the screen.
    fn choose(&mut self, by: isize) {
        let height = usize::from(self.panes.note.height);
        let screen = self.scroll..self.scroll + height;
        let here = self
            .links()
            .position(|(link, row)| Some(link) == self.link && screen.contains(&row));
        let next = match here {
            Some(at) => self.links().nth(at.saturating_add_signed(by)),
            None if by > 0 => self
                .links()
                .find(|(_, row)| *row >= screen.start)
                .or_else(|| self.links().next_back()),
            None => self
                .links()
                .rev()
                .find(|(_, row)| *row < screen.end)
                .or_else(|| self.links().next()),
        };
        let Some((link, row)) = next else { return };
        self.link = Some(link);
        if !screen.contains(&row) {
            self.scroll = row.saturating_sub(height / 2);
        }
    }

    fn open(&self, target: Target) -> Command {
        let msg = match target {
            Target::Rows => self.rows.get(self.row.at).map(Row::msg),
            Target::Graph(scope) => self
                .app
                .map(scope)
                .nodes
                .get(self.node)
                .map(|n| Msg::OpenNode(n.id)),
            Target::Doc => self.link.and_then(|link| self.follow(link)),
        };
        msg.map_or(Command::Nothing, Command::Send)
    }

    fn page(&self, target: Target) -> isize {
        let rows = match target {
            Target::Rows => self.panes.list.height / self.row_height(),
            Target::Doc | Target::Graph(_) => self.panes.note.height,
        };
        usize::from(rows).saturating_sub(1).max(1).cast_signed()
    }

    fn apply(&mut self, command: Command) -> ControlFlow<()> {
        match command {
            Command::Send(msg) => {
                self.grab = None;
                if self.typing && !matches!(msg, Msg::FocusSearch | Msg::Find(_)) {
                    self.stop_typing()?;
                }
                if let Msg::Graph(scope) = msg {
                    self.start(scope);
                }
                let hit = matches!(msg, Msg::OpenHit(..));
                let flow = self.update(|app| app.update(msg));
                if hit {
                    self.reveal = self.app.note.as_ref().and_then(|note| note.line);
                }
                flow
            }
            Command::Key(key) => self.update(|app| app.key(&key)),
            Command::Step(target, by) => {
                match target {
                    Target::Rows => self.row.step(by, self.rows.len()),
                    Target::Graph(_) => {}
                    Target::Doc => self.scroll = self.scroll.saturating_add_signed(by),
                }
                ControlFlow::Continue(())
            }
            Command::Click(index) => {
                self.row.at = index;
                self.apply(self.open(Target::Rows))
            }
            Command::Pick(node) => {
                self.node = node;
                match self.app.screen {
                    Screen::Graph(scope) => self.look(self.following(scope)),
                    _ => ControlFlow::Continue(()),
                }
            }
            Command::Grab(at) => {
                self.grab = Some(Grab {
                    at,
                    camera: self.app.camera,
                    moved: false,
                });
                ControlFlow::Continue(())
            }
            Command::Drag(to) => {
                let (Some(grab), Screen::Graph(scope)) = (&mut self.grab, self.app.screen) else {
                    return ControlFlow::Continue(());
                };
                grab.moved |= to != grab.at;
                let (camera, from) = (grab.camera, grab.at);
                match self.dragged(scope, camera, from, to) {
                    Some(camera) => self.look(camera),
                    None => ControlFlow::Continue(()),
                }
            }
            Command::Drop => match (self.grab.take(), self.app.screen) {
                (Some(grab), Screen::Graph(scope)) if !grab.moved => {
                    self.apply(self.node_at(scope, grab.at))
                }
                _ => ControlFlow::Continue(()),
            },
            Command::Link(by) => {
                self.choose(by);
                ControlFlow::Continue(())
            }
            Command::Stop => self.stop_typing(),
            Command::Nothing => ControlFlow::Continue(()),
        }
    }

    fn look(&mut self, camera: Camera) -> ControlFlow<()> {
        self.update(|app| app.update(Msg::Look(camera)))
    }

    fn stop_typing(&mut self) -> ControlFlow<()> {
        self.typing = false;
        self.update(|app| app.update(Msg::ClearSearch))
    }

    fn update(&mut self, act: impl FnOnce(&mut App) -> Effect) -> ControlFlow<()> {
        let dir = self.app.dir.clone();
        let reading = Reading::of(&self.app);
        let effect = act(&mut self.app);
        match effect {
            Effect::Quit => return ControlFlow::Break(()),
            Effect::Focus => self.typing = true,
            Effect::Search => {
                self.typing = true;
                self.refresh(&dir, &reading);
            }
            Effect::Top => self.refresh(&dir, &reading),
            Effect::Nothing | Effect::Redraw => {}
        }
        ControlFlow::Continue(())
    }

    fn refresh(&mut self, left: &str, reading: &Reading) {
        self.doc = None;
        if *reading != Reading::of(&self.app) {
            self.scroll = 0;
            self.link = None;
        }
        let rows = rows(&self.app);
        if rows != self.rows {
            self.rows = rows;
            self.row = Cursor {
                at: self.first_row(left),
                top: 0,
            };
        }
    }

    fn first_row(&self, left: &str) -> usize {
        if self.app.searching() {
            return 0;
        }
        let open = self.app.note.as_ref().map(|note| note.path.as_str());
        let came_from = |row: &Row| matches!(row, Row::Dir(dir) if dir == left);
        let is_open = |row: &Row| matches!(row, Row::Note(path) if Some(path.as_str()) == open);
        let below_up = usize::from(self.rows.len() > 1 && self.rows[0] == Row::Up);
        self.rows
            .iter()
            .position(came_from)
            .or_else(|| self.rows.iter().position(is_open))
            .unwrap_or(below_up)
    }
}

fn rows(app: &App) -> Vec<Row> {
    if app.text_search() {
        let hits = app.hits().unwrap_or_default();
        return hits.into_iter().map(Row::Text).collect();
    }
    if app.searching() {
        return app
            .results()
            .into_iter()
            .map(|path| Row::Hit(path.to_owned()))
            .collect();
    }
    let up = (!app.dir.is_empty()).then_some(Row::Up);
    let children = app
        .vault
        .children(&app.dir)
        .into_iter()
        .map(|entry| match entry {
            Entry::Dir(dir) => Row::Dir(dir),
            Entry::Note(path) => Row::Note(path),
        });
    up.into_iter().chain(children).collect()
}

fn direction(code: KeyCode) -> Option<(f32, f32)> {
    match code {
        KeyCode::Up | KeyCode::Char('k') => Some((0., -1.)),
        KeyCode::Down | KeyCode::Char('j') => Some((0., 1.)),
        KeyCode::Left | KeyCode::Char('h') => Some((-1., 0.)),
        KeyCode::Right | KeyCode::Char('l') => Some((1., 0.)),
        _ => None,
    }
}

fn typed(ch: char) -> Key {
    let name = match ch {
        ' ' => "space".to_owned(),
        _ => ch.to_lowercase().collect(),
    };
    Key {
        text: Some(ch.to_string()),
        shift: ch.is_uppercase(),
        ..Key::named(name)
    }
}
