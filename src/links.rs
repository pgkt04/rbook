use std::ops::Range;

use crate::vault::{self, Vault};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub target: String,
    pub heading: Option<String>,
    pub label: String,
    pub wiki: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rewritten {
    pub source: String,
    pub marks: Vec<String>,
}

struct Hit {
    wiki_span: Option<Range<usize>>,
    link: Link,
}

pub fn body(src: &str) -> &str {
    let text = src.strip_prefix('\u{feff}').unwrap_or(src);
    let mut lines = text.split_inclusive('\n');
    let Some(first) = lines.next() else {
        return text;
    };
    if !first.ends_with('\n') || first.trim_end() != "---" {
        return text;
    }
    let mut pos = first.len();
    for line in lines {
        pos += line.len();
        let trimmed = line.trim_end();
        if trimmed == "---" || trimmed == "..." {
            return &text[pos..];
        }
    }
    text
}

pub fn scan(src: &str) -> Vec<Link> {
    let mut links: Vec<Link> = Vec::new();
    for hit in hits(src) {
        let link = hit.link;
        if !links
            .iter()
            .any(|seen| seen.target == link.target && seen.heading == link.heading)
        {
            links.push(link);
        }
    }
    links
}

pub fn resolve(vault: &Vault, from: &str, target: &str) -> Option<String> {
    let target = target.trim();
    if target.is_empty() {
        return None;
    }
    let dir = vault::parent(from);
    if target.contains('/') || target.starts_with('.') {
        [dir, ""]
            .into_iter()
            .find_map(|base| join(base, target).and_then(|path| find_path(vault, &path)))
    } else {
        beside(vault, dir, target).or_else(|| by_stem(vault, dir, target))
    }
}

pub fn rewrite(src: &str) -> Rewritten {
    let mut source = String::with_capacity(src.len());
    let mut marks: Vec<String> = Vec::new();
    let mut copied = 0;
    for hit in hits(src) {
        let Some(span) = hit.wiki_span else {
            continue;
        };
        let mark = format!("[[{}]]", hit.link.label);
        source.push_str(&src[copied..span.start]);
        source.push_str(&mark);
        copied = span.end;
        if !marks.contains(&mark) {
            marks.push(mark);
        }
    }
    source.push_str(&src[copied..]);
    Rewritten { source, marks }
}

fn hits(src: &str) -> Vec<Hit> {
    let mut out = Vec::new();
    for block in text_blocks(src) {
        scan_inline(src, block, &mut out);
    }
    out
}

fn text_blocks(src: &str) -> Vec<Range<usize>> {
    let mut blocks = Vec::new();
    let mut fence: Option<Fence> = None;
    let mut start: Option<usize> = None;
    let mut pos = 0;
    for raw in src.split_inclusive('\n') {
        let line_start = pos;
        pos += raw.len();
        if let Some(open) = fence {
            if closes_fence(strip_quotes(raw, open.quotes).1, open) {
                fence = None;
            }
            continue;
        }
        let (quotes, quoted) = strip_quotes(raw, usize::MAX);
        let line = strip_list_marker(quoted).trim_start();
        let opened = open_fence(line, quotes);
        if opened.is_some() || line.is_empty() {
            if let Some(block_start) = start.take() {
                blocks.push(block_start..line_start);
            }
            fence = opened;
            continue;
        }
        start.get_or_insert(line_start);
    }
    if let Some(block_start) = start {
        blocks.push(block_start..src.len());
    }
    blocks
}

#[derive(Clone, Copy)]
struct Fence {
    ch: u8,
    len: usize,
    quotes: usize,
}

fn strip_quotes(raw: &str, max: usize) -> (usize, &str) {
    let mut rest = raw.trim();
    let mut depth = 0;
    while depth < max {
        let Some(after) = rest.strip_prefix('>') else {
            break;
        };
        rest = after.trim_start();
        depth += 1;
    }
    (depth, rest)
}

fn strip_list_marker(line: &str) -> &str {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    let marker = match line.as_bytes().get(digits) {
        Some(b'-' | b'*' | b'+') if digits == 0 => 1,
        Some(b'.' | b')') if (1..=9).contains(&digits) => digits + 1,
        _ => return line,
    };
    match line[marker..].chars().next() {
        Some(c) if c.is_whitespace() => &line[marker..],
        None => "",
        Some(_) => line,
    }
}

fn fence_run(line: &str) -> Option<(u8, usize, &str)> {
    let ch = *line.as_bytes().first()?;
    if ch != b'`' && ch != b'~' {
        return None;
    }
    let len = line.bytes().take_while(|&b| b == ch).count();
    (len >= 3).then(|| (ch, len, &line[len..]))
}

fn open_fence(line: &str, quotes: usize) -> Option<Fence> {
    let (ch, len, info) = fence_run(line)?;
    (ch == b'~' || !info.contains('`')).then_some(Fence { ch, len, quotes })
}

fn closes_fence(line: &str, open: Fence) -> bool {
    matches!(fence_run(line), Some((ch, len, rest)) if ch == open.ch && len >= open.len && rest.trim().is_empty())
}

fn scan_inline(src: &str, block: Range<usize>, out: &mut Vec<Hit>) {
    let bytes = src.as_bytes();
    let end = block.end;
    let mut i = block.start;
    while i < end {
        i = match bytes[i] {
            b'\\' if i + 1 < end && bytes[i + 1].is_ascii_punctuation() => i + 2,
            b'`' => skip_code_span(bytes, i, end),
            b'<' if src[i..end].starts_with("<!--") => src[i + 4..end]
                .find("-->")
                .map_or(i + 1, |close| i + 4 + close + 3),
            b'!' if src[i..end].starts_with("![[") => {
                wikilink(src, i + 1, end).map_or(i + 1, |(next, _)| next)
            }
            b'!' if src[i..end].starts_with("![") => {
                markdown_link(src, i + 1, end).map_or(i + 1, |(next, _)| next)
            }
            b'[' if src[i..end].starts_with("[[") => match wikilink(src, i, end) {
                Some((next, link)) => {
                    out.push(Hit {
                        wiki_span: Some(i..next),
                        link,
                    });
                    next
                }
                None => i + 1,
            },
            b'[' => match markdown_link(src, i, end) {
                Some((next, link)) => {
                    if let Some(link) = link {
                        out.push(Hit {
                            wiki_span: None,
                            link,
                        });
                    }
                    next
                }
                None => i + 1,
            },
            _ => i + 1,
        };
    }
}

fn run_len(bytes: &[u8], start: usize, end: usize, ch: u8) -> usize {
    bytes[start..end].iter().take_while(|&&b| b == ch).count()
}

fn skip_code_span(bytes: &[u8], start: usize, end: usize) -> usize {
    let open = run_len(bytes, start, end, b'`');
    let mut j = start + open;
    while j < end {
        if bytes[j] == b'`' {
            let run = run_len(bytes, j, end, b'`');
            if run == open {
                return j + run;
            }
            j += run;
        } else {
            j += 1;
        }
    }
    start + open
}

fn wikilink(src: &str, start: usize, end: usize) -> Option<(usize, Link)> {
    let inner_start = start + 2;
    let close = inner_start + src[inner_start..end].find("]]")?;
    let inner = &src[inner_start..close];
    if inner.contains(['\n', '[', ']']) {
        return None;
    }
    Some((close + 2, wiki_link(inner)?))
}

fn wiki_link(inner: &str) -> Option<Link> {
    let (left, alias) = match inner.split_once('|') {
        Some((left, alias)) => (left.strip_suffix('\\').unwrap_or(left), Some(alias.trim())),
        None => (inner, None),
    };
    let (target, heading) = match left.split_once('#') {
        Some((target, heading)) => (target.trim(), non_empty(heading.trim())),
        None => (left.trim(), None),
    };
    if target.is_empty() {
        return None;
    }
    let label = match alias.filter(|alias| !alias.is_empty()) {
        Some(alias) => clean_alias(alias),
        None => wiki_label(target, heading.as_deref()),
    };
    Some(Link {
        target: target.to_string(),
        heading,
        label,
        wiki: true,
    })
}

fn clean_alias(alias: &str) -> String {
    alias
        .split('|')
        .map(|part| part.strip_suffix('\\').unwrap_or(part).trim())
        .collect::<Vec<_>>()
        .join("/")
}

fn wiki_label(target: &str, heading: Option<&str>) -> String {
    let last = target.rsplit('/').next().unwrap_or(target);
    match heading {
        Some(heading) => format!("{last}#{heading}"),
        None => last.to_string(),
    }
}

fn non_empty(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_string())
}

fn markdown_link(src: &str, start: usize, end: usize) -> Option<(usize, Option<Link>)> {
    let bytes = src.as_bytes();
    let text_end = closing_bracket(bytes, start, end)?;
    let open = text_end + 1;
    if open >= end || bytes[open] != b'(' {
        return None;
    }
    let (href, close) = destination(src, open + 1, end)?;
    Some((close + 1, href_link(src[start + 1..text_end].trim(), href)))
}

fn closing_bracket(bytes: &[u8], start: usize, end: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut j = start;
    while j < end {
        match bytes[j] {
            b'\\' => {
                j += 2;
                continue;
            }
            b'`' => {
                j = skip_code_span(bytes, j, end);
                continue;
            }
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(j);
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

fn skip_spaces(bytes: &[u8], start: usize, end: usize) -> usize {
    start
        + bytes[start.min(end)..end]
            .iter()
            .take_while(|b| b.is_ascii_whitespace())
            .count()
}

fn destination(src: &str, start: usize, end: usize) -> Option<(&str, usize)> {
    let bytes = src.as_bytes();
    let mut j = skip_spaces(bytes, start, end);
    let href = if j < end && bytes[j] == b'<' {
        let close = j + 1 + src[j + 1..end].find(['>', '\n'])?;
        if bytes[close] != b'>' {
            return None;
        }
        let href = &src[j + 1..close];
        j = close + 1;
        href
    } else {
        let href_start = j;
        j = bare_destination_end(bytes, j, end);
        &src[href_start..j]
    };
    j = skip_spaces(bytes, j, end);
    if j < end && matches!(bytes[j], b'"' | b'\'' | b'(') {
        let closer = if bytes[j] == b'(' {
            ')'
        } else {
            bytes[j] as char
        };
        let title_end = j + 1 + src[j + 1..end].find(closer)?;
        j = skip_spaces(bytes, title_end + 1, end);
    }
    (j < end && bytes[j] == b')').then_some((href, j))
}

fn bare_destination_end(bytes: &[u8], start: usize, end: usize) -> usize {
    let mut depth = 0usize;
    let mut j = start;
    while j < end {
        match bytes[j] {
            b'\\' => {
                j += 2;
                continue;
            }
            b'(' => depth += 1,
            b')' if depth == 0 => break,
            b')' => depth -= 1,
            b if b.is_ascii_whitespace() => break,
            _ => {}
        }
        j += 1;
    }
    j.min(end)
}

fn href_link(text: &str, href: &str) -> Option<Link> {
    if href.is_empty() || href.starts_with('#') || has_scheme(href) {
        return None;
    }
    let (path, heading) = match href.split_once('#') {
        Some((path, heading)) => (path, non_empty(&percent_decode(heading))),
        None => (href, None),
    };
    let target = percent_decode(path);
    if target.is_empty() {
        return None;
    }
    let label = if text.is_empty() {
        target.clone()
    } else {
        text.to_string()
    };
    Some(Link {
        target,
        heading,
        label,
        wiki: false,
    })
}

fn has_scheme(href: &str) -> bool {
    let Some((scheme, _)) = href.split_once(':') else {
        return false;
    };
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let pair = (bytes[i] == b'%')
            .then(|| Some((hex(bytes.get(i + 1)?)?, hex(bytes.get(i + 2)?)?)))
            .flatten();
        match pair {
            Some((high, low)) => {
                out.push(high * 16 + low);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(byte: &u8) -> Option<u8> {
    (*byte as char).to_digit(16).map(|digit| digit as u8)
}

fn join(base: &str, rel: &str) -> Option<String> {
    let mut parts: Vec<&str> = base.split('/').filter(|part| !part.is_empty()).collect();
    for part in rel.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

fn find_path(vault: &Vault, path: &str) -> Option<String> {
    let with_md = format!("{path}.md");
    let candidates = [path, with_md.as_str()];
    if let Some(found) = candidates.iter().find(|path| vault.contains(path)) {
        return Some(found.to_string());
    }
    candidates.iter().find_map(|path| {
        vault
            .notes()
            .iter()
            .find(|note| same_text(note, path))
            .cloned()
    })
}

fn beside(vault: &Vault, dir: &str, name: &str) -> Option<String> {
    let path = if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    };
    let with_md = format!("{path}.md");
    [path, with_md]
        .into_iter()
        .find(|path| vault.contains(path))
}

fn by_stem(vault: &Vault, dir: &str, name: &str) -> Option<String> {
    let mut best: Option<(&String, usize)> = None;
    for note in vault.notes() {
        if !stem_matches(vault::name(note), name) {
            continue;
        }
        let shared = shared_dirs(dir, vault::parent(note));
        let better = match best {
            None => true,
            Some((current, current_shared)) => {
                shared > current_shared || (shared == current_shared && note.len() < current.len())
            }
        };
        if better {
            best = Some((note, shared));
        }
    }
    best.map(|(note, _)| note.clone())
}

fn stem_matches(file: &str, name: &str) -> bool {
    same_text(file, name) || note_stem(file).is_some_and(|stem| same_text(stem, name))
}

fn note_stem(file: &str) -> Option<&str> {
    let (stem, ext) = file.rsplit_once('.')?;
    (ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown")).then_some(stem)
}

fn shared_dirs(a: &str, b: &str) -> usize {
    a.split('/')
        .zip(b.split('/'))
        .take_while(|(x, y)| !x.is_empty() && x == y)
        .count()
}

fn same_text(a: &str, b: &str) -> bool {
    a.chars()
        .flat_map(char::to_lowercase)
        .eq(b.chars().flat_map(char::to_lowercase))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALPHA: &str = "# Alpha

Links: [[beta]], [[sub/gamma|Gamma alias]], [[beta#Second]], [[../deep/one/two/three]], [[nope]].

Relative: [gamma section](sub/gamma.md#Details).

| col | val |
|-----|-----|
| wiki | [[beta|in a table]] |

```
[[ignored-in-fence]]
```

Inline code `[[ignored-inline]]` stays.
";

    fn fixture() -> Vault {
        Vault::from_paths(
            "/tmp/rbook-fixture",
            [
                "README.md",
                "notes/alpha.md",
                "notes/beta.md",
                "notes/long.md",
                "notes/sub/gamma.md",
                "deep/one/two/three.md",
            ],
        )
    }

    fn wiki(target: &str, heading: Option<&str>, label: &str) -> Link {
        Link {
            target: target.to_string(),
            heading: heading.map(str::to_string),
            label: label.to_string(),
            wiki: true,
        }
    }

    fn md(target: &str, heading: Option<&str>, label: &str) -> Link {
        Link {
            wiki: false,
            ..wiki(target, heading, label)
        }
    }

    #[test]
    fn body_strips_front_matter() {
        assert_eq!(body("---\ntitle: x\n---\n# T\n"), "# T\n");
        assert_eq!(body("---\ntitle: x\n...\nrest"), "rest");
        assert_eq!(body("---\r\ntitle: x\r\n---\r\n# T\r\n"), "# T\r\n");
    }

    #[test]
    fn body_skips_byte_order_mark() {
        assert_eq!(body("\u{feff}---\na: 1\n---\n# T"), "# T");
        assert_eq!(body("\u{feff}# T"), "# T");
        assert_eq!(body("\u{feff}---\nunclosed"), "---\nunclosed");
    }

    #[test]
    fn body_keeps_text_without_closed_front_matter() {
        assert_eq!(body("# T\n---\nx\n---\n"), "# T\n---\nx\n---\n");
        assert_eq!(body("---\ntitle: x\n# T\n"), "---\ntitle: x\n# T\n");
        assert_eq!(body("---"), "---");
        assert_eq!(body(""), "");
    }

    #[test]
    fn scan_finds_each_link_form() {
        let cases: Vec<(&str, Vec<Link>)> = vec![
            ("[[beta]]", vec![wiki("beta", None, "beta")]),
            (
                "[[sub/gamma|Gamma alias]]",
                vec![wiki("sub/gamma", None, "Gamma alias")],
            ),
            (
                "[[beta#Second]]",
                vec![wiki("beta", Some("Second"), "beta#Second")],
            ),
            (
                "[[ ../deep/one/two/three ]]",
                vec![wiki("../deep/one/two/three", None, "three")],
            ),
            ("| a | [[beta\\|cell]] |", vec![wiki("beta", None, "cell")]),
            (
                "[text](sub/gamma.md#Details)",
                vec![md("sub/gamma.md", Some("Details"), "text")],
            ),
            ("[x](https://a.b)", vec![]),
            ("[x](mailto:a@b.c)", vec![]),
            ("[x](#frag)", vec![]),
            ("![img](a.png)", vec![]),
            ("[a](my%20note.md)", vec![md("my note.md", None, "a")]),
            ("[a](<b c.md> \"t\")", vec![md("b c.md", None, "a")]),
            ("[a](b.md 'title')", vec![md("b.md", None, "a")]),
            ("```\n[[in-fence]]\n```\n", vec![]),
            ("~~~~md\n[[in-tilde]]\n~~~\nstill\n~~~~\n", vec![]),
            ("   ```\n[[indented]]\n   ```", vec![]),
            ("`[[inline]]`", vec![]),
            ("``a ` [[double]]``", vec![]),
            ("<!-- [[hidden]] -->", vec![]),
            ("\\[[escaped]]", vec![]),
            ("[[unclosed and more", vec![]),
            ("[[a\nb]]", vec![]),
            ("[[]] [[|x]]", vec![]),
        ];
        for (src, expected) in cases {
            assert_eq!(scan(src), expected, "source: {src:?}");
        }
    }

    #[test]
    fn scan_resumes_after_code() {
        let src = "```\n[[a]]\n```\n[[b]] `[[c]]` [[d]]\n``x\n\n[[e]]``";
        let targets: Vec<String> = scan(src).into_iter().map(|link| link.target).collect();
        assert_eq!(targets, ["b", "d", "e"]);
    }

    #[test]
    fn scan_dedupes_by_target_and_heading() {
        let src = "[[beta]] [[beta|other]] [x](beta) [[beta#H]] [[beta#H|y]]";
        assert_eq!(
            scan(src),
            vec![
                wiki("beta", None, "beta"),
                wiki("beta", Some("H"), "beta#H")
            ]
        );
    }

    #[test]
    fn scan_reads_alpha() {
        assert_eq!(
            scan(ALPHA),
            vec![
                wiki("beta", None, "beta"),
                wiki("sub/gamma", None, "Gamma alias"),
                wiki("beta", Some("Second"), "beta#Second"),
                wiki("../deep/one/two/three", None, "three"),
                wiki("nope", None, "nope"),
                md("sub/gamma.md", Some("Details"), "gamma section"),
            ]
        );
    }

    #[test]
    fn resolve_every_alpha_link() {
        let vault = fixture();
        let resolved: Vec<Option<String>> = scan(ALPHA)
            .iter()
            .map(|link| resolve(&vault, "notes/alpha.md", &link.target))
            .collect();
        let expected = [
            Some("notes/beta.md"),
            Some("notes/sub/gamma.md"),
            Some("notes/beta.md"),
            Some("deep/one/two/three.md"),
            None,
            Some("notes/sub/gamma.md"),
        ];
        assert_eq!(resolved, expected.map(|path| path.map(str::to_string)));
    }

    #[test]
    fn resolve_paths_and_names() {
        let vault = fixture();
        let cases = [
            ("notes/sub/gamma.md", "../alpha", Some("notes/alpha.md")),
            ("notes/sub/gamma.md", "README", Some("README.md")),
            ("notes/sub/gamma.md", "../../README", Some("README.md")),
            ("notes/sub/gamma.md", "notes/beta", Some("notes/beta.md")),
            (
                "notes/sub/gamma.md",
                "./gamma.md",
                Some("notes/sub/gamma.md"),
            ),
            ("notes/alpha.md", "../../README", None),
            ("notes/alpha.md", "../../x", None),
            ("notes/alpha.md", "beta.md", Some("notes/beta.md")),
            ("README.md", "beta.md", Some("notes/beta.md")),
            ("README.md", "BETA", Some("notes/beta.md")),
            ("notes/alpha.md", "Sub/Gamma", Some("notes/sub/gamma.md")),
            ("notes/alpha.md", "nope", None),
            ("notes/alpha.md", "  ", None),
        ];
        for (from, target, expected) in cases {
            assert_eq!(
                resolve(&vault, from, target).as_deref(),
                expected,
                "{from} -> {target}"
            );
        }
    }

    #[test]
    fn resolve_stem_tie_prefers_nearest_dir() {
        let vault = Vault::from_paths("/v", ["a/x.md", "b/x.md", "b/c/x.md", "long/name/x.md"]);
        let cases = [
            ("b/c/d/n.md", "b/c/x.md"),
            ("a/q/n.md", "a/x.md"),
            ("b/n.md", "b/x.md"),
            ("z/n.md", "a/x.md"),
            ("n.md", "a/x.md"),
        ];
        for (from, expected) in cases {
            assert_eq!(
                resolve(&vault, from, "x").as_deref(),
                Some(expected),
                "{from}"
            );
        }
    }

    #[test]
    fn rewrite_replaces_wikilinks_with_labels() {
        let out = rewrite(ALPHA);
        assert!(out.source.contains("| wiki | [[in a table]] |"));
        assert!(
            out.source.contains(
                "Links: [[beta]], [[Gamma alias]], [[beta#Second]], [[three]], [[nope]]."
            )
        );
        assert!(out.source.contains("[gamma section](sub/gamma.md#Details)"));
        assert!(out.source.contains("```\n[[ignored-in-fence]]\n```\n"));
        assert!(out.source.contains("`[[ignored-inline]]`"));
        assert!(!out.source.contains("[[beta|"));
        assert_eq!(
            out.marks,
            [
                "[[beta]]",
                "[[Gamma alias]]",
                "[[beta#Second]]",
                "[[three]]",
                "[[nope]]",
                "[[in a table]]",
            ]
        );
    }

    #[test]
    fn rewrite_keeps_code_byte_for_byte() {
        let src = "a [[x|y]] b\n\n~~~\n[[x|y]]\n~~~\n``[[x|y]] ` ``\n[[x]] [[x|y]]";
        let out = rewrite(src);
        assert_eq!(
            out.source,
            "a [[y]] b\n\n~~~\n[[x|y]]\n~~~\n``[[x|y]] ` ``\n[[x]] [[y]]"
        );
        assert_eq!(out.marks, ["[[y]]", "[[x]]"]);
    }

    #[test]
    fn fences_inside_lists_and_quotes_are_code() {
        let sources = [
            "- item\n\n    ```sh\n    if [[ -f a ]]; then\n\n    echo [[x]]\n    ```\n",
            "> quote\n> ```\n> if [[ -f a ]]; then\n>\n> [[x|y]]\n> ```\n",
            "- item\n\n    ~~~\n    [[x|y]]\n    ~~~\n",
            "1. ```\n   [[x]]\n   ```\n",
        ];
        for src in sources {
            assert_eq!(scan(src), vec![], "source: {src:?}");
            assert_eq!(
                rewrite(src),
                Rewritten {
                    source: src.to_string(),
                    marks: vec![]
                },
                "source: {src:?}"
            );
        }
    }

    #[test]
    fn quote_and_list_fence_lines_do_not_close_a_top_level_fence() {
        let src = "```\n> ```\n[[x|y]]\n- ```\n[[x|y]]\n```\n";
        assert_eq!(scan(src), vec![]);
        assert_eq!(
            rewrite(src),
            Rewritten {
                source: src.to_string(),
                marks: vec![]
            }
        );
    }

    #[test]
    fn links_after_a_quoted_fence_are_found() {
        let src = "> ```\n> [[a]]\n> ```\n> [[b]]\n\n- x\n    ~~~\n    [[c]]\n    ~~~\n- [[d]]";
        let targets: Vec<String> = scan(src).into_iter().map(|link| link.target).collect();
        assert_eq!(targets, ["b", "d"]);
    }

    #[test]
    fn bracketed_text_is_not_a_wikilink() {
        let src = "m = [[1,2],[3,4]] and [[a [b]]";
        assert_eq!(scan(src), vec![]);
        assert_eq!(rewrite(src).source, src);
    }

    #[test]
    fn extra_pipes_never_reach_the_label() {
        assert_eq!(scan("[[a|b|c]]"), vec![wiki("a", None, "b/c")]);
        let out = rewrite("| x | [[a|b|c]] |");
        assert_eq!(out.source, "| x | [[b/c]] |");
        assert_eq!(out.marks, ["[[b/c]]"]);
    }

    #[test]
    fn embeds_are_skipped() {
        let src = "![[img.png]] ![[note|alias]] [[beta]]";
        assert_eq!(scan(src), vec![wiki("beta", None, "beta")]);
        let out = rewrite(src);
        assert_eq!(out.source, src);
        assert_eq!(out.marks, ["[[beta]]"]);
    }

    #[test]
    fn rewrite_without_wikilinks_is_identity() {
        let src = "# T\n\n[a](b.md) `[[c]]` text\n";
        assert_eq!(
            rewrite(src),
            Rewritten {
                source: src.to_string(),
                marks: vec![]
            }
        );
    }
}
