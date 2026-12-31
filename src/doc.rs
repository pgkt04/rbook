use std::collections::VecDeque;
use std::ops::Range;

use pulldown_cmark::{Event, OffsetIter, Options, Parser, Tag, TagEnd};

use crate::app::NoteLink;

#[derive(Clone, Debug, PartialEq)]
pub enum Token<'a> {
    Md(Event<'a>),
    // A link to a note, by its place in the note's links. Close ends it.
    Open(usize),
    Close,
}

// The Markdown events of a note, with its links to other notes marked out:
// Markdown knows nothing of [[wikilinks]] or of which notes exist.
pub struct Tokens<'a> {
    events: OffsetIter<'a>,
    source: &'a str,
    links: &'a [NoteLink],
    at: usize,
    shown: bool,
    raw: bool,
    linked: bool,
    ready: VecDeque<(Token<'a>, Range<usize>)>,
}

pub fn tokens<'a>(source: &'a str, links: &'a [NoteLink], extra: Options) -> Tokens<'a> {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM
        | extra;
    Tokens {
        events: Parser::new_ext(source, options).into_offset_iter(),
        source,
        links,
        at: 0,
        shown: false,
        raw: false,
        linked: false,
        ready: VecDeque::new(),
    }
}

impl<'a> Iterator for Tokens<'a> {
    type Item = (Token<'a>, Range<usize>);

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(token) = self.ready.pop_front() {
                return Some(token);
            }
            let (event, range) = self.events.next()?;
            self.take(event, range);
        }
    }
}

impl<'a> Tokens<'a> {
    fn take(&mut self, event: Event<'a>, range: Range<usize>) {
        while self
            .links
            .get(self.at)
            .is_some_and(|link| link.span.end <= range.start)
        {
            self.skip();
        }
        match event {
            Event::Start(Tag::CodeBlock(_) | Tag::HtmlBlock) => self.raw = true,
            Event::End(TagEnd::CodeBlock | TagEnd::HtmlBlock) => self.raw = false,
            _ if self.raw => {}
            Event::Text(text) => return self.text(text, range),
            Event::Start(Tag::Link { .. })
                if self
                    .links
                    .get(self.at)
                    .is_some_and(|link| !link.to.wiki && link.span.start == range.start) =>
            {
                self.linked = true;
                self.ready.push_back((Token::Open(self.at), range));
                return;
            }
            Event::End(TagEnd::Link) if self.linked => {
                self.linked = false;
                self.ready.push_back((Token::Close, range));
                return;
            }
            _ if inline(&event) => {
                if let Some(link) = self.links.get(self.at)
                    && link.to.wiki
                    && link.span.start <= range.start
                    && range.end <= link.span.end
                {
                    self.show();
                    return;
                }
            }
            _ => {}
        }
        self.ready.push_back((Token::Md(event), range));
    }

    fn text(&mut self, text: pulldown_cmark::CowStr<'a>, range: Range<usize>) {
        let source = self.source;
        let verbatim = text.len() == range.len();
        let mut from = range.start;
        while let Some(link) = self.links.get(self.at)
            && link.to.wiki
            && link.span.start < range.end
        {
            let span = link.span.clone();
            if from < span.start && verbatim {
                let before = from..span.start;
                let text = Event::Text(source[before.clone()].into());
                self.ready.push_back((Token::Md(text), before));
            }
            self.show();
            from = span.end;
            if from > range.end {
                return;
            }
            self.skip();
        }
        if from == range.start {
            self.ready.push_back((Token::Md(Event::Text(text)), range));
        } else if from < range.end && verbatim {
            let after = from..range.end;
            let text = Event::Text(source[after.clone()].into());
            self.ready.push_back((Token::Md(text), after));
        }
    }

    fn skip(&mut self) {
        self.at += 1;
        self.shown = false;
    }

    fn show(&mut self) {
        if self.shown {
            return;
        }
        self.shown = true;
        let link = &self.links[self.at];
        let label = Event::Text(link.to.label.as_str().into());
        for token in [Token::Open(self.at), Token::Md(label), Token::Close] {
            self.ready.push_back((token, link.span.clone()));
        }
    }
}

fn inline(event: &Event<'_>) -> bool {
    match event {
        Event::Start(tag) => matches!(
            tag,
            Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Link { .. } | Tag::Image { .. }
        ),
        Event::End(tag) => matches!(
            tag,
            TagEnd::Emphasis
                | TagEnd::Strong
                | TagEnd::Strikethrough
                | TagEnd::Link
                | TagEnd::Image
        ),
        Event::Rule | Event::Html(_) | Event::TaskListMarker(_) => false,
        _ => true,
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::links;

    pub fn linked(source: &str) -> Vec<NoteLink> {
        links::find(source)
            .into_iter()
            .map(|(span, to)| NoteLink {
                span,
                path: (to.target != "gone")
                    .then(|| format!("{}.md", to.target.trim_end_matches(".md"))),
                to,
            })
            .collect()
    }

    // Links as <label>, everything else as its text.
    fn flat(source: &str) -> String {
        let links = linked(source);
        tokens(source, &links, Options::empty())
            .map(|(token, _)| match token {
                Token::Open(_) => "<".to_owned(),
                Token::Close => ">".to_owned(),
                Token::Md(Event::Text(text) | Event::Code(text)) => text.into_string(),
                Token::Md(Event::SoftBreak) => " ".to_owned(),
                Token::Md(Event::End(TagEnd::Paragraph | TagEnd::TableCell | TagEnd::Item)) => {
                    "/".to_owned()
                }
                Token::Md(_) => String::new(),
            })
            .collect()
    }

    #[test]
    fn note_links_of_both_kinds_open_and_close_around_their_label() {
        for (source, expected) in [
            ("[[Moon]]", "<Moon>/"),
            (
                "see [[Moon]], [[Moon|the *big* one]]!",
                "see <Moon>, <the *big* one>!/",
            ),
            ("[[a]][[b]]", "<a><b>/"),
            ("**[[a_b_c]]** x", "<a_b_c> x/"),
            ("[**x** y](a.md) z", "<x y> z/"),
            ("[site](https://example.com)", "site/"),
            ("- [[a]]\n- b\n", "<a>/b/"),
            ("| a |\n|---|\n| [[x\\|y]] z |\n", "a/<y> z/"),
        ] {
            assert_eq!(flat(source), expected, "{source:?}");
        }
    }

    #[test]
    fn code_never_gains_links() {
        for source in [
            "`[[a]]`",
            "```\n[[a]] [x](a.md)\n```\n",
            "para\n\n    [[a]] [x](a.md)\n",
        ] {
            assert!(!flat(source).contains('<'), "{source:?}");
        }
    }

    #[test]
    fn a_link_reports_which_of_the_notes_links_it_is() {
        let source = "[x](a.md) `[[no]]` [[b]] and [[a]]";
        let links = linked(source);
        let opened: Vec<_> = tokens(source, &links, Options::empty())
            .filter_map(|(token, _)| match token {
                Token::Open(i) => Some(links[i].to.target.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(opened, ["a.md", "b", "a"]);
    }
}
