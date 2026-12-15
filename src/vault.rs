use std::cmp::Ordering;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    Dir(String),
    Note(String),
}

#[derive(Clone, Debug)]
pub struct Vault {
    root: PathBuf,
    notes: Vec<String>,
}

const SKIPPED_DIRS: [&str; 2] = ["node_modules", "target"];
const NOTE_EXTENSIONS: [&str; 2] = ["md", "markdown"];

impl Vault {
    pub fn open(root: &Path) -> io::Result<Vault> {
        let mut paths = Vec::new();
        let entries = fs::read_dir(root)?;
        walk_entries(entries, "", &mut paths);
        Ok(Vault::from_paths(root, paths))
    }

    pub fn from_paths<S: Into<String>>(
        root: impl Into<PathBuf>,
        paths: impl IntoIterator<Item = S>,
    ) -> Vault {
        let mut notes: Vec<String> = paths
            .into_iter()
            .map(|path| normalize(path.into()))
            .filter(|path| !path.is_empty())
            .collect();
        notes.sort_by(|a, b| compare(a, b));
        notes.dedup();
        Vault {
            root: root.into(),
            notes,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    pub fn contains(&self, path: &str) -> bool {
        self.notes
            .binary_search_by(|note| compare(note, path))
            .is_ok()
    }

    pub fn children(&self, dir: &str) -> Vec<Entry> {
        let mut dirs: Vec<&str> = Vec::new();
        let mut notes: Vec<&str> = Vec::new();
        for note in self.under(dir) {
            let Some(rest) = below(note, dir) else {
                continue;
            };
            match rest.split_once('/') {
                Some((sub, _)) => {
                    if dirs.last() != Some(&sub) {
                        dirs.push(sub);
                    }
                }
                None => notes.push(note),
            }
        }
        dirs.sort_unstable_by(|a, b| compare(a, b));
        dirs.dedup();
        dirs.into_iter()
            .map(|sub| Entry::Dir(join(dir, sub)))
            .chain(notes.into_iter().map(|note| Entry::Note(note.to_string())))
            .collect()
    }

    fn under(&self, dir: &str) -> &[String] {
        if dir.is_empty() {
            return &self.notes;
        }
        let prefix = format!("{dir}/");
        let start = self
            .notes
            .partition_point(|note| compare_folded(note, &prefix) == Ordering::Less);
        let len = self.notes[start..]
            .iter()
            .take_while(|note| folded_starts_with(note, &prefix))
            .count();
        &self.notes[start..start + len]
    }

    pub fn read(&self, path: &str) -> io::Result<String> {
        fs::read_to_string(self.root.join(path))
    }
}

pub fn parent(path: &str) -> &str {
    match path.rfind('/') {
        Some(slash) => &path[..slash],
        None => "",
    }
}

pub fn name(path: &str) -> &str {
    match path.rfind('/') {
        Some(slash) => &path[slash + 1..],
        None => path,
    }
}

fn folded(text: &str) -> impl Iterator<Item = char> + '_ {
    text.chars().flat_map(char::to_lowercase)
}

fn compare_folded(a: &str, b: &str) -> Ordering {
    folded(a).cmp(folded(b))
}

fn compare(a: &str, b: &str) -> Ordering {
    compare_folded(a, b).then_with(|| a.cmp(b))
}

fn folded_starts_with(text: &str, prefix: &str) -> bool {
    let mut text = folded(text);
    folded(prefix).all(|wanted| text.next() == Some(wanted))
}

fn normalize(path: String) -> String {
    let mut rest = path.as_str();
    loop {
        if let Some(stripped) = rest.strip_prefix("./") {
            rest = stripped;
        } else if let Some(stripped) = rest.strip_prefix('/') {
            rest = stripped;
        } else {
            break;
        }
    }
    if rest.len() == path.len() {
        path
    } else {
        rest.to_string()
    }
}

fn below<'a>(path: &'a str, dir: &str) -> Option<&'a str> {
    if dir.is_empty() {
        return Some(path);
    }
    path.strip_prefix(dir)?.strip_prefix('/')
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

fn walk_entries(entries: fs::ReadDir, rel: &str, paths: &mut Vec<String>) {
    for entry in entries.flatten() {
        let Some(file_name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if file_name.starts_with('.') {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let rel_path = join(rel, &file_name);
        if file_type.is_dir() {
            if SKIPPED_DIRS.contains(&file_name.as_str()) {
                continue;
            }
            if let Ok(sub) = fs::read_dir(entry.path()) {
                walk_entries(sub, &rel_path, paths);
            }
        } else if is_note_name(&file_name) && points_to_file(&entry, file_type) {
            paths.push(rel_path);
        }
    }
}

fn points_to_file(entry: &fs::DirEntry, file_type: fs::FileType) -> bool {
    if file_type.is_symlink() {
        fs::metadata(entry.path()).is_ok_and(|meta| meta.is_file())
    } else {
        file_type.is_file()
    }
}

fn is_note_name(file_name: &str) -> bool {
    Path::new(file_name)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            NOTE_EXTENSIONS
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn vault(paths: &[&str]) -> Vault {
        Vault::from_paths("/vault", paths.iter().copied())
    }

    #[test]
    fn from_paths_normalizes_dedupes_and_sorts_case_insensitively() {
        let v = vault(&[
            "c.md",
            "./a.md",
            "B.md",
            "a.md",
            "notes/x.md",
            "./notes/x.md",
        ]);
        assert_eq!(v.notes(), ["a.md", "B.md", "c.md", "notes/x.md"]);
    }

    #[test]
    fn from_paths_breaks_case_ties_by_exact_string() {
        let v = vault(&["a.md", "A.md"]);
        assert_eq!(v.notes(), ["A.md", "a.md"]);
    }

    #[test]
    fn contains_matches_exact_paths_only() {
        let v = vault(&["a.md", "B.md", "notes/x.md"]);
        assert!(v.contains("B.md"));
        assert!(v.contains("notes/x.md"));
        assert!(!v.contains("b.md"));
        assert!(!v.contains("notes"));
    }

    fn tree() -> Vault {
        vault(&[
            "zeta.md",
            "Alpha.md",
            "notes/one.md",
            "notes/sub/gamma.md",
            "notes/sub/Delta.md",
            "deep/only/inside.md",
            "Books/b.md",
        ])
    }

    #[test]
    fn children_of_root_lists_dirs_then_notes() {
        assert_eq!(
            tree().children(""),
            vec![
                Entry::Dir("Books".into()),
                Entry::Dir("deep".into()),
                Entry::Dir("notes".into()),
                Entry::Note("Alpha.md".into()),
                Entry::Note("zeta.md".into()),
            ]
        );
    }

    #[test]
    fn children_lists_dir_whose_notes_are_deeper() {
        assert_eq!(
            tree().children("deep"),
            vec![Entry::Dir("deep/only".into())]
        );
    }

    #[test]
    fn children_of_nested_dir_lists_its_notes() {
        assert_eq!(
            tree().children("notes/sub"),
            vec![
                Entry::Note("notes/sub/Delta.md".into()),
                Entry::Note("notes/sub/gamma.md".into()),
            ]
        );
        assert_eq!(
            tree().children("notes"),
            vec![
                Entry::Dir("notes/sub".into()),
                Entry::Note("notes/one.md".into()),
            ]
        );
    }

    #[test]
    fn children_keeps_case_variant_dirs_apart() {
        let v = vault(&["Notes/a.md", "notes/b.md", "notes-x.md", "notes.md"]);
        assert_eq!(v.children("notes"), vec![Entry::Note("notes/b.md".into())]);
        assert_eq!(v.children("Notes"), vec![Entry::Note("Notes/a.md".into())]);
        assert_eq!(
            v.children(""),
            vec![
                Entry::Dir("Notes".into()),
                Entry::Dir("notes".into()),
                Entry::Note("notes-x.md".into()),
                Entry::Note("notes.md".into()),
            ]
        );
    }

    #[test]
    fn children_of_unknown_dir_is_empty() {
        assert!(tree().children("missing").is_empty());
        assert!(tree().children("note").is_empty());
        assert!(tree().children("notes/one.md").is_empty());
    }

    #[test]
    fn parent_and_name_split_on_last_slash() {
        let cases = [
            ("a/b/c.md", "a/b", "c.md"),
            ("c.md", "", "c.md"),
            ("a/b", "a", "b"),
            ("", "", ""),
        ];
        for (path, want_parent, want_name) in cases {
            assert_eq!(parent(path), want_parent, "parent of {path:?}");
            assert_eq!(name(path), want_name, "name of {path:?}");
        }
    }

    fn unique_temp_dir() -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("rbook-vault-{}-{nanos}", std::process::id()))
    }

    fn put(root: &Path, rel: &str, text: &str) {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn open_walks_recursively_with_skips() {
        let root = unique_temp_dir();
        put(&root, "a.md", "A");
        put(&root, "Upper.MD", "U");
        put(&root, "long.markdown", "L");
        put(&root, "plain.txt", "T");
        put(&root, ".hidden.md", "H");
        put(&root, ".git/inside.md", "G");
        put(&root, "node_modules/pkg/readme.md", "N");
        put(&root, "target/out.md", "T");
        put(&root, "notes/sub/gamma.md", "gamma body");
        fs::create_dir_all(root.join("empty")).unwrap();

        let opened = Vault::open(&root);
        let body = opened.as_ref().ok().map(|v| v.read("notes/sub/gamma.md"));
        fs::remove_dir_all(&root).unwrap();

        let v = opened.unwrap();
        assert_eq!(
            v.notes(),
            ["a.md", "long.markdown", "notes/sub/gamma.md", "Upper.MD"]
        );
        assert_eq!(v.root(), root.as_path());
        assert_eq!(body.unwrap().unwrap(), "gamma body");
    }

    #[test]
    fn open_missing_root_is_an_error() {
        let root = unique_temp_dir().join("absent");
        assert!(Vault::open(&root).is_err());
    }
}
