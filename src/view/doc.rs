use std::ops::Range;
use std::vec::IntoIter;

use pulldown_cmark::{BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag};
use tern_sdk::ui::html::{self, El};
use tern_sdk::ui::{self, Node};

use super::Msg;
use crate::app::{Note, NoteLink};
use crate::doc::{self, Token};

pub const STYLE: &str = include_str!("doc.css");

const INLINE: &str = "rbook.inline";

// A host opens the links of its own Markdown itself and never tells the program.
// So the blocks that link to notes are built here, where a link can be a click,
// and the host draws all the others.
pub fn body(note: &Note) -> Node<Msg> {
    let source = note.source.as_str();
    let mut page = Page {
        defs: definitions(source),
        note,
    };
    let mut body = html::div().key("doc").role("rbook.doc");
    let mut plain: Option<Range<usize>> = None;
    let mut block = Vec::new();
    let mut depth = 0usize;
    for (token, range) in doc::tokens(source, &note.links, Options::ENABLE_MATH) {
        match token {
            Token::Open(_) | Token::Md(Event::Start(_)) => depth += 1,
            Token::Close | Token::Md(Event::End(_)) => depth -= 1,
            Token::Md(_) => {}
        }
        block.push((token, range.clone()));
        if depth > 0 {
            continue;
        }
        let tokens = std::mem::take(&mut block);
        if tokens.iter().any(|(t, _)| matches!(t, Token::Open(_))) {
            if let Some(range) = plain.take() {
                body = body.child(page.host(&source[range]));
            }
            body = body.children(page.build(tokens));
        } else {
            let from = plain.map_or(range.start, |plain| plain.start);
            plain = Some(from..range.end);
        }
    }
    if let Some(range) = plain {
        body = body.child(page.host(&source[range]));
    }
    body.into()
}

// A slice of the source loses the link definitions that stand elsewhere in it.
fn definitions(source: &str) -> String {
    if !source.contains("]:") {
        return String::new();
    }
    let parser = Parser::new(source);
    let mut spans: Vec<_> = parser
        .reference_definitions()
        .iter()
        .map(|(_, def)| def.span.clone())
        .collect();
    spans.sort_unstable_by_key(|span| span.start);
    spans
        .into_iter()
        .map(|span| format!("\n\n{}", source[span].trim_end()))
        .collect()
}

struct Page<'a> {
    note: &'a Note,
    defs: String,
}

enum Kid {
    Text(String),
    Node(Node<Msg>),
}

type Tokens<'a> = IntoIter<(Token<'a>, Range<usize>)>;

impl Page<'_> {
    fn host(&self, source: &str) -> Node<Msg> {
        ui::md(format!("{source}{}", self.defs)).into()
    }

    // Pictures and formulas are the host's to draw, from the source as it stands.
    fn inline(&self, source: &str) -> Kid {
        let source = format!("{source}{}", self.defs);
        Kid::Node(ui::md(source).role(INLINE).into())
    }

    fn build(&mut self, tokens: Vec<(Token<'_>, Range<usize>)>) -> Vec<Node<Msg>> {
        self.kids(&mut tokens.into_iter())
            .into_iter()
            .map(|kid| match kid {
                Kid::Text(text) => html::p(text).into(),
                Kid::Node(node) => node,
            })
            .collect()
    }

    // Everything up to the end of the element whose start was just read.
    fn kids(&mut self, tokens: &mut Tokens<'_>) -> Vec<Kid> {
        let mut kids = Vec::new();
        while let Some((token, range)) = tokens.next() {
            match token {
                Token::Close | Token::Md(Event::End(_)) => break,
                Token::Open(link) => {
                    let label = self.kids(tokens);
                    kids.push(Kid::Node(link_to(&self.note.links[link], label)));
                }
                Token::Md(Event::Start(tag)) => {
                    let kid = self.element(tag, &range, tokens);
                    kids.push(kid);
                }
                Token::Md(event) => self.leaf(event, &range, &mut kids),
            }
        }
        kids
    }

    fn leaf(&self, event: Event<'_>, range: &Range<usize>, kids: &mut Vec<Kid>) {
        match event {
            Event::Text(text) => prose(&text, kids),
            Event::SoftBreak => push_text(kids, " "),
            Event::HardBreak => kids.push(line_break()),
            Event::InlineHtml(tag) if tag.starts_with("<br") => kids.push(line_break()),
            Event::InlineHtml(tag) | Event::Html(tag) => push_text(kids, &tag),
            Event::Code(code) => kids.push(Kid::Node(html::code(code.into_string()).into())),
            Event::InlineMath(_) | Event::DisplayMath(_) => {
                kids.push(self.inline(&self.note.source[range.clone()]));
            }
            Event::TaskListMarker(done) => {
                let (class, mark) = if done {
                    ("rb-task done", "✓")
                } else {
                    ("rb-task", "")
                };
                kids.push(Kid::Node(html::span(mark).class(class).into()));
            }
            Event::Rule => kids.push(Kid::Node(html::hr().into())),
            _ => {}
        }
    }

    fn element(&mut self, tag: Tag<'_>, range: &Range<usize>, tokens: &mut Tokens<'_>) -> Kid {
        let el = match tag {
            Tag::Paragraph => "p",
            Tag::Heading { level, .. } => match level {
                HeadingLevel::H1 => "h1",
                HeadingLevel::H2 => "h2",
                HeadingLevel::H3 => "h3",
                _ => "h4",
            },
            Tag::Emphasis => "em",
            Tag::Strong => "strong",
            Tag::Strikethrough => "del",
            Tag::BlockQuote(kind) => {
                let kids = self.kids(tokens);
                let mut quote = html::blockquote();
                if let Some((class, name)) = kind.map(callout) {
                    quote = quote
                        .class(format!("rb-callout {class}"))
                        .child(html::strong(name));
                }
                return Kid::Node(fill(quote, kids));
            }
            Tag::CodeBlock(kind) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(lang) => lang.into_string(),
                    CodeBlockKind::Indented => String::new(),
                };
                let code = raw(tokens);
                let fence = "`".repeat(longest_run(&code).max(2) + 1);
                return Kid::Node(ui::md(format!("{fence}{lang}\n{code}{fence}")).into());
            }
            Tag::HtmlBlock => return Kid::Node(ui::md(raw(tokens)).into()),
            Tag::List(first) => return Kid::Node(self.list(first, tokens)),
            Tag::Table(_) => return Kid::Node(self.table(tokens)),
            Tag::Link { dest_url, .. } => return page_link(&words(tokens), &dest_url),
            Tag::Image { .. } => {
                words(tokens);
                return self.inline(&self.note.source[range.clone()]);
            }
            _ => "div",
        };
        Kid::Node(fill(html::el(el), self.kids(tokens)))
    }

    fn list(&mut self, first: Option<u64>, tokens: &mut Tokens<'_>) -> Node<Msg> {
        let mut number = first;
        let mut list = if first.is_some() {
            html::ol()
        } else {
            html::ul()
        };
        while let Some((Token::Md(Event::Start(Tag::Item)), _)) = tokens.next() {
            let mut item = html::el("li");
            if let Some(n) = &mut number {
                item = item.attr("data-n", format!("{n}."));
                *n += 1;
            }
            list = list.child(fill(item, self.kids(tokens)));
        }
        list.into()
    }

    fn table(&mut self, tokens: &mut Tokens<'_>) -> Node<Msg> {
        let mut head = html::thead();
        let mut rows = html::tbody();
        while let Some((Token::Md(Event::Start(tag)), _)) = tokens.next() {
            let heads = matches!(tag, Tag::TableHead);
            let mut row = html::tr();
            while let Some((Token::Md(Event::Start(_)), _)) = tokens.next() {
                let cell = html::el(if heads { "th" } else { "td" });
                row = row.child(fill(cell, self.kids(tokens)));
            }
            if heads {
                head = head.child(row);
            } else {
                rows = rows.child(row);
            }
        }
        let table = html::table().child(head).child(rows);
        html::div().class("rb-table").child(table).into()
    }
}

// Markdown leaves a bare address as text; readers expect to open it.
fn prose(text: &str, kids: &mut Vec<Kid>) {
    let mut rest = text;
    while let Some(at) = rest.find("https://").or_else(|| rest.find("http://")) {
        let tail = &rest[at..];
        let end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | ')' | ']'))
            .unwrap_or(tail.len());
        let url = tail[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', '\'']);
        push_text(kids, &rest[..at]);
        kids.push(page_link(url, url));
        rest = &tail[url.len()..];
    }
    push_text(kids, rest);
}

// The host opens these, as it does the links of its own Markdown.
fn page_link(label: &str, url: &str) -> Kid {
    let span = ui::span(label);
    let span = if url.starts_with('#') {
        span
    } else {
        span.href(url)
    };
    Kid::Node(ui::text(vec![span]).role(INLINE).into())
}

// The text up to the end of the element whose start was just read.
fn words(tokens: &mut Tokens<'_>) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for (token, _) in tokens {
        match token {
            Token::Md(Event::Text(text) | Event::Code(text)) => out.push_str(&text),
            Token::Md(Event::SoftBreak | Event::HardBreak) => out.push(' '),
            Token::Open(_) | Token::Md(Event::Start(_)) => depth += 1,
            Token::Close | Token::Md(Event::End(_)) if depth == 0 => break,
            Token::Close | Token::Md(Event::End(_)) => depth -= 1,
            Token::Md(_) => {}
        }
    }
    out
}

fn raw(tokens: &mut Tokens<'_>) -> String {
    let mut out = String::new();
    for (token, _) in tokens {
        match token {
            Token::Md(Event::Text(text) | Event::Html(text)) => out.push_str(&text),
            _ => break,
        }
    }
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

fn longest_run(code: &str) -> usize {
    code.split(|c| c != '`').map(str::len).max().unwrap_or(0)
}

fn callout(kind: BlockQuoteKind) -> (&'static str, &'static str) {
    match kind {
        BlockQuoteKind::Note => ("note", "Note"),
        BlockQuoteKind::Tip => ("tip", "Tip"),
        BlockQuoteKind::Important => ("important", "Important"),
        BlockQuoteKind::Warning => ("warning", "Warning"),
        BlockQuoteKind::Caution => ("caution", "Caution"),
    }
}

fn link_to(link: &NoteLink, label: Vec<Kid>) -> Node<Msg> {
    let el = match &link.path {
        Some(path) => html::el("span")
            .class("rb-link")
            .attr("role", "link")
            .title(path.as_str())
            .on_click(Msg::OpenNote(path.clone())),
        None => html::el("span")
            .class("rb-gone")
            .title(format!("No note called {}", link.to.target)),
    };
    fill(el, label)
}

fn line_break() -> Kid {
    Kid::Node(html::span("").class("rb-br").into())
}

fn push_text(kids: &mut Vec<Kid>, text: &str) {
    if text.is_empty() {
        return;
    }
    if let Some(Kid::Text(last)) = kids.last_mut() {
        last.push_str(text);
    } else {
        kids.push(Kid::Text(text.to_owned()));
    }
}

fn fill(mut el: El<Msg>, kids: Vec<Kid>) -> Node<Msg> {
    let mut first = true;
    for kid in kids {
        el = match kid {
            Kid::Text(text) if first => el.text(text),
            Kid::Text(text) => el.child(html::span(text)),
            Kid::Node(node) => el.child(node),
        };
        first = false;
    }
    el.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::tests::linked;

    fn outline(node: &Node<Msg>) -> String {
        let prop = |name: &str| node.props().get(name).and_then(|v| v.as_str());
        let kids: String = node.child_nodes().iter().map(outline).collect();
        match (node.kind(), prop("tag")) {
            ("md", _) => format!("md{:?}", prop("text").unwrap_or("")),
            ("text", _) => format!("page({})", node.props()["spans"]),
            (_, tag) => {
                let class = prop("class").map(|c| format!(".{c}")).unwrap_or_default();
                let text = prop("text").unwrap_or("");
                format!("<{}{class}>{text}{kids}</>", tag.unwrap_or("?"))
            }
        }
    }

    fn shown(source: &str) -> String {
        let node = body(&Note {
            path: "n.md".into(),
            title: "n".into(),
            source: source.into(),
            links: linked(source),
            error: None,
            line: None,
        });
        node.child_nodes().iter().map(outline).collect()
    }

    #[test]
    fn a_note_without_note_links_stays_the_hosts_own_markdown() {
        let source = "# T\n\n- a\n\n```rust\nlet x = [[1]];\n```\n\n| a |\n|---|\n| b |\n";
        assert_eq!(shown(source), format!("md{source:?}"));
    }

    #[test]
    fn only_the_blocks_that_link_to_notes_are_built_here() {
        assert_eq!(
            shown("# T\n\nold\n\nsee **[[a]]** now\n\nlast\n"),
            "md\"# T\\n\\nold\\n\"\
             <p>see <strong><span.rb-link>a</></><span> now</></>\
             md\"last\\n\""
        );
        assert_eq!(
            shown("1. x\n2. [[gone]]\n   - [ ] [y](a.md)\n"),
            "<ol><li>x</><li><span.rb-gone>gone</>\
             <ul><li><span.rb-task></><span.rb-link>y</></></></></>"
        );
    }

    #[test]
    fn code_inside_a_built_block_keeps_its_fence() {
        assert_eq!(
            shown("- [[a]]\n\n  ````md\n  ```\n  [[b]]\n  ```\n  ````\n"),
            "<ul><li><p><span.rb-link>a</></>md\"````md\\n```\\n[[b]]\\n```\\n````\"</></>"
        );
    }

    #[test]
    fn web_pages_beside_a_note_link_open_in_the_host() {
        let line =
            shown("[[a]] [s](https://x.io) https://y.io/z. [r][ref]\n\n[ref]: https://r.io\n");
        for url in ["https://x.io", "https://y.io/z", "https://r.io"] {
            assert!(line.contains(&format!(r#""href":"{url}""#)), "{line}");
        }
        assert!(
            shown("[r][ref]\n\n[[a]]\n\n[ref]: https://r.io\n")
                .starts_with("md\"[r][ref]\\n\\n\\n[ref]: https://r.io\"")
        );
    }
}
