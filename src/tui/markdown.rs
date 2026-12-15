use std::borrow::Cow;
use std::mem;

use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::{ACCENT, CODE, LINK, MUTED, STRONG};

const TAB: &str = "    ";
const MIN_ROOM: usize = 8;
const QUOTE: &str = "│ ";
const INDENT: &str = "  ";
const BULLET: &str = "• ";
const CELL_GAP: &str = " │ ";
const RULE: &str = "─";
const RULE_CROSS: &str = "─┼─";

pub struct Rendered {
    pub lines: Vec<Line<'static>>,
    pub starts: Vec<usize>,
}

pub fn render(source: &str, marks: &[String], width: usize) -> Rendered {
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut writer = Writer {
        marks,
        width,
        lines: Vec::new(),
        starts: Vec::new(),
        at: 0,
        gapped: false,
        frames: Vec::new(),
        styles: Vec::new(),
        pieces: Vec::new(),
        lists: Vec::new(),
        links: Vec::new(),
        raw: None,
        table: Vec::new(),
    };
    for (event, range) in Parser::new_ext(source, options).into_offset_iter() {
        if starts_block(&event) {
            writer.at = range.start;
        }
        writer.event(event);
    }
    writer.flush();
    Rendered {
        lines: writer.lines,
        starts: writer.starts,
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
    code: bool,
}

impl Piece {
    fn new(text: impl Into<String>, style: Style) -> Piece {
        Piece {
            text: text.into(),
            style,
            code: false,
        }
    }

    fn span(self) -> Span<'static> {
        Span::styled(self.text, self.style)
    }
}

struct Frame {
    first: Cow<'static, str>,
    rest: Cow<'static, str>,
    style: Style,
    fresh: bool,
}

impl Frame {
    fn same(prefix: &'static str, style: Style) -> Frame {
        Frame {
            first: Cow::Borrowed(prefix),
            rest: Cow::Borrowed(prefix),
            style,
            fresh: false,
        }
    }

    fn item(marker: String) -> Frame {
        Frame {
            rest: Cow::Owned(" ".repeat(marker.width())),
            first: Cow::Owned(marker),
            style: Style::new(),
            fresh: true,
        }
    }
}

struct Writer<'a> {
    marks: &'a [String],
    width: usize,
    lines: Vec<Line<'static>>,
    starts: Vec<usize>,
    at: usize,
    gapped: bool,
    frames: Vec<Frame>,
    styles: Vec<Style>,
    pieces: Vec<Piece>,
    lists: Vec<Option<u64>>,
    links: Vec<(String, usize)>,
    raw: Option<String>,
    table: Vec<Vec<Vec<Piece>>>,
}

impl Writer<'_> {
    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) | Event::Html(text) => match &mut self.raw {
                Some(raw) => raw.push_str(&text),
                None => self.text(&text),
            },
            Event::Code(text) => {
                let style = self.style().patch(CODE);
                self.pieces.push(Piece {
                    text: text.into_string(),
                    style,
                    code: true,
                });
            }
            Event::InlineHtml(text) => {
                let style = self.style().patch(MUTED);
                self.pieces.push(Piece::new(text.into_string(), style));
            }
            Event::SoftBreak => self.text(" "),
            Event::HardBreak => self.text("\n"),
            Event::Rule => {
                self.gap();
                let rule = RULE.repeat(self.room());
                self.emit(vec![Span::styled(rule, MUTED)]);
            }
            Event::TaskListMarker(done) => self.text(if done { "[x] " } else { "[ ] " }),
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
            Tag::BlockQuote(_) => {
                self.gap();
                self.frames.push(Frame::same(QUOTE, MUTED));
            }
            Tag::CodeBlock(_) | Tag::HtmlBlock => {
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
                let marker = match self.lists.last_mut() {
                    Some(Some(number)) => {
                        let marker = format!("{number}. ");
                        *number += 1;
                        marker
                    }
                    _ => BULLET.to_owned(),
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
            Tag::Table(_) => self.gap(),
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
            TagEnd::Heading(_) => {
                self.flush();
                self.styles.pop();
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                self.frames.pop();
            }
            TagEnd::CodeBlock => {
                self.frames.push(Frame::same(INDENT, Style::new()));
                self.block(CODE);
                self.frames.pop();
            }
            TagEnd::HtmlBlock => self.block(MUTED),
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
                        self.pieces.push(Piece::new(format!(" ({target})"), style));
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
                let cell = marked(mem::take(&mut self.pieces), self.marks);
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
        let style = self.style();
        self.pieces.push(Piece::new(text, style));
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

    fn flush(&mut self) {
        if self.pieces.is_empty() {
            return;
        }
        let pieces = marked(mem::take(&mut self.pieces), self.marks);
        for row in wrap(&pieces, self.room()) {
            self.emit(row);
        }
    }

    fn emit(&mut self, spans: Vec<Span<'static>>) {
        let mut line = Vec::with_capacity(self.frames.len() + spans.len());
        for frame in &mut self.frames {
            let prefix = if mem::take(&mut frame.fresh) {
                frame.first.clone()
            } else {
                frame.rest.clone()
            };
            line.push(Span::styled(prefix, frame.style));
        }
        line.extend(spans);
        self.lines.push(Line::from(line));
        self.starts.push(self.at);
        self.gapped = false;
    }

    fn block(&mut self, style: Style) {
        let Some(text) = self.raw.take() else {
            return;
        };
        let room = self.room();
        for line in text.strip_suffix('\n').unwrap_or(&text).split('\n') {
            let mut rows = Rows::new(room);
            rows.place(line.replace('\t', TAB), style);
            for row in rows.finish() {
                self.emit(row);
            }
        }
    }

    fn rows(&mut self, rows: Vec<Vec<Vec<Piece>>>) {
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        let mut widths = vec![0; columns];
        for row in &rows {
            for (width, cell) in widths.iter_mut().zip(row) {
                *width = (*width).max(cell_width(cell));
            }
        }
        let room = self.room();
        let gaps = CELL_GAP.width() * columns.saturating_sub(1);
        let aligned = widths.iter().sum::<usize>() + gaps <= room;
        for (index, row) in rows.into_iter().enumerate() {
            let last = row.len().saturating_sub(1);
            let mut pieces = Vec::new();
            for (column, cell) in row.into_iter().enumerate() {
                if column > 0 {
                    pieces.push(Piece::new(CELL_GAP, MUTED));
                }
                let pad = widths[column] - cell_width(&cell);
                pieces.extend(cell);
                if aligned && column < last && pad > 0 {
                    pieces.push(Piece::new(" ".repeat(pad), Style::new()));
                }
            }
            if !aligned {
                for row in wrap(&pieces, room) {
                    self.emit(row);
                }
                continue;
            }
            self.emit(pieces.into_iter().map(Piece::span).collect());
            if index == 0 {
                let rule: Vec<String> = widths.iter().map(|width| RULE.repeat(*width)).collect();
                self.emit(vec![Span::styled(rule.join(RULE_CROSS), MUTED)]);
            }
        }
    }
}

fn heading(level: HeadingLevel) -> Style {
    match level {
        HeadingLevel::H1 => ACCENT.add_modifier(Modifier::UNDERLINED),
        HeadingLevel::H2 => ACCENT,
        _ => STRONG,
    }
}

fn cell_width(cell: &[Piece]) -> usize {
    cell.iter().map(|piece| piece.text.width()).sum()
}

fn marked(pieces: Vec<Piece>, marks: &[String]) -> Vec<Piece> {
    if marks.is_empty() {
        return pieces;
    }
    let mut joined: Vec<Piece> = Vec::with_capacity(pieces.len());
    for piece in pieces {
        match joined.last_mut() {
            Some(last) if last.style == piece.style && last.code == piece.code => {
                last.text.push_str(&piece.text);
            }
            _ => joined.push(piece),
        }
    }
    let mut out = Vec::with_capacity(joined.len());
    for piece in joined {
        if piece.code || !piece.text.contains("[[") {
            out.push(piece);
            continue;
        }
        let mut rest = piece.text.as_str();
        while let Some((at, mark)) = marks
            .iter()
            .filter_map(|mark| rest.find(mark.as_str()).map(|at| (at, mark)))
            .min_by_key(|(at, _)| *at)
        {
            if at > 0 {
                out.push(Piece::new(&rest[..at], piece.style));
            }
            out.push(Piece::new(mark.as_str(), piece.style.patch(LINK)));
            rest = &rest[at + mark.len()..];
        }
        if !rest.is_empty() {
            out.push(Piece::new(rest, piece.style));
        }
    }
    out
}

fn wrap(pieces: &[Piece], width: usize) -> Vec<Vec<Span<'static>>> {
    let mut rows = Rows::new(width);
    for piece in pieces {
        for (blank, run) in runs(&piece.text) {
            if !blank {
                rows.word.push((run.to_owned(), piece.style));
                rows.word_width += run.width();
                continue;
            }
            rows.end_word();
            if run.contains('\n') {
                rows.new_line();
            } else {
                rows.space = Some(piece.style);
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
    done: Vec<Vec<Span<'static>>>,
    line: Vec<Span<'static>>,
    used: usize,
    word: Vec<(String, Style)>,
    word_width: usize,
    space: Option<Style>,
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
        } else if let Some(style) = space {
            self.line.push(Span::styled(" ", style));
            self.used += 1;
        }
        for (text, style) in mem::take(&mut self.word) {
            self.place(text, style);
        }
        self.word_width = 0;
    }

    fn place(&mut self, text: String, style: Style) {
        let width = text.width();
        if self.used + width <= self.width {
            self.used += width;
            self.line.push(Span::styled(text, style));
            return;
        }
        let mut part = String::new();
        for ch in text.chars() {
            let ch_width = ch.width().unwrap_or(0);
            if self.used > 0 && self.used + ch_width > self.width {
                if !part.is_empty() {
                    self.line.push(Span::styled(mem::take(&mut part), style));
                }
                self.new_line();
            }
            part.push(ch);
            self.used += ch_width;
        }
        if !part.is_empty() {
            self.line.push(Span::styled(part, style));
        }
    }

    fn new_line(&mut self) {
        self.done.push(mem::take(&mut self.line));
        self.used = 0;
        self.space = None;
    }

    fn finish(mut self) -> Vec<Vec<Span<'static>>> {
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
    use ratatui::style::Color;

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
            ["Title", "", "Some soft and loud code gone.", "", "Deep"]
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
        assert_eq!(style_of(&lines, "Deep"), STRONG);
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
                "  • inner",
                "",
                "1. one",
                "2. two",
                "",
                "• [x] done",
                "• [ ] todo",
            ]
        );
    }

    #[test]
    fn quotes_carry_a_bar_on_every_line() {
        assert_eq!(
            plain("> quoted words go here\n>\n> second\n", 14),
            ["│ quoted words", "│ go here", "│ ", "│ second"]
        );
    }

    #[test]
    fn code_blocks_keep_their_lines_and_indentation() {
        let source = "before\n\n```rust\nfn main() {\n\tlet x = 1;\n\n}\n```\n";
        let lines = render(source, &[], 40).lines;
        assert_eq!(
            text(&lines),
            [
                "before",
                "",
                "  fn main() {",
                "      let x = 1;",
                "  ",
                "  }"
            ]
        );
        assert_eq!(style_of(&lines, "fn main() {"), CODE);
        assert_eq!(
            plain("```\n0123456789abcdef\n```\n", 12),
            ["  0123456789", "  abcdef"]
        );
    }

    #[test]
    fn wikilink_marks_are_styled_but_not_inside_code() {
        let marks = ["[[Other Note]]".to_string()];
        let lines = render("See [[Other Note]] and `[[Other Note]]`.\n", &marks, 60).lines;
        assert_eq!(text(&lines), ["See [[Other Note]] and [[Other Note]]."]);
        let styles: Vec<Style> = lines[0]
            .spans
            .iter()
            .filter(|span| span.content.contains("Other"))
            .map(|span| span.style)
            .collect();
        assert!(styles.contains(&LINK));
        assert!(styles.contains(&CODE));
        assert_eq!(style_of(&lines, "See"), Style::new());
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
        assert_eq!(plain(source, 12), ["a │ long", "head", "wider cell │", "b"]);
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
            1. numbered item that keeps going and going past the edge\n";
        for width in [12, 16, 23, 40] {
            for line in render(source, &[], width).lines {
                assert!(line.width() <= width, "{width}: {line:?}");
            }
        }
    }
}
