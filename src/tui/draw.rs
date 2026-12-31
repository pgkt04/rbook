use std::ops::Range;

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use super::{ACCENT, Doc, ERROR, FOLDER, MUTED, Row, STRONG, Target, Tui, markdown};
use crate::app::{Find, Screen};
use crate::{vault, view};

const PROMPT: &str = "/ ";
const TEXT_PROMPT: &str = "? ";
const TRAIL_SEP: &str = " › ";
const MORE: &str = "… › ";
const BAR: &str = "▌";
const DIVIDER: &str = "│";
const RULE: &str = "─";
const HINT_GAP: &str = "   ";
const MEASURE: u16 = 92;
// Shorter screens give up the lines that only separate.
const AIRY: u16 = 12;

pub struct Crumb {
    pub columns: Range<u16>,
    pub dir: String,
}

impl Tui {
    pub(super) fn draw(&mut self, frame: &mut Frame) {
        let area = frame.area();
        self.app.resize(u32::from(area.width), None);
        let (rest, hints) = cut_bottom(area, 1);
        let (head, rest) = cut_top(rest, 1);
        let (notice, rest) = cut_top(rest, u16::from(self.app.newer.is_some()));
        let (rule, rest) = cut_top(rest, u16::from(area.height >= AIRY));
        let (body, search) = cut_bottom(rest, u16::from(self.typing));
        let buf = frame.buffer_mut();
        if let Some(version) = &self.app.newer {
            put(
                buf,
                inset(notice, 1),
                0,
                &Line::styled(view::notice(version), MUTED),
            );
        }
        for at in rule.positions() {
            buf[at].set_symbol(RULE).set_style(MUTED);
        }
        self.panes = super::Panes::default();
        self.body(buf, body);
        if let Some(divider) = self.panes.divider
            && !rule.is_empty()
        {
            buf[(divider, rule.y)].set_symbol("┬");
        }
        let mut head = inset(head, 1);
        if let Some(position) = self.position() {
            let (left, corner) = cut_right(head, columns(position.width()));
            put(buf, corner, 0, &Line::styled(position, MUTED));
            head = cut_left(left, left.width.saturating_sub(2)).0;
        }
        self.trail(buf, head);
        put(buf, inset(hints, 1), 0, &self.hints(hints.width.into()));
        if !search.is_empty() {
            let search = inset(search, 1);
            put(buf, search, 0, &self.prompt());
            let typed = columns(PROMPT.width() + self.app.query.width());
            let column = search.x + typed.min(search.width.saturating_sub(1));
            frame.set_cursor_position(Position::new(column, search.y));
        }
    }

    // The folders down to what is shown, each a click away. The start gives way first.
    fn trail(&mut self, buf: &mut Buffer, area: Rect) {
        self.crumbs.clear();
        let mut steps: Vec<_> = view::trail(&self.app)
            .into_iter()
            .map(|step| (step.label, Some(step.path)))
            .collect();
        if let Screen::Graph(scope) = self.app.screen {
            steps = self.graph_trail(scope);
        } else if let Some(note) = self.app.note.as_ref().filter(|_| !self.typing)
            && (self.app.screen == Screen::Note || !self.app.narrow())
        {
            steps = view::steps(&self.app, vault::parent(&note.path))
                .into_iter()
                .map(|step| (step.label, Some(step.path)))
                .collect();
            steps.push((view::stem(&note.path).to_owned(), None));
        }
        let room = usize::from(area.width);
        let wide = |steps: &[(String, Option<String>)]| {
            let labels: usize = steps.iter().map(|(label, _)| label.width()).sum();
            labels + TRAIL_SEP.width() * steps.len().saturating_sub(1)
        };
        let mut from = 0;
        while from + 1 < steps.len()
            && wide(&steps[from..]) + if from > 0 { MORE.width() } else { 0 } > room
        {
            from += 1;
        }
        let mut line = Line::default();
        if from > 0 {
            line.push_span(Span::styled(MORE, MUTED));
        }
        let last = steps.len() - 1;
        for (i, (label, dir)) in steps.into_iter().enumerate().skip(from) {
            let start = columns(line.width());
            let end = start + columns(label.width());
            if let Some(dir) = dir.filter(|_| start < area.width) {
                self.crumbs.push(Crumb {
                    columns: area.x + start..area.x + end.min(area.width),
                    dir,
                });
            }
            line.push_span(Span::styled(label, if i == last { ACCENT } else { MUTED }));
            if i < last {
                line.push_span(Span::styled(TRAIL_SEP, MUTED));
            }
        }
        self.panes.trail = area;
        put(buf, area, 0, &line);
    }

    fn body(&mut self, buf: &mut Buffer, area: Rect) {
        if let Screen::Graph(scope) = self.app.screen {
            let (legend, plot) = cut_top(area, 1);
            self.panes.note = plot;
            self.names = self.graph(buf, inset(legend, 1), scope);
            return;
        }
        if self.app.narrow() {
            if self.list_shown() {
                self.list_pane(buf, area);
            } else {
                self.note_pane(buf, inset(area, 1));
            }
            return;
        }
        if !self.list_shown() {
            let measure = area.width.saturating_sub(2).min(MEASURE);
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
        self.list_pane(buf, list);
        for y in divider.top()..divider.bottom() {
            buf.set_stringn(divider.x, y, DIVIDER, usize::from(divider.width), MUTED);
        }
        self.panes.divider = (!divider.is_empty()).then_some(divider.x);
        let (note, _) = cut_left(inset(rest, 2), MEASURE);
        self.note_pane(buf, note);
    }

    fn list_pane(&mut self, buf: &mut Buffer, area: Rect) {
        self.panes.list = area;
        let (gutter, text) = cut_left(area, 2);
        if self.rows.is_empty() {
            let why = if self.indexing() {
                "Indexing notes…".to_owned()
            } else if self.app.searching() {
                "No matches".to_owned()
            } else {
                format!("No Markdown files in {}", self.app.vault.root().display())
            };
            put(buf, text, 0, &Line::styled(why, MUTED));
            return;
        }
        let focused = self.target() == Target::Rows;
        let height = self.row_height();
        let shown = self
            .row
            .fit(self.rows.len(), usize::from(area.height / height));
        let open = self.app.note.as_ref().map(|note| note.path.as_str());
        for (slot, index) in (0..).zip(shown) {
            let y = slot * height;
            let row = &self.rows[index];
            put(buf, text, y, &row_line(row));
            if let Row::Text(hit) = row {
                put(buf, text, y + 1, &Line::styled(&hit.snippet, MUTED));
            }
            let is_open = matches!(row, Row::Note(path) if Some(path.as_str()) == open);
            let picked = index == self.row.at;
            if picked && focused {
                for line in y..y + height {
                    put(buf, gutter, line, &Line::styled(BAR, ACCENT));
                    let line = Rect::new(area.x, area.y + line, area.width, 1);
                    buf.set_style(line, Style::new().bg(Color::Indexed(8)));
                }
                buf.set_style(Rect::new(text.x, text.y + y, text.width, 1), STRONG);
            } else if is_open || picked && open.is_none() {
                put(buf, gutter, y, &Line::styled(BAR, FOLDER));
                buf.set_style(Rect::new(text.x, text.y + y, text.width, 1), ACCENT);
            }
        }
    }

    fn note_pane(&mut self, buf: &mut Buffer, mut area: Rect) {
        let Some(note) = &self.app.note else {
            put(buf, area, 0, &Line::styled("Pick a note", MUTED));
            return;
        };
        if !note.headed() && note.error.is_none() {
            let (title, rest) = cut_top(area, 2);
            put(buf, title, 0, &Line::styled(&note.title, ACCENT));
            area = rest;
        }
        self.panes.note = area;
        if let Some(error) = &note.error {
            put(buf, area, 0, &Line::styled(error.as_str(), ERROR));
        } else {
            self.document(buf, area);
        }
    }

    fn document(&mut self, buf: &mut Buffer, area: Rect) {
        let Some(note) = &self.app.note else {
            return;
        };
        let doc = match self.doc.take() {
            Some(doc) if doc.width == area.width => doc,
            _ => Doc {
                width: area.width,
                text: markdown::render(&note.source, &note.links, usize::from(area.width)),
            },
        };
        if let Some(line) = self.reveal.take() {
            let row = doc.row_of(&note.source, line);
            self.scroll = row.saturating_sub(super::CONTEXT_ROWS);
        }
        let height = usize::from(area.height);
        let lines = &doc.text.lines;
        self.scroll = self.scroll.min(lines.len().saturating_sub(height));
        for (y, line) in (0..).zip(lines.iter().skip(self.scroll).take(height)) {
            put(buf, area, y, line);
        }
        for spot in &doc.text.spots {
            if Some(spot.link) == self.link
                && let Some(y) = spot.row.checked_sub(self.scroll).filter(|y| *y < height)
            {
                let at = Rect {
                    x: area.x + spot.columns.start,
                    y: area.y + columns(y),
                    width: spot.columns.end - spot.columns.start,
                    height: 1,
                };
                buf.set_style(
                    at.intersection(area),
                    Style::new().add_modifier(Modifier::REVERSED),
                );
            }
        }
        self.doc = Some(doc);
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
        let lines = doc.text.lines.len();
        if self.panes.note.width != doc.width || lines <= height {
            return None;
        }
        Some(format!("{}%", (self.scroll + height) * 100 / lines))
    }

    fn hints(&self, width: usize) -> Line<'static> {
        let can_go_up = !self.app.dir.is_empty();
        let has_note = self.app.note.is_some();
        let has_links = has_note && self.links().next().is_some();
        let sidebar = self.sidebar();
        let split = self.list_shown() || self.app.narrow();
        let other = match self.app.find {
            Find::Names => "search text",
            Find::Text => "search names",
        };
        let hints: &[(&str, &str, bool)] = match self.target() {
            Target::Graph(scope) => &[
                ("arrows", "move", true),
                ("enter", "open", true),
                ("+/-", "zoom", true),
                ("0", "fit", self.app.camera.zoom > 1.),
                (
                    "tab",
                    if scope == crate::graph::Scope::Local {
                        "all notes"
                    } else {
                        "this note"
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
                ("b", "sidebar", sidebar),
                ("q", "quit", true),
            ],
            Target::Doc => &[
                ("enter", "follow", self.link.is_some()),
                ("j/k", "scroll", true),
                ("l", "next link", has_links),
                ("h", "back", true),
                ("v", "graph", true),
                ("/", "names", true),
                ("?", "text", true),
                ("tab", "files", split),
                ("b", "sidebar", sidebar),
                ("q", "quit", true),
            ],
        };
        let mut line = Line::default();
        for (key, label, _) in hints.iter().filter(|(_, _, shown)| *shown) {
            let gap = if line.spans.is_empty() { "" } else { HINT_GAP };
            if line.width() + gap.width() + key.width() + 1 + label.width() + 2 > width {
                break;
            }
            line.push_span(Span::raw(gap));
            line.push_span(Span::styled((*key).to_owned(), FOLDER));
            line.push_span(Span::styled(format!(" {label}"), MUTED));
        }
        line
    }
}

pub(super) fn columns(width: usize) -> u16 {
    u16::try_from(width).unwrap_or(u16::MAX)
}

fn side_width(width: u16) -> u16 {
    (f64::from(width) * view::LIST_BASIS).min(view::LIST_MAX_CH) as u16
}

fn inset(area: Rect, columns: u16) -> Rect {
    let columns = columns.min(area.width / 2);
    Rect {
        x: area.x + columns,
        width: area.width - 2 * columns,
        ..area
    }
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

pub(super) fn cut_right(area: Rect, columns: u16) -> (Rect, Rect) {
    cut_left(area, area.width.saturating_sub(columns))
}

fn put(buf: &mut Buffer, area: Rect, row: u16, line: &Line<'_>) {
    if row < area.height {
        buf.set_line(area.x, area.y + row, line, area.width);
    }
}

fn row_line(row: &Row) -> Line<'_> {
    match row {
        Row::Up => Line::styled("..", MUTED),
        Row::Dir(dir) => Line::from(vec![
            Span::styled("▸ ", MUTED),
            Span::styled(vault::name(dir), FOLDER),
        ]),
        Row::Note(path) => Line::raw(view::stem(path)),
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
