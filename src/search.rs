use std::collections::HashMap;

use crate::vault::{self, Vault};

pub const LIMIT: usize = 200;

const EXACT: u8 = 100;
const PREFIX: u8 = 60;
const SUBSTRING: u8 = 35;
const FUZZY: u8 = 20;
const FUZZY_GAP_COST: u8 = 4;
const FUZZY_MAX_GAPS: usize = 4;
const SUBSTRING_MIN_CHARS: usize = 2;
const FUZZY_MIN_CHARS: usize = 3;
const BODY_WEIGHT: u32 = 2;
const HEADING_WEIGHT: u32 = 3;
const NAME_WEIGHT: u32 = 4;
const SNIPPET_CHARS: usize = 120;
const SNIPPET_LEAD: usize = 30;

const MATCH: i64 = 10;
const WORD_START: i64 = 80;
const IN_NAME: i64 = 40;
const CONTIGUOUS: i64 = 60;
const SEPARATORS: [char; 5] = ['/', '-', '_', '.', ' '];

pub fn rank<'a>(vault: &'a Vault, query: &str) -> Vec<&'a str> {
    let terms: Vec<Vec<char>> = query.split_whitespace().map(fold).collect();
    if terms.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(i64, usize, &str)> = vault
        .notes()
        .iter()
        .enumerate()
        .filter_map(|(index, path)| score(path, &terms).map(|s| (s, index, path.as_str())))
        .collect();
    scored.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored
        .into_iter()
        .take(LIMIT)
        .map(|(_, _, path)| path)
        .collect()
}

struct Target {
    chars: Vec<char>,
    bonus: Vec<i64>,
}

fn fold(text: &str) -> Vec<char> {
    text.chars().map(fold_char).collect()
}

fn fold_char(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

fn target(path: &str) -> Target {
    let original: Vec<char> = path.chars().collect();
    let name_start = original
        .iter()
        .rposition(|&c| c == '/')
        .map_or(0, |slash| slash + 1);
    let bonus = original
        .iter()
        .enumerate()
        .map(|(i, &c)| {
            let prev = i.checked_sub(1).map(|p| original[p]);
            let mut bonus = MATCH;
            if is_word_start(prev, c) {
                bonus += WORD_START;
            }
            if i >= name_start {
                bonus += IN_NAME;
            }
            bonus
        })
        .collect();
    Target {
        chars: original.into_iter().map(fold_char).collect(),
        bonus,
    }
}

fn is_word_start(prev: Option<char>, c: char) -> bool {
    match prev {
        None => true,
        Some(p) => SEPARATORS.contains(&p) || (p.is_lowercase() && c.is_uppercase()),
    }
}

fn score(path: &str, terms: &[Vec<char>]) -> Option<i64> {
    let target = target(path);
    let mut total = 0;
    for term in terms {
        total += term_score(&target, term)?;
    }
    Some(total - target.chars.len() as i64)
}

fn term_score(target: &Target, term: &[char]) -> Option<i64> {
    let len = target.chars.len();
    let mut prev: Vec<Option<i64>> = vec![None; len];
    let mut cur: Vec<Option<i64>> = vec![None; len];
    for (j, &wanted) in term.iter().enumerate() {
        let mut best_before: Option<i64> = None;
        let mut any = false;
        for (i, (&c, &bonus)) in target.chars.iter().zip(&target.bonus).enumerate() {
            cur[i] = None;
            if c == wanted {
                let from = if j == 0 {
                    Some(0)
                } else {
                    let run = i
                        .checked_sub(1)
                        .and_then(|p| prev[p])
                        .map(|s| s + CONTIGUOUS);
                    best_before.max(run)
                };
                cur[i] = from.map(|s| s + bonus);
                any |= cur[i].is_some();
            }
            best_before = best_before.max(prev[i]);
        }
        if !any {
            return None;
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev.into_iter().flatten().max()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextHit {
    pub path: String,
    pub line: usize,
    pub snippet: String,
}

pub struct TextIndex {
    words: Vec<Box<str>>,
    notes: Vec<Note>,
}

struct Note {
    path: String,
    text: String,
    name: Vec<u32>,
    tokens: Vec<u32>,
    lines: Vec<Line>,
}

struct Line {
    number: usize,
    end: usize,
    heading: bool,
}

struct Term {
    text: String,
    chars: usize,
}

struct Scored {
    score: u32,
    index: usize,
    line: Option<usize>,
}

#[derive(Default)]
struct Vocab {
    ids: HashMap<Box<str>, u32>,
    buf: String,
}

impl Vocab {
    fn id(&mut self, raw: &str) -> u32 {
        let word = fold_word(raw, &mut self.buf);
        if let Some(&id) = self.ids.get(word) {
            return id;
        }
        let id = self.ids.len() as u32;
        self.ids.insert(word.into(), id);
        id
    }

    fn note(&mut self, path: String, text: String) -> Note {
        let file = vault::name(&path);
        let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
        let name = spans(stem).map(|(_, word)| self.id(word)).collect();
        let mut tokens = Vec::new();
        let mut lines = Vec::new();
        let mut fence = false;
        for (index, line) in text.lines().enumerate() {
            let lead = line.trim_start();
            if lead.starts_with("```") || lead.starts_with("~~~") {
                fence = !fence;
            }
            let before = tokens.len();
            tokens.extend(spans(line).map(|(_, word)| self.id(word)));
            if tokens.len() > before {
                lines.push(Line {
                    number: index + 1,
                    end: tokens.len(),
                    heading: !fence && is_heading(lead),
                });
            }
        }
        Note {
            path,
            text,
            name,
            tokens,
            lines,
        }
    }

    fn into_words(self) -> Vec<Box<str>> {
        let mut words = vec![Box::<str>::default(); self.ids.len()];
        for (word, id) in self.ids {
            words[id as usize] = word;
        }
        words
    }
}

impl TextIndex {
    pub fn build(vault: &Vault) -> TextIndex {
        TextIndex::from_notes(
            vault
                .notes()
                .iter()
                .filter_map(|path| vault.read(path).ok().map(|text| (path.clone(), text))),
        )
    }

    fn from_notes(notes: impl IntoIterator<Item = (String, String)>) -> TextIndex {
        let mut vocab = Vocab::default();
        let notes = notes
            .into_iter()
            .map(|(path, text)| vocab.note(path, text))
            .collect();
        TextIndex {
            words: vocab.into_words(),
            notes,
        }
    }

    pub fn search(&self, query: &str) -> Vec<TextHit> {
        let mut buf = String::new();
        let terms: Vec<Term> = spans(query)
            .map(|(_, word)| {
                let text = fold_word(word, &mut buf).to_string();
                let chars = text.chars().count();
                Term { text, chars }
            })
            .collect();
        if terms.is_empty() {
            return Vec::new();
        }
        let quals: Vec<Vec<u8>> = terms
            .iter()
            .map(|term| self.words.iter().map(|word| quality(term, word)).collect())
            .collect();
        if quals.iter().any(|q| q.iter().all(|&x| x == 0)) {
            return Vec::new();
        }
        let mut best = vec![0; terms.len()];
        let mut on_line = vec![0; terms.len()];
        let mut scored: Vec<Scored> = self
            .notes
            .iter()
            .enumerate()
            .filter_map(|(index, note)| score_note(note, &quals, &mut best, &mut on_line, index))
            .collect();
        scored.sort_unstable_by(|a, b| b.score.cmp(&a.score).then(a.index.cmp(&b.index)));
        scored
            .into_iter()
            .take(LIMIT)
            .map(|s| hit(&self.notes[s.index], s.line, &quals))
            .collect()
    }
}

fn spans(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut chars = text.char_indices();
    std::iter::from_fn(move || {
        let start = chars.find(|&(_, c)| c.is_alphanumeric())?.0;
        let end = chars
            .find(|&(_, c)| !c.is_alphanumeric())
            .map_or(text.len(), |(i, _)| i);
        Some((start, &text[start..end]))
    })
}

fn fold_word<'a>(word: &'a str, buf: &'a mut String) -> &'a str {
    if word
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    {
        return word;
    }
    buf.clear();
    buf.extend(word.chars().flat_map(char::to_lowercase));
    buf
}

fn is_heading(lead: &str) -> bool {
    let hashes = lead.bytes().take_while(|&b| b == b'#').count();
    (1..=6).contains(&hashes)
        && lead[hashes..]
            .chars()
            .next()
            .is_none_or(|c| c == ' ' || c == '\t')
}

fn quality(term: &Term, word: &str) -> u8 {
    if word == term.text {
        EXACT
    } else if word.starts_with(term.text.as_str()) {
        PREFIX
    } else if term.chars >= SUBSTRING_MIN_CHARS && word.contains(term.text.as_str()) {
        SUBSTRING
    } else if term.chars >= FUZZY_MIN_CHARS {
        fuzzy(term, word)
    } else {
        0
    }
}

fn fuzzy(term: &Term, word: &str) -> u8 {
    let mut wanted = term.text.chars();
    let mut have = word.chars();
    if wanted.next() != have.next() {
        return 0;
    }
    let allowed = (term.chars / 2).min(FUZZY_MAX_GAPS);
    let mut gaps: u8 = 0;
    for c in wanted {
        loop {
            match have.next() {
                Some(h) if h == c => break,
                Some(_) => {
                    gaps += 1;
                    if usize::from(gaps) > allowed {
                        return 0;
                    }
                }
                None => return 0,
            }
        }
    }
    FUZZY - gaps * FUZZY_GAP_COST
}

fn score_note(
    note: &Note,
    quals: &[Vec<u8>],
    best: &mut [u32],
    on_line: &mut [u32],
    index: usize,
) -> Option<Scored> {
    best.fill(0);
    for &id in &note.name {
        for (b, q) in best.iter_mut().zip(quals) {
            *b = (*b).max(u32::from(q[id as usize]) * NAME_WEIGHT);
        }
    }
    let mut start = 0;
    let mut top: Option<(usize, usize, u32)> = None;
    for (line_index, line) in note.lines.iter().enumerate() {
        let weight = if line.heading {
            HEADING_WEIGHT
        } else {
            BODY_WEIGHT
        };
        on_line.fill(0);
        for &id in &note.tokens[start..line.end] {
            for (l, q) in on_line.iter_mut().zip(quals) {
                *l = (*l).max(u32::from(q[id as usize]) * weight);
            }
        }
        start = line.end;
        let count = on_line.iter().filter(|&&q| q > 0).count();
        if count == 0 {
            continue;
        }
        let sum: u32 = on_line.iter().sum();
        for (b, &l) in best.iter_mut().zip(on_line.iter()) {
            *b = (*b).max(l);
        }
        if top.is_none_or(|(_, c, s)| (count, sum) > (c, s)) {
            top = Some((line_index, count, sum));
        }
    }
    if best.contains(&0) {
        return None;
    }
    let mut score: u32 = best.iter().sum();
    if let Some((_, count, sum)) = top
        && count > 1
        && count == best.len()
    {
        score += sum;
    }
    Some(Scored {
        score,
        index,
        line: top.map(|(line_index, _, _)| line_index),
    })
}

fn hit(note: &Note, line: Option<usize>, quals: &[Vec<u8>]) -> TextHit {
    let (number, at) = match line {
        Some(line_index) => {
            let line = &note.lines[line_index];
            let start = line_index.checked_sub(1).map_or(0, |p| note.lines[p].end);
            let first = note.tokens[start..line.end]
                .iter()
                .position(|&id| quals.iter().any(|q| q[id as usize] > 0))
                .unwrap_or(0);
            (line.number, Some(first))
        }
        None => (note.lines.first().map_or(1, |line| line.number), None),
    };
    let text = note.text.lines().nth(number - 1).unwrap_or("");
    let at = at
        .and_then(|first| spans(text).nth(first))
        .map_or(0, |(byte, _)| byte);
    TextHit {
        path: note.path.clone(),
        line: number,
        snippet: snippet(text, at),
    }
}

fn snippet(line: &str, at: usize) -> String {
    let trimmed = line.trim();
    let total = trimmed.chars().count();
    if total <= SNIPPET_CHARS {
        return trimmed.to_string();
    }
    let offset = line.len() - line.trim_start().len();
    let at = at.saturating_sub(offset).min(trimmed.len());
    let at_char = trimmed[..at].chars().count();
    let start = at_char
        .saturating_sub(SNIPPET_LEAD)
        .min(total - SNIPPET_CHARS);
    let end = start + SNIPPET_CHARS;
    let cut_start = start > 0;
    let cut_end = end < total;
    let body: String = trimmed
        .chars()
        .skip(start + usize::from(cut_start))
        .take(SNIPPET_CHARS - usize::from(cut_start) - usize::from(cut_end))
        .collect();
    let mut out = String::with_capacity(body.len() + 6);
    if cut_start {
        out.push('…');
    }
    out.push_str(&body);
    if cut_end {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vault(paths: &[&str]) -> Vault {
        Vault::from_paths("/vault", paths.iter().copied())
    }

    fn sample() -> Vault {
        vault(&[
            "alpha.md",
            "games/readme.md",
            "notes/one.md",
            "notes/sub/gamma.md",
            "notes/sub/delta.md",
            "projects/rbook/rbook.md",
        ])
    }

    #[test]
    fn blank_query_is_empty() {
        assert!(rank(&sample(), "").is_empty());
        assert!(rank(&sample(), "  \t ").is_empty());
    }

    #[test]
    fn subsequence_finds_nested_note() {
        assert_eq!(rank(&sample(), "gam").first(), Some(&"notes/sub/gamma.md"));
        assert!(rank(&sample(), "GAM").contains(&"notes/sub/gamma.md"));
    }

    #[test]
    fn file_name_match_outranks_dir_only_match() {
        let vault = sample();
        let results = rank(&vault, "gam");
        assert_eq!(results, ["notes/sub/gamma.md", "games/readme.md"]);
    }

    #[test]
    fn multi_term_requires_every_term() {
        assert_eq!(rank(&sample(), "sub gam"), ["notes/sub/gamma.md"]);
        assert_eq!(rank(&sample(), "gam sub"), ["notes/sub/gamma.md"]);
    }

    #[test]
    fn no_match_is_empty() {
        assert!(rank(&sample(), "xyz").is_empty());
        assert!(rank(&sample(), "gam zzz").is_empty());
    }

    #[test]
    fn contiguous_run_outranks_scattered_match() {
        let v = vault(&["rabbitbook.md", "rbook.md"]);
        assert_eq!(rank(&v, "rbook").first(), Some(&"rbook.md"));
    }

    #[test]
    fn shorter_path_wins_equal_match() {
        let v = vault(&["a/b/longer/rbook.md", "a/rbook.md"]);
        assert_eq!(rank(&v, "rbook"), ["a/rbook.md", "a/b/longer/rbook.md"]);
    }

    #[test]
    fn ties_keep_vault_order() {
        let v = vault(&["x/note.md", "y/note.md"]);
        assert_eq!(rank(&v, "note"), ["x/note.md", "y/note.md"]);
    }

    #[test]
    fn results_are_capped_at_limit() {
        let paths: Vec<String> = (0..LIMIT + 50).map(|i| format!("n{i}.md")).collect();
        let v = Vault::from_paths("/vault", paths);
        assert_eq!(rank(&v, "n").len(), LIMIT);
    }

    fn index(notes: &[(&str, &str)]) -> TextIndex {
        TextIndex::from_notes(
            notes
                .iter()
                .map(|&(path, text)| (path.to_string(), text.to_string())),
        )
    }

    fn paths(hits: &[TextHit]) -> Vec<&str> {
        hits.iter().map(|hit| hit.path.as_str()).collect()
    }

    #[test]
    fn text_blank_query_is_empty() {
        let idx = index(&[("a.md", "some words here")]);
        assert!(idx.search("").is_empty());
        assert!(idx.search("  \t\n ").is_empty());
        assert!(idx.search("## -- !").is_empty());
    }

    #[test]
    fn text_every_word_must_match() {
        let idx = index(&[
            ("both.md", "apple pie\nand banana bread"),
            ("one.md", "apple only"),
            ("other.md", "banana only"),
        ]);
        assert_eq!(paths(&idx.search("apple banana")), ["both.md"]);
        assert_eq!(paths(&idx.search("BANANA Apple")), ["both.md"]);
        assert!(idx.search("apple cherry").is_empty());
    }

    #[test]
    fn text_exact_beats_prefix_beats_substring_beats_fuzzy() {
        let idx = index(&[
            ("a.md", "a tribe gathered"),
            ("b.md", "an untried idea"),
            ("c.md", "many tries later"),
            ("d.md", "the trie holds keys"),
        ]);
        assert_eq!(paths(&idx.search("trie")), ["d.md", "c.md", "b.md", "a.md"]);
    }

    #[test]
    fn text_weak_fuzzy_hits_are_rejected() {
        let idx = index(&[("a.md", "a tribe gathered\nab axb")]);
        assert_eq!(paths(&idx.search("trbe")), ["a.md"]);
        assert!(idx.search("tbe").is_empty());
        assert!(idx.search("rbe").is_empty());
        assert!(idx.search("tgd").is_empty());
        assert_eq!(paths(&idx.search("xb")), ["a.md"]);
        assert!(idx.search("bx").is_empty());
    }

    #[test]
    fn text_name_and_heading_hits_rank_higher() {
        let idx = index(&[
            ("body.md", "intro\nwe like rust a lot"),
            ("heading.md", "intro\n## Rust notes\nbody"),
            ("notes/rust.md", "intro\nnothing else"),
        ]);
        let hits = idx.search("rust");
        assert_eq!(paths(&hits), ["notes/rust.md", "heading.md", "body.md"]);
        assert_eq!(
            (hits[1].line, hits[1].snippet.as_str()),
            (2, "## Rust notes")
        );
        assert_eq!(
            (hits[2].line, hits[2].snippet.as_str()),
            (2, "we like rust a lot")
        );
    }

    #[test]
    fn text_shell_comment_in_code_fence_is_not_a_heading() {
        let idx = index(&[
            ("a.md", "```sh\n# deploy step\n```"),
            ("b.md", "# Deploy step"),
        ]);
        assert_eq!(paths(&idx.search("deploy")), ["b.md", "a.md"]);
    }

    #[test]
    fn text_words_on_one_line_beat_spread_words() {
        let idx = index(&[
            ("a.md", "alpha here\n\nmore text\nbeta there"),
            ("b.md", "intro\nalpha and beta together"),
        ]);
        let hits = idx.search("alpha beta");
        assert_eq!(paths(&hits), ["b.md", "a.md"]);
        assert_eq!(hits[0].line, 2);
        assert_eq!(hits[0].snippet, "alpha and beta together");
        assert_eq!(hits[1].line, 1);
    }

    #[test]
    fn text_name_only_match_reports_first_line() {
        let idx = index(&[("projects/Garden.md", "\n\n  first words  \nsecond")]);
        let hits = idx.search("garden");
        assert_eq!(
            hits,
            [TextHit {
                path: "projects/Garden.md".to_string(),
                line: 3,
                snippet: "first words".to_string(),
            }]
        );
    }

    #[test]
    fn text_snippet_cuts_long_line_on_char_boundaries() {
        let line = format!("  {} needle {}  ", "é".repeat(200), "ü".repeat(200));
        let idx = index(&[("a.md", &line)]);
        let hits = idx.search("needle");
        let snippet = &hits[0].snippet;
        assert!(snippet.contains("needle"), "{snippet}");
        assert_eq!(snippet.chars().count(), SNIPPET_CHARS);
        assert!(
            snippet.starts_with('…') && snippet.ends_with('…'),
            "{snippet}"
        );

        let start = format!("needle {}", "ß".repeat(300));
        let hits = index(&[("b.md", &start)]).search("needle");
        assert!(hits[0].snippet.starts_with("needle ß"));
        assert!(hits[0].snippet.ends_with('…'));
        assert_eq!(hits[0].snippet.chars().count(), SNIPPET_CHARS);

        let end = format!("{} needle", "日".repeat(300));
        let hits = index(&[("c.md", &end)]).search("needle");
        assert!(hits[0].snippet.starts_with('…'));
        assert!(hits[0].snippet.ends_with("日 needle"));
        assert_eq!(hits[0].snippet.chars().count(), SNIPPET_CHARS);
    }

    #[test]
    fn text_results_are_capped_at_limit() {
        let notes: Vec<(String, String)> = (0..LIMIT + 50)
            .map(|i| (format!("n{i}.md"), "shared word".to_string()))
            .collect();
        let idx = TextIndex::from_notes(notes);
        assert_eq!(idx.search("shared").len(), LIMIT);
    }

    #[test]
    fn text_build_skips_unreadable_notes() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let root =
            std::env::temp_dir().join(format!("rbook-search-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("real.md"), "present content").unwrap();
        let v = Vault::from_paths(&root, ["missing.md", "real.md"]);
        let idx = TextIndex::build(&v);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(paths(&idx.search("content")), ["real.md"]);
        assert!(idx.search("missing").is_empty());
    }

    #[test]
    fn text_index_is_send_and_sync() {
        fn check<T: Send + Sync>() {}
        check::<TextIndex>();
    }
}
