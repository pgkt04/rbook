use std::borrow::Cow;
use std::mem;
use std::ops::Range;

use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, Options, Tag, TagEnd,
};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::{ACCENT, CODE, LINK, MUTED, STRONG};
use crate::app::NoteLink;
use crate::doc::{self, Token};

const TAB: &str = "    ";
const MIN_ROOM: usize = 8;
const MIN_COLUMN: usize = 6;
const QUOTE: &str = "▎ ";
const BULLETS: [&str; 3] = ["• ", "◦ ", "▪ "];
const CELL_GAP: &str = " │ ";
const RULE: &str = "─";
const RULE_CROSS: &str = "─┼─";

pub struct Rendered {
    pub lines: Vec<Line<'static>>,
    pub starts: Vec<usize>,
    pub spots: Vec<Spot>,
}

// Where part of a link to a note is drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spot {
    pub row: usize,
    pub columns: Range<u16>,
    pub link: usize,
}

pub fn render(source: &str, links: &[NoteLink], width: usize) -> Rendered {
    let mut writer = Writer {
        notes: links,
        width,
        lines: Vec::new(),
        starts: Vec::new(),
        spots: Vec::new(),
        at: 0,
        gapped: false,
        frames: Vec::new(),
        styles: Vec::new(),
        pieces: Vec::new(),
        lists: Vec::new(),
        links: Vec::new(),
        note: None,
        raw: None,
        lang: String::new(),
        table: Vec::new(),
        aligns: Vec::new(),
    };
    for (token, range) in doc::tokens(source, links, Options::empty()) {
        match token {
            Token::Md(event) => {
                if starts_block(&event) {
                    writer.at = range.start;
                }
                writer.event(event);
            }
            Token::Open(link) => writer.open(link),
            Token::Close => writer.close(),
        }
    }
    writer.flush();
    Rendered {
        lines: writer.lines,
        starts: writer.starts,
        spots: writer.spots,
    }
}

fn starts_block(event: &Event<'_>) -> bool {
    matches!(
        event,
        Event::Rule
            | Event::Start(
                Tag::Paragraph
                    | Tag::Heading { .. }
                    | Tag::CodeBlock(_)
                    | Tag::HtmlBlock
                    | Tag::Item
                    | Tag::TableHead
                    | Tag::TableRow
            )
    )
}

#[derive(Clone)]
struct Piece {
    text: String,
    style: Style,
    link: Option<usize>,
}

impl Piece {
    fn new(text: impl Into<String>, style: Style) -> Piece {
        Piece {
            text: text.into(),
            style,
            link: None,
        }
    }

    fn with(&self, text: impl Into<String>) -> Piece {
        Piece {
            text: text.into(),
            ..*self
        }
    }
}

struct Frame {
    first: Cow<'static, str>,
    rest: Cow<'static, str>,
    style: Style,
    fresh: bool,
}

impl Frame {
    fn quote(style: Style) -> Frame {
        Frame {
            first: Cow::Borrowed(QUOTE),
            rest: Cow::Borrowed(QUOTE),
            style,
            fresh: false,
        }
    }

    fn item(marker: String) -> Frame {
        Frame {
            rest: Cow::Owned(" ".repeat(marker.width())),
            first: Cow::Owned(marker),
            style: Style::new().fg(Color::Cyan),
            fresh: true,
        }
    }
}

struct Writer<'a> {
    notes: &'a [NoteLink],
    width: usize,
    lines: Vec<Line<'static>>,
    starts: Vec<usize>,
    spots: Vec<Spot>,
    at: usize,
    gapped: bool,
    frames: Vec<Frame>,
    styles: Vec<Style>,
    pieces: Vec<Piece>,
    lists: Vec<Option<u64>>,
    links: Vec<(String, usize)>,
    note: Option<usize>,
    raw: Option<String>,
    lang: String,
    table: Vec<Vec<Vec<Piece>>>,
    aligns: Vec<Alignment>,
}

impl Writer<'_> {
    fn open(&mut self, link: usize) {
        if self.notes[link].path.is_some() {
            self.note = Some(link);
            self.nest(LINK);
        } else {
            self.nest(MUTED);
        }
    }

    fn close(&mut self) {
        self.note = None;
        self.styles.pop();
    }

    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) | Event::Html(text) => match &mut self.raw {
                Some(raw) => raw.push_str(&text),
                None => self.text(&text),
            },
            Event::Code(text) => {
                let style = match self.note {
                    Some(_) => self.style(),
                    None => self.style().patch(CODE),
                };
                self.piece(text.into_string(), style);
            }
            Event::InlineHtml(tag) if tag.starts_with("<br") => self.text("\n"),
            Event::InlineHtml(text) => {
                let style = self.style().patch(MUTED);
                self.piece(text.into_string(), style);
            }
            Event::SoftBreak => self.text(" "),
            Event::HardBreak => self.text("\n"),
            Event::Rule => {
                self.gap();
                self.rule();
            }
            Event::TaskListMarker(done) => {
                let (mark, style) = if done {
                    ("✓ ", Style::new().fg(Color::Green))
                } else {
                    ("☐ ", MUTED)
                };
                match self.frames.last_mut().filter(|frame| frame.fresh) {
                    Some(frame) => {
                        frame.first = Cow::Borrowed(mark);
                        frame.style = style;
                    }
                    None => self.piece(mark, style),
                }
            }
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => self.gap(),
            Tag::Heading { level, .. } => {
                self.gap();
                self.nest(heading(level));
            }
            Tag::BlockQuote(kind) => {
                self.gap();
                let callout = kind.map(callout);
                let style = callout.map_or(MUTED, |(_, color)| Style::new().fg(color));
                self.frames.push(Frame::quote(style));
                if let Some((name, _)) = callout {
                    self.piece(name, style.patch(STRONG));
                    self.flush();
                    self.gapped = true;
                }
            }
            Tag::CodeBlock(kind) => {
                self.gap();
                self.raw = Some(String::new());
                self.lang = match &kind {
                    CodeBlockKind::Fenced(info) => {
                        info.split([' ', ',']).next().unwrap_or("").to_owned()
                    }
                    CodeBlockKind::Indented => String::new(),
                };
            }
            Tag::HtmlBlock => {
                self.gap();
                self.raw = Some(String::new());
            }
            Tag::List(first) => {
                self.flush();
                if self.lists.is_empty() {
                    self.gap();
                }
                self.lists.push(first);
            }
            Tag::Item => {
                self.flush();
                let depth = self.lists.len().saturating_sub(1);
                let marker = match self.lists.last_mut() {
                    Some(Some(number)) => {
                        let marker = format!("{number}. ");
                        *number += 1;
                        marker
                    }
                    _ => BULLETS[depth % BULLETS.len()].to_owned(),
                };
                self.frames.push(Frame::item(marker));
            }
            Tag::Emphasis => self.nest(Style::new().add_modifier(Modifier::ITALIC)),
            Tag::Strong => self.nest(STRONG),
            Tag::Strikethrough => self.nest(Style::new().add_modifier(Modifier::CROSSED_OUT)),
            Tag::Link { dest_url, .. } => {
                self.links.push((dest_url.into_string(), self.pieces.len()));
                self.nest(LINK);
            }
            Tag::Image { .. } => {
                self.nest(MUTED);
                self.text("[image: ");
            }
            Tag::Table(aligns) => {
                self.gap();
                self.aligns = aligns;
            }
            Tag::TableHead => {
                self.table.push(Vec::new());
                self.nest(STRONG);
            }
            Tag::TableRow => self.table.push(Vec::new()),
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => self.flush(),
            TagEnd::Heading(level) => {
                self.flush();
                self.styles.pop();
                if level == HeadingLevel::H1 {
                    self.rule();
                }
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                self.frames.pop();
            }
            TagEnd::CodeBlock => self.code(),
            TagEnd::HtmlBlock => self.html(),
            TagEnd::List(_) => {
                self.flush();
                self.lists.pop();
            }
            TagEnd::Item => {
                self.flush();
                if self.frames.last().is_some_and(|frame| frame.fresh) {
                    self.emit(Vec::new());
                }
                self.frames.pop();
            }
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => {
                self.styles.pop();
            }
            TagEnd::Link => {
                self.styles.pop();
                if let Some((target, from)) = self.links.pop() {
                    let label: String = self.pieces[from..]
                        .iter()
                        .map(|piece| piece.text.as_str())
                        .collect();
                    if target.contains("://") && label != target {
                        let style = self.style().patch(MUTED);
                        self.piece(format!(" ({target})"), style);
                    }
                }
            }
            TagEnd::Image => {
                self.text("]");
                self.styles.pop();
            }
            TagEnd::TableHead => {
                self.styles.pop();
            }
            TagEnd::TableCell => {
                let cell = mem::take(&mut self.pieces);
                if let Some(row) = self.table.last_mut() {
                    row.push(cell);
                }
            }
            TagEnd::Table => {
                let rows = mem::take(&mut self.table);
                self.rows(rows);
            }
            _ => {}
        }
    }

    fn style(&self) -> Style {
        self.styles.last().copied().unwrap_or_default()
    }

    fn nest(&mut self, style: Style) {
        self.styles.push(self.style().patch(style));
    }

    fn text(&mut self, text: &str) {
        self.piece(text, self.style());
    }

    fn piece(&mut self, text: impl Into<String>, style: Style) {
        self.pieces.push(Piece {
            text: text.into(),
            style,
            link: self.note,
        });
    }

    fn room(&self) -> usize {
        let used: usize = self.frames.iter().map(|frame| frame.rest.width()).sum();
        self.width.saturating_sub(used).max(MIN_ROOM)
    }

    fn gap(&mut self) {
        self.flush();
        let marker_waits = self.frames.iter().any(|frame| frame.fresh);
        if marker_waits || self.gapped || self.lines.is_empty() {
            return;
        }
        let before = self.starts.last().copied();
        self.emit(Vec::new());
        if let (Some(start), Some(before)) = (self.starts.last_mut(), before) {
            *start = before;
        }
        self.gapped = true;
    }

    fn rule(&mut self) {
        let rule = RULE.repeat(self.room());
        self.emit(vec![Piece::new(rule, MUTED)]);
    }

    fn flush(&mut self) {
        if self.pieces.is_empty() {
            return;
        }
        let pieces = mem::take(&mut self.pieces);
        for row in wrap(&pieces, self.room()) {
            self.emit(row);
        }
    }

    fn emit(&mut self, pieces: Vec<Piece>) {
        let mut line = Vec::with_capacity(self.frames.len() + pieces.len());
        let mut column = 0;
        for frame in &mut self.frames {
            let prefix = if mem::take(&mut frame.fresh) {
                frame.first.clone()
            } else {
                frame.rest.clone()
            };
            column += prefix.width();
            line.push(Span::styled(prefix, frame.style));
        }
        let row = self.lines.len();
        for piece in pieces {
            let from = column as u16;
            column += piece.text.width();
            if let Some(link) = piece.link {
                match self.spots.last_mut() {
                    Some(last) if (last.row, last.link, last.columns.end) == (row, link, from) => {
                        last.columns.end = column as u16;
                    }
                    _ => self.spots.push(Spot {
                        row,
                        columns: from..column as u16,
                        link,
                    }),
                }
            }
            line.push(Span::styled(piece.text, piece.style));
        }
        self.lines.push(Line::from(line));
        self.starts.push(self.at);
        self.gapped = false;
    }

    fn html(&mut self) {
        let room = self.room();
        for line in self.raw.take().unwrap_or_default().lines() {
            for row in chop(line, MUTED, room) {
                self.emit(row);
            }
        }
    }

    fn code(&mut self) {
        let text = self.raw.take().unwrap_or_default();
        let room = self.room();
        let inner = room - 4;
        let mut lang = mem::take(&mut self.lang);
        while lang.width() + 5 > room {
            lang.pop();
        }
        let top = if lang.is_empty() {
            format!("╭{}╮", RULE.repeat(room - 2))
        } else {
            let rest = RULE.repeat(room - 5 - lang.width());
            format!("╭─ {lang} {rest}╮")
        };
        self.emit(vec![Piece::new(top, MUTED)]);
        for line in text.strip_suffix('\n').unwrap_or(&text).split('\n') {
            for mut row in chop(&line.replace('\t', TAB), CODE, inner) {
                let pad = inner - row.iter().map(|piece| piece.text.width()).sum::<usize>();
                row.insert(0, Piece::new("│ ", MUTED));
                row.push(Piece::new(format!("{} │", " ".repeat(pad)), MUTED));
                self.emit(row);
            }
        }
        let bottom = format!("╰{}╯", RULE.repeat(room - 2));
        self.emit(vec![Piece::new(bottom, MUTED)]);
    }

    fn rows(&mut self, rows: Vec<Vec<Vec<Piece>>>) {
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        let mut widths = vec![1; columns];
        for row in &rows {
            for (width, cell) in widths.iter_mut().zip(row) {
                *width = (*width).max(cell_width(cell));
            }
        }
        let gaps = CELL_GAP.width() * columns.saturating_sub(1);
        let Some(room) = self
            .room()
            .checked_sub(gaps)
            .filter(|room| *room >= columns * MIN_COLUMN || widths.iter().sum::<usize>() <= *room)
        else {
            return self.records(rows);
        };
        let tight = squeeze(&mut widths, room);
        let rule: Vec<String> = widths.iter().map(|width| RULE.repeat(*width)).collect();
        let rule = Piece::new(rule.join(RULE_CROSS), MUTED);
        let last = rows.len() - 1;
        for (index, row) in rows.into_iter().enumerate() {
            let mut cells: Vec<_> = row
                .iter()
                .zip(&widths)
                .map(|(cell, width)| wrap(cell, *width).into_iter())
                .collect();
            let tall = cells.iter().map(|cell| cell.len()).max().unwrap_or(1);
            for _ in 0..tall {
                let mut line = Vec::new();
                for (column, cell) in cells.iter_mut().enumerate() {
                    if column > 0 {
                        line.push(Piece::new(CELL_GAP, MUTED));
                    }
                    let text = cell.next().unwrap_or_default();
                    let spare = widths[column] - cell_width(&text);
                    let before = match self.aligns.get(column) {
                        Some(Alignment::Right) => spare,
                        Some(Alignment::Center) => spare / 2,
                        _ => 0,
                    };
                    let pad = |n: usize| Piece::new(" ".repeat(n), Style::new());
                    line.push(pad(before));
                    line.extend(text);
                    if column + 1 < columns {
                        line.push(pad(spare - before));
                    }
                }
                self.emit(line);
            }
            if index == 0 || tight && index < last {
                self.emit(vec![rule.clone()]);
            }
        }
    }

    // A table with no room for its columns reads as one short list per row.
    fn records(&mut self, rows: Vec<Vec<Vec<Piece>>>) {
        let mut rows = rows.into_iter();
        let heads = rows.next().unwrap_or_default();
        for (index, row) in rows.enumerate() {
            if index > 0 {
                self.rule();
            }
            for (column, cell) in row.into_iter().enumerate() {
                let mut line = heads.get(column).cloned().unwrap_or_default();
                if !line.is_empty() {
                    line.push(Piece::new(": ", MUTED));
                }
                line.extend(cell);
                for row in wrap(&line, self.room()) {
                    self.emit(row);
                }
            }
        }
    }
}

// Shrinks the widest columns until the row fits; narrow ones keep their words whole.
fn squeeze(widths: &mut [usize], room: usize) -> bool {
    if widths.iter().sum::<usize>() <= room {
        return false;
    }
    let mut order: Vec<_> = (0..widths.len()).collect();
    order.sort_by_key(|&i| widths[i]);
    let mut left = room;
    for (done, &i) in order.iter().enumerate() {
        widths[i] = widths[i].min(left / (order.len() - done));
        left -= widths[i];
    }
    true
}

fn heading(level: HeadingLevel) -> Style {
    match level {
        HeadingLevel::H1 | HeadingLevel::H2 => ACCENT,
        HeadingLevel::H3 => STRONG.fg(Color::Blue),
        _ => STRONG,
    }
}

fn callout(kind: BlockQuoteKind) -> (&'static str, Color) {
    match kind {
        BlockQuoteKind::Note => ("Note", Color::Blue),
        BlockQuoteKind::Tip => ("Tip", Color::Green),
        BlockQuoteKind::Important => ("Important", Color::Magenta),
        BlockQuoteKind::Warning => ("Warning", Color::Yellow),
        BlockQuoteKind::Caution => ("Caution", Color::Red),
    }
}

fn cell_width(cell: &[Piece]) -> usize {
    cell.iter().map(|piece| piece.text.width()).sum()
}

fn chop(line: &str, style: Style, width: usize) -> Vec<Vec<Piece>> {
    let mut rows = Rows::new(width);
    rows.place(&Piece::new(line, style));
    rows.finish()
}

fn wrap(pieces: &[Piece], width: usize) -> Vec<Vec<Piece>> {
    let mut rows = Rows::new(width);
    for piece in pieces {
        for (blank, run) in runs(&piece.text) {
            if !blank {
                rows.word.push(piece.with(run));
                rows.word_width += run.width();
                continue;
            }
            rows.end_word();
            if run.contains('\n') {
                rows.new_line();
            } else {
                rows.space = Some(piece.with(" "));
            }
        }
    }
    rows.finish()
}

fn runs(text: &str) -> impl Iterator<Item = (bool, &str)> {
    let mut rest = text;
    std::iter::from_fn(move || {
        let blank = rest.chars().next()?.is_whitespace();
        let end = rest
            .find(|ch: char| ch.is_whitespace() != blank)
            .unwrap_or(rest.len());
        let (run, tail) = rest.split_at(end);
        rest = tail;
        Some((blank, run))
    })
}

struct Rows {
    width: usize,
    done: Vec<Vec<Piece>>,
    line: Vec<Piece>,
    used: usize,
    word: Vec<Piece>,
    word_width: usize,
    space: Option<Piece>,
}

impl Rows {
    fn new(width: usize) -> Rows {
        Rows {
            width,
            done: Vec::new(),
            line: Vec::new(),
            used: 0,
            word: Vec::new(),
            word_width: 0,
            space: None,
        }
    }

    fn end_word(&mut self) {
        if self.word.is_empty() {
            return;
        }
        let space = self.space.take().filter(|_| self.used > 0);
        let needed = self.word_width + usize::from(space.is_some());
        if self.used > 0 && self.used + needed > self.width {
            self.new_line();
        } else if let Some(space) = space {
            self.line.push(space);
            self.used += 1;
        }
        for piece in mem::take(&mut self.word) {
            self.place(&piece);
        }
        self.word_width = 0;
    }

    fn place(&mut self, piece: &Piece) {
        let width = piece.text.width();
        if self.used + width <= self.width {
            self.used += width;
            self.line.push(piece.clone());
            return;
        }
        let mut part = String::new();
        for ch in piece.text.chars() {
            let ch_width = ch.width().unwrap_or(0);
            if self.used > 0 && self.used + ch_width > self.width {
                if !part.is_empty() {
                    self.line.push(piece.with(mem::take(&mut part)));
                }
                self.new_line();
            }
            part.push(ch);
            self.used += ch_width;
        }
        if !part.is_empty() {
            self.line.push(piece.with(part));
        }
    }

    fn new_line(&mut self) {
        self.done.push(mem::take(&mut self.line));
        self.used = 0;
        self.space = None;
    }

    fn finish(mut self) -> Vec<Vec<Piece>> {
        self.end_word();
        if !self.line.is_empty() || self.done.is_empty() {
            self.done.push(self.line);
        }
        self.done
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::tests::linked;

    fn text(lines: &[Line<'_>]) -> Vec<String> {
        lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect()
    }

    fn plain(source: &str, width: usize) -> Vec<String> {
        text(&render(source, &[], width).lines)
            .into_iter()
            .map(|line| match line.trim_end() {
                "▎" => "▎ ".to_owned(),
                line => line.to_owned(),
            })
            .collect()
    }

    fn style_of(lines: &[Line<'_>], content: &str) -> Style {
        lines
            .iter()
            .flat_map(|line| &line.spans)
            .find(|span| span.content == content)
            .map(|span| span.style)
            .unwrap_or_else(|| panic!("no span {content:?} in {:?}", text(lines)))
    }

    #[test]
    fn headings_and_inline_styles_lose_their_markers() {
        let lines = render(
            "# Title\n\nSome *soft* and **loud** `code` ~~gone~~.\n\n### Deep\n",
            &[],
            60,
        )
        .lines;
        assert_eq!(
            text(&lines),
            [
                "Title",
                &RULE.repeat(60),
                "",
                "Some soft and loud code gone.",
                "",
                "Deep"
            ]
        );
        let title = style_of(&lines, "Title");
        assert!(title.add_modifier.contains(Modifier::BOLD));
        assert_eq!(title.fg, Some(Color::Cyan));
        assert!(
            style_of(&lines, "soft")
                .add_modifier
                .contains(Modifier::ITALIC)
        );
        assert!(
            style_of(&lines, "loud")
                .add_modifier
                .contains(Modifier::BOLD)
        );
        assert_eq!(style_of(&lines, "code"), CODE);
        assert!(
            style_of(&lines, "gone")
                .add_modifier
                .contains(Modifier::CROSSED_OUT)
        );
        assert_eq!(style_of(&lines, "Deep"), heading(HeadingLevel::H3));
    }

    #[test]
    fn paragraphs_wrap_at_words_and_split_overlong_words() {
        let lines = plain("one two three four five six seven\n", 12);
        assert_eq!(lines, ["one two", "three four", "five six", "seven"]);
        let lines = plain("abcdefghijklmnopqrstuvwxyz end\n", 10);
        assert_eq!(lines, ["abcdefghij", "klmnopqrst", "uvwxyz end"]);
        let lines = plain("日本語のテキストです\n", 8);
        assert_eq!(lines, ["日本語の", "テキスト", "です"]);
    }

    #[test]
    fn a_word_made_of_two_styles_stays_whole() {
        let lines = plain("aaaa bb**cc**dd\n", 8);
        assert_eq!(lines, ["aaaa", "bbccdd"]);
    }

    #[test]
    fn lists_nest_number_and_hang_their_wrapped_lines() {
        let source = "- first item wraps here\n- second\n  - inner\n\n1. one\n2. two\n\n- [x] done\n- [ ] todo\n";
        assert_eq!(
            plain(source, 14),
            [
                "• first item",
                "  wraps here",
                "• second",
                "  ◦ inner",
                "",
                "1. one",
                "2. two",
                "",
                "✓ done",
                "☐ todo",
            ]
        );
    }

    #[test]
    fn quotes_carry_a_bar_on_every_line() {
        assert_eq!(
            plain("> quoted words go here\n>\n> second\n", 14),
            ["▎ quoted words", "▎ go here", "▎ ", "▎ second"]
        );
    }

    #[test]
    fn callouts_are_named_above_their_text() {
        assert_eq!(plain("> [!WARNING]\n> hot\n", 14), ["▎ Warning", "▎ hot"]);
    }

    #[test]
    fn code_blocks_keep_their_lines_and_indentation_in_a_box() {
        let source = "before\n\n```rust\nfn main() {\n\tlet x = 1;\n\n}\n```\n";
        let lines = render(source, &[], 22).lines;
        assert_eq!(
            text(&lines),
            [
                "before",
                "",
                "╭─ rust ─────────────╮",
                "│ fn main() {        │",
                "│     let x = 1;     │",
                "│                    │",
                "│ }                  │",
                "╰────────────────────╯",
            ]
        );
        assert_eq!(style_of(&lines, "fn main() {"), CODE);
        assert_eq!(
            plain("```\n0123456789abcdef\n```\n", 14),
            [
                "╭────────────╮",
                "│ 0123456789 │",
                "│ abcdef     │",
                "╰────────────╯"
            ]
        );
    }

    #[test]
    fn note_links_report_where_they_are_drawn_across_wrapped_rows() {
        let source = "- see [[Moon|the big moon]] now\n- [[gone]] `[[a]]`\n";
        let links = linked(source);
        let rendered = render(source, &links, 14);
        assert_eq!(
            text(&rendered.lines),
            ["• see the big", "  moon now", "• gone [[a]]"]
        );
        let spot = |row, columns| Spot {
            row,
            columns,
            link: 0,
        };
        assert_eq!(rendered.spots, [spot(0, 6..13), spot(1, 2..6)]);
        assert_eq!(style_of(&rendered.lines, "moon"), LINK);
        assert_eq!(style_of(&rendered.lines, "gone"), MUTED);
        assert_eq!(style_of(&rendered.lines, "[[a]]"), CODE);
    }

    #[test]
    fn links_show_where_they_go_when_that_is_a_url() {
        let lines = render(
            "[site](https://example.com) [note](other.md) <https://example.org>\n",
            &[],
            80,
        )
        .lines;
        assert_eq!(
            text(&lines),
            ["site (https://example.com) note https://example.org"]
        );
        assert_eq!(style_of(&lines, "site"), LINK);
        assert_eq!(style_of(&lines, "note"), LINK);
    }

    #[test]
    fn tables_align_when_they_fit_and_wrap_when_they_do_not() {
        let source = "| a | long head |\n|---|---|\n| wider cell | b |\n";
        assert_eq!(
            plain(source, 40),
            [
                "a          │ long head",
                "───────────┼──────────",
                "wider cell │ b"
            ]
        );
        assert_eq!(
            plain(source, 17),
            [
                "a       │ long   ",
                "        │ head   ",
                "────────┼────────",
                "wider   │ b",
                "cell    │ "
            ]
            .map(|line| line.trim_end().to_owned())
        );
        assert_eq!(plain(source, 12), ["a: wider", "cell", "long head: b"]);
    }

    #[test]
    fn rules_images_and_html_stay_visible() {
        assert_eq!(
            plain("a\n\n---\n\n![alt text](pic.png)\n\n<div>raw</div>\n", 10),
            [
                "a",
                "",
                "──────────",
                "",
                "[image:",
                "alt text]",
                "",
                "<div>raw</",
                "div>"
            ]
        );
    }

    #[test]
    fn every_line_knows_where_its_block_starts_in_the_source() {
        let source = "# Title\n\nfirst paragraph wraps\nonto more lines\n\n- one\n- two\n";
        let rendered = render(source, &[], 12);
        let starts: Vec<&str> = rendered
            .starts
            .iter()
            .map(|start| source[*start..].lines().next().unwrap_or(""))
            .collect();
        assert_eq!(
            text(&rendered.lines),
            [
                "Title",
                "────────────",
                "",
                "first",
                "paragraph",
                "wraps onto",
                "more lines",
                "",
                "• one",
                "• two"
            ]
        );
        assert_eq!(
            starts,
            [
                "# Title",
                "# Title",
                "# Title",
                "first paragraph wraps",
                "first paragraph wraps",
                "first paragraph wraps",
                "first paragraph wraps",
                "first paragraph wraps",
                "- one",
                "- two"
            ]
        );
    }

    #[test]
    fn no_line_is_wider_than_the_pane() {
        let source = "# A fairly long heading for a small pane\n\n\
            > - nested **quote** list item with `inline code` inside it\n\n\
            1. numbered item that keeps going and going past the edge\n\n\
            ```python\nprint('a long line of code')\n```\n\n\
            | one | two words | three |\n|---|--:|:-:|\n| a longer cell | b | c |\n";
        for width in [12, 16, 23, 40] {
            for line in render(source, &[], width).lines {
                assert!(line.width() <= width, "{width}: {line:?}");
            }
        }
    }
}
