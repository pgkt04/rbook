use crate::vault::Vault;

pub const LIMIT: usize = 200;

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
}
