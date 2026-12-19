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
use ratatui::text::Line;
use tern_sdk::Key;
use unicode_width::UnicodeWidthStr;

use crate::app::{App, Effect, Find, Msg, NoteLink, Screen};
use crate::graph::Scope;
use crate::search::TextHit;
use crate::vault::Entry;
use crate::view;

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
    Links,
    Doc,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Command {
    Send(Msg),
    Key(Key),
    Step(Target, isize),
    Click(Target, usize),
    Links,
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
    title: Rect,
    trail: Rect,
}

struct Doc {
    width: u16,
    lines: Vec<Line<'static>>,
    starts: Vec<usize>,
}

impl Doc {
    fn row_of(&self, source: &str, line: usize) -> usize {
        let offset: usize = source.split_inclusive('\n').take(line).map(str::len).sum();
        let through = self.starts.partition_point(|start| *start <= offset);
        let Some(block) = through.checked_sub(1).map(|row| self.starts[row]) else {
            return 0;
        };
        self.starts.partition_point(|start| *start < block)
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

struct Tui {
    app: App,
    typing: bool,
    rows: Vec<Row>,
    row: Cursor,
    link: Cursor,
    node: Cursor,
    scroll: usize,
    reveal: Option<usize>,
    doc: Option<Doc>,
    panes: Panes,
}

impl Tui {
    fn new(app: App) -> Tui {
        let mut tui = Tui {
            rows: rows(&app),
            app,
            typing: false,
            row: Cursor::default(),
            link: Cursor::default(),
            node: Cursor::default(),
            scroll: 0,
            reveal: None,
            doc: None,
            panes: Panes::default(),
        };
        tui.row.at = tui.first_row("");
        tui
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
            Screen::Note if self.app.links_open => Target::Links,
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
            KeyCode::Left if matches!(target, Target::Graph(_)) => Command::Step(target, -1),
            KeyCode::Right if matches!(target, Target::Graph(_)) => Command::Step(target, 1),
            KeyCode::Right => self.open(target),
            KeyCode::Esc | KeyCode::Backspace | KeyCode::Left | KeyCode::Char('h') => {
                match target {
                    Target::Links => Command::Send(Msg::ToggleLinks),
                    Target::Rows | Target::Doc | Target::Graph(_) => Command::Send(Msg::Back),
                }
            }
            KeyCode::Tab => match target {
                Target::Graph(Scope::Local) => Command::Send(Msg::Graph(Scope::All)),
                Target::Graph(Scope::All) if self.app.note.is_some() => {
                    Command::Send(Msg::Graph(Scope::Local))
                }
                Target::Graph(_) => Command::Nothing,
                Target::Rows => Command::Send(Msg::Note),
                Target::Links | Target::Doc => Command::Send(Msg::Files),
            },
            KeyCode::Char('q') => Command::Send(Msg::Quit),
            _ if matches!(target, Target::Graph(_)) => Command::Nothing,
            KeyCode::Char('/') => Command::Send(Msg::Find(Find::Names)),
            KeyCode::Char('?') => Command::Send(Msg::Find(Find::Text)),
            KeyCode::Char('l') if self.linked().is_some() => Command::Links,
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
        } else if self.app.links_open {
            (Target::Links, self.panes.note)
        } else {
            (Target::Doc, self.panes.note)
        };
        match (mouse.kind, target) {
            (MouseEventKind::ScrollUp, _) => Command::Step(target, -WHEEL),
            (MouseEventKind::ScrollDown, _) => Command::Step(target, WHEEL),
            (MouseEventKind::Down(MouseButton::Left), Target::Graph(scope)) => {
                self.node_at(scope, at)
            }
            (MouseEventKind::Down(MouseButton::Left), Target::Doc) => Command::Send(Msg::Note),
            (MouseEventKind::Down(MouseButton::Left), _) => {
                let (cursor, len) = self.list(target);
                let height = match target {
                    Target::Rows => self.row_height(),
                    _ => 1,
                };
                let index = cursor.top + usize::from((at.y - area.y) / height);
                if index < len {
                    Command::Click(target, index)
                } else {
                    Command::Nothing
                }
            }
            _ => Command::Nothing,
        }
    }

    // A click on a folder of the trail opens it; the last one is already open.
    fn crumb(&self, column: u16) -> Command {
        let steps = view::trail(&self.app);
        let mut start = usize::from(self.panes.trail.x);
        for step in &steps[..steps.len() - 1] {
            let end = start + step.label.width();
            if (start..end).contains(&usize::from(column)) {
                return Command::Send(Msg::OpenDir(step.path.clone()));
            }
            start = end + view::TRAIL_SEP.width();
        }
        Command::Nothing
    }

    fn open(&self, target: Target) -> Command {
        let msg = match target {
            Target::Rows => self.rows.get(self.row.at).map(Row::msg),
            Target::Graph(scope) => self
                .app
                .map(scope)
                .nodes
                .get(self.node.at)
                .map(|n| Msg::OpenNode(n.id)),
            Target::Links => self
                .linked()
                .and_then(|links| links.get(self.link.at))
                .and_then(|link| link.path.clone())
                .map(Msg::OpenNote),
            Target::Doc => None,
        };
        msg.map_or(Command::Nothing, Command::Send)
    }

    fn linked(&self) -> Option<&[NoteLink]> {
        let note = self.app.note.as_ref()?;
        note.error.is_none().then_some(note.links.as_slice())
    }

    fn list(&self, target: Target) -> (Cursor, usize) {
        match target {
            Target::Rows => (self.row, self.rows.len()),
            Target::Graph(scope) => (self.node, self.app.map(scope).nodes.len()),
            Target::Links => (self.link, self.linked().map_or(0, <[_]>::len)),
            Target::Doc => (Cursor::default(), 0),
        }
    }

    fn page(&self, target: Target) -> isize {
        let rows = match target {
            Target::Rows => self.panes.list.height / self.row_height(),
            Target::Links | Target::Doc | Target::Graph(_) => self.panes.note.height,
        };
        usize::from(rows).saturating_sub(1).max(1).cast_signed()
    }

    fn apply(&mut self, command: Command) -> ControlFlow<()> {
        match command {
            Command::Send(msg) => {
                if self.typing && !matches!(msg, Msg::FocusSearch | Msg::Find(_)) {
                    self.stop_typing()?;
                }
                if let Msg::Graph(scope) = msg {
                    self.node.at = match scope {
                        Scope::All => self.app.current_id().unwrap_or(0),
                        Scope::Local => 0,
                    };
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
                let (_, len) = self.list(target);
                match target {
                    Target::Rows => self.row.step(by, len),
                    Target::Links => self.link.step(by, len),
                    Target::Graph(_) => self.node.step(by, len),
                    Target::Doc => self.scroll = self.scroll.saturating_add_signed(by),
                }
                ControlFlow::Continue(())
            }
            Command::Click(target, index) => {
                match target {
                    Target::Rows => self.row.at = index,
                    Target::Links => self.link.at = index,
                    Target::Graph(_) => self.node.at = index,
                    Target::Doc => {}
                }
                self.apply(self.open(target))
            }
            Command::Links => {
                let away = self.app.screen == Screen::List;
                self.update(|app| app.update(Msg::Note))?;
                if away && self.app.links_open {
                    return ControlFlow::Continue(());
                }
                self.update(|app| app.update(Msg::ToggleLinks))
            }
            Command::Stop => self.stop_typing(),
            Command::Nothing => ControlFlow::Continue(()),
        }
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
            self.link = Cursor::default();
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
