use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use super::{ACCENT, Doc, ERROR, FOLDER, MUTED, Row, STRONG, Target, Tui, markdown};
use crate::app::{Find, Note, NoteLink, Screen};
use crate::{vault, view};

const PROMPT: &str = "/ ";
const TEXT_PROMPT: &str = "? ";
const INDENT: &str = "  ";
const DIVIDER: &str = "│";
const HINT_GAP: &str = "  ";
const FOCUSED: Style = Style::new().add_modifier(Modifier::REVERSED);
const MEASURE: u16 = 100;

impl Tui {
    pub(super) fn draw(&mut self, frame: &mut Frame) {
        let area = frame.area();
        self.app.resize(u32::from(area.width), None);
        let (rest, hints) = cut_bottom(area, 1);
        let (head, rest) = cut_top(rest, 1);
        let (notice, rest) = cut_top(rest, u16::from(self.app.newer.is_some()));
        let (body, search) = cut_bottom(rest, u16::from(self.typing));
        let buf = frame.buffer_mut();
        put(buf, head, 0, &self.head());
        if let Some(version) = &self.app.newer {
            put(buf, notice, 0, &Line::styled(view::notice(version), MUTED));
        }
        self.panes = super::Panes::default();
        if self.app.narrow() {
            self.panes.title = head;
        }
        if self.headline().is_none() {
            self.panes.trail = head;
        }
        self.body(buf, body);
        if let Some(position) = self.position() {
            let (_, corner) = cut_right(self.panes.title, columns(position.width() + 1));
            put(buf, corner, 0, &Line::styled(format!(" {position}"), MUTED));
        }
        put(buf, hints, 0, &self.hints(usize::from(hints.width)));
        if !search.is_empty() {
            put(buf, search, 0, &self.prompt());
            let typed = columns(PROMPT.width() + self.app.query.width());
            let column = search.x + typed.min(search.width - 1);
            frame.set_cursor_position(Position::new(column, search.y));
        }
    }

    fn body(&mut self, buf: &mut Buffer, area: Rect) {
        if let Screen::Graph(scope) = self.app.screen {
            let (title, plot) = cut_top(area, 1);
            self.panes.note = plot;
            self.graph(buf, title, scope);
            return;
        }
        if self.app.narrow() {
            if self.list_shown() {
                self.list_pane(buf, area);
            } else {
                self.note_pane(buf, area);
            }
            return;
        }
        if !self.list_shown() {
            let measure = area.width.min(MEASURE);
            let (_, rest) = cut_left(area, (area.width - measure) / 2);
            let (note, _) = cut_left(rest, measure);
            self.note_pane(buf, note);
            return;
        }
        let side = if self.app.text_search() {
            area.width / 2
        } else {
            side_width(area.width)
        };
        let (list, rest) = cut_left(area, side);
        let (divider, rest) = cut_left(rest, 1);
        let (_, note) = cut_left(rest, 1);
        self.list_pane(buf, list);
        for y in divider.top()..divider.bottom() {
            buf.set_stringn(divider.x, y, DIVIDER, usize::from(divider.width), MUTED);
        }
        self.note_pane(buf, note);
    }

    fn list_pane(&mut self, buf: &mut Buffer, area: Rect) {
        self.panes.list = area;
        if self.rows.is_empty() {
            let why = if self.indexing() {
                "Indexing notes…".to_owned()
            } else if self.app.searching() {
                "No matches".to_owned()
            } else {
                format!("No Markdown files in {}", self.app.vault.root().display())
            };
            put(buf, area, 0, &Line::styled(why, MUTED));
            return;
        }
        let focused = self.target() == Target::Rows;
        let height = self.row_height();
        let shown = self
            .row
            .fit(self.rows.len(), usize::from(area.height / height));
        for (slot, index) in (0..).zip(shown) {
            let y = slot * height;
            let row = &self.rows[index];
            put(buf, area, y, &row_line(row));
            if let Row::Text(hit) = row {
                let snippet = Line::styled(format!("{INDENT}{}", hit.snippet), MUTED);
                put(buf, area, y + 1, &snippet);
            }
            if index == self.row.at {
                for line in y..y + height {
                    select(buf, area, line, focused);
                }
            }
        }
    }

    fn note_pane(&mut self, buf: &mut Buffer, area: Rect) {
        let Some(note) = &self.app.note else {
            put(buf, area, 0, &Line::styled("Pick a note", MUTED));
            return;
        };
        let mut area = area;
        if !self.app.narrow() {
            let (title, rest) = cut_top(area, 1);
            put(buf, title, 0, &title_line(note));
            self.panes.title = title;
            area = rest;
        }
        self.panes.note = area;
        if self.app.links_open {
            self.links(buf, area);
        } else if let Some(error) = &note.error {
            put(buf, area, 0, &Line::styled(error.as_str(), ERROR));
        } else {
            self.document(buf, area);
        }
    }

    fn links(&mut self, buf: &mut Buffer, area: Rect) {
        let Some(note) = &self.app.note else {
            return;
        };
        if note.links.is_empty() {
            put(buf, area, 0, &Line::styled("No links", MUTED));
            return;
        }
        let focused = self.app.screen == Screen::Note;
        let shown = self.link.fit(note.links.len(), usize::from(area.height));
        for (y, index) in (0..).zip(shown) {
            put(buf, area, y, &link_line(&note.links[index]));
            if index == self.link.at {
                select(buf, area, y, focused);
            }
        }
    }

    fn document(&mut self, buf: &mut Buffer, area: Rect) {
        let Some(note) = &self.app.note else {
            return;
        };
        let doc = match self.doc.take() {
            Some(doc) if doc.width == area.width => doc,
            _ => {
                let rendered = markdown::render(&note.source, &note.marks, usize::from(area.width));
                Doc {
                    width: area.width,
                    lines: rendered.lines,
                    starts: rendered.starts,
                }
            }
        };
        if let Some(line) = self.reveal.take() {
            let row = doc.row_of(&note.source, line);
            self.scroll = row.saturating_sub(super::CONTEXT_ROWS);
        }
        let height = usize::from(area.height);
        self.scroll = self.scroll.min(doc.lines.len().saturating_sub(height));
        for (y, line) in (0..).zip(doc.lines.iter().skip(self.scroll).take(height)) {
            put(buf, area, y, line);
        }
        self.doc = Some(doc);
    }

    // The note whose title the head shows in place of the trail.
    fn headline(&self) -> Option<&Note> {
        match (self.app.screen, &self.app.note) {
            (Screen::Note, Some(note)) if self.app.narrow() && !self.typing => Some(note),
            _ => None,
        }
    }

    fn head(&self) -> Line<'_> {
        match self.headline() {
            Some(note) => title_line(note),
            None => Line::styled(view::breadcrumb(&self.app), MUTED),
        }
    }

    fn prompt(&self) -> Line<'_> {
        let (prompt, placeholder) = match self.app.find {
            Find::Names => (PROMPT, "Search file names"),
            Find::Text => (TEXT_PROMPT, "Search inside notes"),
        };
        let query = match self.app.query.as_str() {
            "" => Span::styled(placeholder, MUTED),
            query => Span::raw(query),
        };
        Line::from(vec![Span::styled(prompt, ACCENT), query])
    }

    fn position(&self) -> Option<String> {
        let doc = self.doc.as_ref()?;
        let height = usize::from(self.panes.note.height);
        let reading = self.panes.note.width == doc.width && !self.app.links_open;
        if !reading || doc.lines.len() <= height {
            return None;
        }
        Some(format!(
            "{}%",
            (self.scroll + height) * 100 / doc.lines.len()
        ))
    }

    fn hints(&self, width: usize) -> Line<'static> {
        let links = self
            .linked()
            .map(|links| format!("links {}", links.len()))
            .unwrap_or_default();
        let can_go_up = !self.app.dir.is_empty();
        let has_note = self.app.note.is_some();
        let sidebar = self.sidebar();
        let split = self.list_shown() || self.app.narrow();
        let other = match self.app.find {
            Find::Names => "search text",
            Find::Text => "search names",
        };
        let hints: &[(&str, &str, bool)] = match self.target() {
            Target::Graph(scope) => &[
                ("j/k", "move", true),
                ("enter", "open", true),
                (
                    "tab",
                    if scope == crate::graph::Scope::Local {
                        "all"
                    } else {
                        "local"
                    },
                    has_note,
                ),
                ("esc", "back", true),
                ("q", "quit", true),
            ],
            Target::Rows if self.typing => &[
                ("enter", "open", true),
                ("↑/↓", "choose", true),
                ("tab", other, true),
                ("esc", "cancel", true),
            ],
            Target::Rows => &[
                ("j/k", "move", true),
                ("enter", "open", true),
                ("h", "up", can_go_up),
                ("v", "graph", !self.app.vault.notes().is_empty()),
                ("/", "names", true),
                ("?", "text", true),
                ("tab", "note", has_note),
                ("l", &links, !links.is_empty()),
                ("b", "sidebar", sidebar),
                ("q", "quit", true),
            ],
            Target::Doc => &[
                ("j/k", "scroll", true),
                ("h", "back", true),
                ("v", "graph", true),
                ("l", &links, !links.is_empty()),
                ("/", "names", true),
                ("?", "text", true),
                ("tab", "files", split),
                ("b", "sidebar", sidebar),
                ("q", "quit", true),
            ],
            Target::Links => &[
                ("j/k", "move", true),
                ("enter", "follow", true),
                ("h", "close", true),
                ("v", "graph", true),
                ("tab", "files", split),
                ("b", "sidebar", sidebar),
                ("q", "quit", true),
            ],
        };
        let mut line = Line::default();
        for (key, label, _) in hints.iter().filter(|(_, _, shown)| *shown) {
            let gap = if line.spans.is_empty() { "" } else { HINT_GAP };
            if line.width() + gap.width() + key.width() + 1 + label.width() > width {
                break;
            }
            line.push_span(Span::raw(gap));
            line.push_span(Span::styled((*key).to_owned(), STRONG));
            line.push_span(Span::styled(format!(" {label}"), MUTED));
        }
        line
    }
}

fn columns(width: usize) -> u16 {
    u16::try_from(width).unwrap_or(u16::MAX)
}

fn side_width(width: u16) -> u16 {
    (f64::from(width) * view::LIST_BASIS).min(view::LIST_MAX_CH) as u16
}

fn cut_top(area: Rect, rows: u16) -> (Rect, Rect) {
    let rows = rows.min(area.height);
    let top = Rect {
        height: rows,
        ..area
    };
    let rest = Rect {
        y: area.y + rows,
        height: area.height - rows,
        ..area
    };
    (top, rest)
}

fn cut_bottom(area: Rect, rows: u16) -> (Rect, Rect) {
    cut_top(area, area.height.saturating_sub(rows))
}

fn cut_left(area: Rect, columns: u16) -> (Rect, Rect) {
    let columns = columns.min(area.width);
    let left = Rect {
        width: columns,
        ..area
    };
    let rest = Rect {
        x: area.x + columns,
        width: area.width - columns,
        ..area
    };
    (left, rest)
}

fn cut_right(area: Rect, columns: u16) -> (Rect, Rect) {
    cut_left(area, area.width.saturating_sub(columns))
}

fn put(buf: &mut Buffer, area: Rect, row: u16, line: &Line<'_>) {
    if row < area.height {
        buf.set_line(area.x, area.y + row, line, area.width);
    }
}

fn select(buf: &mut Buffer, area: Rect, row: u16, focused: bool) {
    let line = Rect {
        y: area.y + row,
        height: 1,
        ..area
    };
    buf.set_style(line, if focused { FOCUSED } else { STRONG });
}

fn title_line(note: &Note) -> Line<'_> {
    Line::from(vec![
        Span::styled(note.title.as_str(), ACCENT),
        Span::raw("  "),
        Span::styled(note.path.as_str(), MUTED),
    ])
}

fn row_line(row: &Row) -> Line<'_> {
    match row {
        Row::Up => Line::raw(".."),
        Row::Dir(dir) => Line::styled(format!("{}/", vault::name(dir)), FOLDER),
        Row::Note(path) => Line::raw(vault::name(path)),
        Row::Text(hit) => Line::raw(hit.path.as_str()),
        Row::Hit(path) => {
            let folder = match vault::parent(path) {
                "" => "/",
                folder => folder,
            };
            Line::from(vec![
                Span::raw(view::stem(path)),
                Span::raw("  "),
                Span::styled(folder, MUTED),
            ])
        }
    }
}

fn link_line(link: &NoteLink) -> Line<'_> {
    match &link.path {
        Some(path) => Line::from(vec![
            Span::raw(link.label.as_str()),
            Span::raw("  "),
            Span::styled(path.as_str(), MUTED),
        ]),
        None => Line::styled(format!("{}  missing", link.label), MUTED),
    }
}
