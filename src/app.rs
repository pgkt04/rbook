use std::fmt;
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use tern_sdk::Key;

use crate::graph::{Camera, Graph, Map, Scope};
use crate::links;
use crate::search::{self, TextHit, TextIndex};
use crate::vault::{self, Vault};

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    Look(Camera),
    // Zooms by a factor around the middle.
    Zoom(f32),
    OpenDir(String),
    OpenNote(String),
    Graph(Scope),
    OpenNode(usize),
    OpenHit(String, usize),
    Up,
    Back,
    Files,
    Note,
    ToggleList,
    ClearSearch,
    FocusSearch,
    Find(Find),
    Quit,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Find {
    #[default]
    Names,
    Text,
}

#[derive(Clone, Default)]
pub struct Index(Arc<OnceLock<TextIndex>>);

impl Index {
    pub fn set(&self, index: TextIndex) {
        let _ = self.0.set(index);
    }

    pub fn ready(&self) -> bool {
        self.0.get().is_some()
    }
}

impl fmt::Debug for Index {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.ready() {
            "Index(ready)"
        } else {
            "Index(building)"
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    List,
    Note,
    Graph(Scope),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Nothing,
    Redraw,
    Top,
    Focus,
    Search,
    Quit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoteLink {
    // Where the link stands in the note's source.
    pub span: Range<usize>,
    pub to: links::Link,
    pub path: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub path: String,
    pub title: String,
    pub source: String,
    pub links: Vec<NoteLink>,
    pub error: Option<String>,
    pub line: Option<usize>,
}

impl Note {
    // Whether the text opens with a heading, so its title need not be shown twice.
    pub fn headed(&self) -> bool {
        self.error.is_none() && self.source.trim_start().starts_with("# ")
    }
}

#[derive(Clone, Debug)]
pub struct App {
    pub vault: Vault,
    pub dir: String,
    pub query: String,
    pub find: Find,
    pub index: Index,
    graph: Arc<OnceLock<Graph>>,
    pub camera: Camera,
    pub screen: Screen,
    pub note: Option<Note>,
    pub history: Vec<String>,
    pub list_hidden: bool,
    pub newer: Option<String>,
    pub cols: u32,
    pub rows: u32,
    pub cell_w: f64,
    pub cell_h: f64,
    // The window in the pixels mouse reports count in, where the terminal says.
    pub window: Option<(f64, f64)>,
}

pub const NARROW_PX: f64 = 600.0;
pub const DEFAULT_CELL_W: f64 = 8.0;
pub const DEFAULT_CELL_H: f64 = 17.0;

impl App {
    pub fn new(vault: Vault) -> App {
        App {
            vault,
            dir: String::new(),
            query: String::new(),
            find: Find::Names,
            index: Index::default(),
            graph: Arc::default(),
            camera: Camera::HOME,
            screen: Screen::List,
            note: None,
            history: Vec::new(),
            list_hidden: false,
            newer: None,
            cols: 80,
            rows: 24,
            cell_w: DEFAULT_CELL_W,
            cell_h: DEFAULT_CELL_H,
            window: None,
        }
    }

    pub fn narrow(&self) -> bool {
        f64::from(self.cols) * self.cell_w < NARROW_PX
    }

    pub fn resize(&mut self, cols: u32, cell_w: Option<f64>) {
        self.cols = cols;
        if let Some(w) = cell_w.filter(|w| *w > 0.0) {
            self.cell_w = w;
        }
        self.settle();
    }

    pub fn set_rows(&mut self, rows: u32, cell_h: Option<f64>) {
        self.rows = rows;
        if let Some(h) = cell_h.filter(|h| *h > 0.0) {
            self.cell_h = h;
        }
    }

    pub fn searching(&self) -> bool {
        !self.query.trim().is_empty()
    }

    pub fn list_collapsed(&self) -> bool {
        self.list_hidden && !self.narrow() && self.note.is_some() && self.query.is_empty()
    }

    pub fn current_id(&self) -> Option<usize> {
        let path = &self.note.as_ref()?.path;
        self.vault.notes().iter().position(|p| p == path)
    }

    pub fn graph(&self) -> &Graph {
        self.graph.get_or_init(|| Graph::build(&self.vault))
    }

    pub fn map(&self, scope: Scope) -> &Map {
        let center = match scope {
            Scope::Local => self.current_id(),
            Scope::All => None,
        };
        self.graph().map(center)
    }

    pub fn results(&self) -> Vec<&str> {
        search::rank(&self.vault, &self.query)
    }

    pub fn text_search(&self) -> bool {
        self.find == Find::Text && self.searching()
    }

    pub fn hits(&self) -> Option<Vec<TextHit>> {
        let index = self.index.0.get()?;
        Some(index.search(&self.query))
    }

    pub fn update(&mut self, msg: Msg) -> Effect {
        let effect = self.apply(msg);
        self.settle();
        effect
    }

    pub fn key(&mut self, key: &Key) -> Effect {
        let effect = self.press(key);
        self.settle();
        effect
    }

    fn settle(&mut self) {
        if self.screen == Screen::List && self.list_collapsed() {
            self.screen = Screen::Note;
        }
    }

    fn apply(&mut self, msg: Msg) -> Effect {
        match msg {
            Msg::OpenDir(dir) => {
                // A crumb asks for a folder while the list is hidden or shows a search.
                self.dir = dir;
                self.query.clear();
                self.list_hidden = false;
                self.screen = Screen::List;
                Effect::Top
            }
            Msg::Zoom(by) => {
                self.camera = self.camera.zoom_to(self.camera.zoom * by, (0.5, 0.5));
                Effect::Redraw
            }
            Msg::Look(camera) => {
                self.camera = camera;
                Effect::Redraw
            }
            Msg::Graph(scope) => {
                self.camera = Camera::HOME;
                self.screen = Screen::Graph(if self.note.is_some() {
                    scope
                } else {
                    Scope::All
                });
                Effect::Top
            }
            Msg::OpenNode(id) => self.apply(Msg::OpenNote(self.vault.notes()[id].clone())),
            Msg::OpenNote(path) => {
                self.remember_current(&path);
                self.load(&path, None);
                Effect::Top
            }
            Msg::OpenHit(path, line) => {
                self.remember_current(&path);
                self.load(&path, Some(line));
                Effect::Top
            }
            Msg::Find(find) => {
                self.find = find;
                Effect::Search
            }
            Msg::Up => self.up(),
            Msg::Back => self.back(),
            Msg::Files => {
                self.screen = Screen::List;
                Effect::Top
            }
            Msg::Note => {
                if self.note.is_none() {
                    return Effect::Nothing;
                }
                self.screen = Screen::Note;
                Effect::Redraw
            }
            Msg::ToggleList => {
                self.list_hidden = !self.list_hidden;
                Effect::Redraw
            }
            Msg::ClearSearch => {
                self.query.clear();
                Effect::Top
            }
            Msg::FocusSearch => Effect::Focus,
            Msg::Quit => Effect::Quit,
        }
    }

    fn press(&mut self, key: &Key) -> Effect {
        if key.is("ctrl+c") || key.is("ctrl+d") {
            return Effect::Quit;
        }
        if key.is("escape") {
            return self.escape();
        }
        if key.is("backspace") {
            return self.pop_char();
        }
        if matches!(self.screen, Screen::Graph(_))
            && let Some(camera) = steer(self.camera, key)
        {
            return self.apply(Msg::Look(camera));
        }
        if key.is("enter") && !matches!(self.screen, Screen::Graph(_)) {
            return self.open_first();
        }
        if key.name == "paste" {
            let text = key
                .text
                .as_deref()
                .unwrap_or_default()
                .replace("\r\n", " ")
                .replace(['\r', '\n'], " ");
            return self.type_text(&text);
        }
        match key.typed() {
            Some(text) => self.type_text(text),
            None => Effect::Nothing,
        }
    }

    fn remember_current(&mut self, next: &str) {
        if let Some(note) = &self.note
            && note.path != next
        {
            self.history.push(note.path.clone());
        }
    }

    fn load(&mut self, path: &str, line: Option<usize>) {
        let note = match self.vault.read(path) {
            Ok(text) => self.parse(path, &text, line),
            Err(err) => failed(path, &err),
        };
        self.note = Some(note);
        self.dir = vault::parent(path).to_string();
        self.screen = Screen::Note;
        self.query.clear();
    }

    fn parse(&self, path: &str, text: &str, line: Option<usize>) -> Note {
        let body = links::body(text);
        let skipped = text[..text.len() - body.len()].matches('\n').count();
        let links = links::find(body)
            .into_iter()
            .map(|(span, to)| NoteLink {
                path: links::resolve(&self.vault, path, &to.target),
                span,
                to,
            })
            .collect();
        Note {
            path: path.to_string(),
            title: heading(body).unwrap_or_else(|| stem(path).to_string()),
            source: body.to_owned(),
            links,
            error: None,
            line: line.map(|line| line.saturating_sub(skipped + 1)),
        }
    }

    fn up(&mut self) -> Effect {
        if self.dir.is_empty() {
            return Effect::Nothing;
        }
        self.dir = vault::parent(&self.dir).to_string();
        self.screen = Screen::List;
        Effect::Top
    }

    fn back(&mut self) -> Effect {
        match self.screen {
            Screen::Graph(_) => {
                self.screen = if self.note.is_some() {
                    Screen::Note
                } else {
                    Screen::List
                };
                Effect::Top
            }
            Screen::Note => {
                match self.history.pop() {
                    Some(path) => self.load(&path, None),
                    None => {
                        self.screen = Screen::List;
                        self.note = None;
                    }
                }
                Effect::Top
            }
            Screen::List if !self.query.is_empty() => {
                self.query.clear();
                Effect::Top
            }
            Screen::List => self.up(),
        }
    }

    fn escape(&mut self) -> Effect {
        if self.query.is_empty() || matches!(self.screen, Screen::Graph(_)) {
            return self.back();
        }
        self.query.clear();
        Effect::Top
    }

    fn pop_char(&mut self) -> Effect {
        match self.query.pop() {
            Some(_) => Effect::Top,
            None => Effect::Nothing,
        }
    }

    fn open_first(&mut self) -> Effect {
        let first = match self.find {
            Find::Names => self
                .results()
                .first()
                .map(|path| Msg::OpenNote(path.to_string())),
            Find::Text => self
                .hits()
                .and_then(|hits| hits.into_iter().next())
                .map(|hit| Msg::OpenHit(hit.path, hit.line)),
        };
        match first {
            Some(msg) => self.update(msg),
            None => Effect::Nothing,
        }
    }

    fn type_text(&mut self, text: &str) -> Effect {
        if text.is_empty() {
            return Effect::Nothing;
        }
        self.query.push_str(text);
        self.screen = Screen::List;
        Effect::Top
    }
}

fn failed(path: &str, err: &std::io::Error) -> Note {
    Note {
        path: path.to_string(),
        title: vault::name(path).to_string(),
        source: String::new(),
        links: Vec::new(),
        error: Some(err.to_string()),
        line: None,
    }
}

fn stem(path: &str) -> &str {
    let name = vault::name(path);
    match name.rsplit_once('.') {
        Some((stem, ext))
            if !stem.is_empty()
                && (ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown")) =>
        {
            stem
        }
        _ => name,
    }
}

fn heading(body: &str) -> Option<String> {
    let mut fence: Option<char> = None;
    for line in body.lines() {
        let trimmed = line.trim_start_matches(' ');
        if line.len() - trimmed.len() > 3 {
            continue;
        }
        if let Some(mark) = fence_char(trimmed) {
            fence = match fence {
                None => Some(mark),
                Some(open) if open == mark => None,
                other => other,
            };
            continue;
        }
        if fence.is_some() {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("# ") {
            let title = without_closing_hashes(rest.trim());
            if !title.is_empty() {
                return Some(title.to_string());
            }
        }
    }
    None
}

fn without_closing_hashes(title: &str) -> &str {
    let stripped = title.trim_end_matches('#');
    if stripped.is_empty() || stripped.ends_with(' ') {
        stripped.trim_end()
    } else {
        title
    }
}

fn fence_char(line: &str) -> Option<char> {
    ["```", "~~~"]
        .into_iter()
        .find(|fence| line.starts_with(fence))
        .and_then(|fence| fence.chars().next())
}

fn steer(camera: Camera, key: &Key) -> Option<Camera> {
    const PAN: f32 = 0.25;
    let middle = (0.5, 0.5);
    Some(match (key.typed(), key.name.as_str()) {
        (Some("+" | "="), _) => camera.zoom_to(camera.zoom * Camera::STEP, middle),
        (Some("-" | "_"), _) => camera.zoom_to(camera.zoom / Camera::STEP, middle),
        (Some("0"), _) => Camera::HOME,
        (None, "up") => camera.pan((0., -PAN)),
        (None, "down") => camera.pan((0., PAN)),
        (None, "left") => camera.pan((-PAN, 0.)),
        (None, "right") => camera.pan((PAN, 0.)),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(paths: &[&str]) -> App {
        App::new(Vault::from_paths(
            "/nonexistent/rbook-test-root",
            paths.iter().copied(),
        ))
    }

    fn typed(text: &str) -> Key {
        Key {
            text: Some(text.to_string()),
            ..Key::named(text)
        }
    }

    #[test]
    fn back_walks_history_then_returns_to_the_list() {
        let mut app = app(&["a.md", "b.md", "c.md"]);
        app.update(Msg::OpenNote("a.md".into()));
        app.update(Msg::OpenNote("b.md".into()));
        app.update(Msg::OpenNote("c.md".into()));
        assert_eq!(app.history, ["a.md", "b.md"]);
        assert_eq!(app.update(Msg::Back), Effect::Top);
        assert_eq!(app.note.as_ref().map(|n| n.path.as_str()), Some("b.md"));
        assert_eq!(app.update(Msg::Back), Effect::Top);
        assert_eq!(app.note.as_ref().map(|n| n.path.as_str()), Some("a.md"));
        assert!(app.history.is_empty());
        assert_eq!(app.update(Msg::Back), Effect::Top);
        assert_eq!(app.screen, Screen::List);
        assert!(app.note.is_none());
    }

    #[test]
    fn back_on_root_list_without_query_does_nothing() {
        let mut app = app(&["a.md"]);
        assert_eq!(app.update(Msg::Back), Effect::Nothing);
        assert_eq!(app.key(&Key::named("escape")), Effect::Nothing);
    }

    #[test]
    fn back_on_a_sub_list_goes_up() {
        let mut app = app(&["x/y/a.md"]);
        app.update(Msg::OpenDir("x/y".into()));
        assert_eq!(app.update(Msg::Back), Effect::Top);
        assert_eq!(app.dir, "x");
        assert_eq!(app.update(Msg::Up), Effect::Top);
        assert_eq!(app.dir, "");
        assert_eq!(app.update(Msg::Up), Effect::Nothing);
    }

    #[test]
    fn opening_a_folder_shows_it_in_the_list_whatever_hid_it() {
        let mut app = app(&["x/y/a.md", "b.md"]);
        app.resize(120, Some(8.0));
        app.update(Msg::OpenNote("x/y/a.md".into()));
        app.update(Msg::ToggleList);
        assert!(app.list_collapsed());
        assert_eq!(app.update(Msg::OpenDir("x".into())), Effect::Top);
        assert!(!app.list_hidden && !app.list_collapsed());
        assert_eq!((app.dir.as_str(), app.screen), ("x", Screen::List));
        app.key(&typed("b"));
        assert_eq!(app.update(Msg::OpenDir(String::new())), Effect::Top);
        assert_eq!((app.dir.as_str(), app.query.as_str()), ("", ""));
    }

    #[test]
    fn back_returns_to_the_last_note_after_leaving_its_screen() {
        let mut app = app(&["a.md", "b.md", "c.md"]);
        app.update(Msg::OpenNote("a.md".into()));
        app.update(Msg::Files);
        app.update(Msg::OpenNote("b.md".into()));
        app.key(&typed("c"));
        assert_eq!(app.screen, Screen::List);
        app.key(&Key::named("enter"));
        assert_eq!(app.note.as_ref().map(|n| n.path.as_str()), Some("c.md"));
        assert_eq!(app.history, ["a.md", "b.md"]);
        app.update(Msg::Back);
        app.update(Msg::Back);
        assert_eq!(app.note.as_ref().map(|n| n.path.as_str()), Some("a.md"));
        assert_eq!(app.screen, Screen::Note);
        assert_eq!(app.update(Msg::Back), Effect::Top);
        assert_eq!(app.screen, Screen::List);
        assert!(app.note.is_none());
    }

    #[test]
    fn note_shows_the_open_note_again_after_files() {
        let mut app = app(&["a.md"]);
        assert_eq!(app.update(Msg::Note), Effect::Nothing);
        assert_eq!(app.screen, Screen::List);
        app.update(Msg::OpenNote("a.md".into()));
        app.update(Msg::Files);
        assert_eq!(app.update(Msg::Note), Effect::Redraw);
        assert_eq!(app.screen, Screen::Note);
    }

    #[test]
    fn a_hidden_list_collapses_only_beside_an_open_note_on_a_wide_screen() {
        let mut app = app(&["a.md", "b.md"]);
        app.resize(120, Some(8.0));
        assert_eq!(app.update(Msg::ToggleList), Effect::Redraw);
        assert!(app.list_hidden && !app.list_collapsed());
        app.update(Msg::OpenNote("a.md".into()));
        assert!(app.list_collapsed());
        app.key(&typed("b"));
        assert!(!app.list_collapsed());
        assert_eq!(app.screen, Screen::List);
        app.key(&Key::named("escape"));
        assert!(app.list_collapsed());
        app.resize(40, Some(8.0));
        assert!(!app.list_collapsed());
        app.resize(120, Some(8.0));
        app.update(Msg::ToggleList);
        assert!(!app.list_hidden && !app.list_collapsed());
    }

    #[test]
    fn a_collapsed_list_keeps_the_note_in_charge_of_back() {
        let mut app = app(&["x/a.md", "x/b.md"]);
        app.resize(120, Some(8.0));
        app.update(Msg::OpenNote("x/a.md".into()));
        app.update(Msg::Files);
        app.update(Msg::ToggleList);
        assert_eq!(app.screen, Screen::Note);
        app.update(Msg::Files);
        assert_eq!(app.screen, Screen::Note);
        app.key(&typed("b"));
        app.key(&Key::named("escape"));
        assert_eq!(app.screen, Screen::Note);
        app.update(Msg::Back);
        assert!(app.note.is_none());
        assert_eq!(app.dir, "x");
        app.resize(40, Some(8.0));
        app.update(Msg::OpenNote("x/a.md".into()));
        app.update(Msg::Files);
        assert_eq!(app.screen, Screen::List);
    }

    fn on_disk(name: &str, notes: &[(&str, &str)]) -> App {
        let root = std::env::temp_dir().join(format!("rbook-app-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("temp dir");
        for (path, text) in notes {
            std::fs::write(root.join(path), text).expect("write note");
        }
        let app = App::new(Vault::from_paths(
            &root,
            notes.iter().map(|(path, _)| *path),
        ));
        app.index.set(TextIndex::build(&app.vault));
        app
    }

    #[test]
    fn text_search_waits_for_the_index_then_finds_words_inside_notes() {
        let mut app = app(&["a.md"]);
        app.update(Msg::Find(Find::Text));
        app.key(&typed("z"));
        assert!(app.text_search());
        assert_eq!(app.hits(), None);
        assert_eq!(app.key(&Key::named("enter")), Effect::Nothing);
        let mut app = on_disk(
            "text",
            &[
                ("plan.md", "# Plan\n\nA zebra crossing.\n"),
                ("other.md", "stripes\n"),
            ],
        );
        let root = app.vault.root().to_path_buf();
        for ch in "zebra".chars() {
            app.key(&typed(&ch.to_string()));
        }
        assert!(app.results().is_empty());
        assert!(!app.text_search());
        assert_eq!(app.update(Msg::Find(Find::Text)), Effect::Search);
        assert_eq!(app.query, "zebra");
        let hits = app.hits().expect("index");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, "plan.md");
        assert_eq!(
            (hits[0].line, hits[0].snippet.as_str()),
            (3, "A zebra crossing.")
        );
        assert_eq!(app.key(&Key::named("enter")), Effect::Top);
        let _ = std::fs::remove_dir_all(root);
        let note = app.note.as_ref().expect("note");
        assert_eq!((note.path.as_str(), note.line), ("plan.md", Some(2)));
        assert!(app.query.is_empty());
        assert_eq!(app.find, Find::Text);
    }

    #[test]
    fn a_hit_line_is_counted_after_the_front_matter() {
        let mut app = on_disk(
            "line",
            &[("n.md", "---\ntitle: x\n---\n# Hello\n\nfind me\n")],
        );
        let root = app.vault.root().to_path_buf();
        app.update(Msg::OpenHit("n.md".into(), 6));
        app.update(Msg::OpenNote("n.md".into()));
        let _ = std::fs::remove_dir_all(root);
        assert_eq!(app.history.len(), 0);
        assert_eq!(app.note.as_ref().expect("note").line, None);
        let mut app = on_disk(
            "line-2",
            &[("n.md", "---\ntitle: x\n---\n# Hello\n\nfind me\n")],
        );
        let root = app.vault.root().to_path_buf();
        app.update(Msg::OpenHit("n.md".into(), 6));
        let _ = std::fs::remove_dir_all(root);
        let note = app.note.as_ref().expect("note");
        assert_eq!(note.line, Some(2));
        assert_eq!(note.source.lines().nth(2), Some("find me"));
    }

    #[test]
    fn opening_the_same_note_twice_pushes_nothing() {
        let mut app = app(&["a.md"]);
        app.update(Msg::OpenNote("a.md".into()));
        app.update(Msg::OpenNote("a.md".into()));
        assert!(app.history.is_empty());
    }

    #[test]
    fn failed_read_shows_an_error_note() {
        let mut app = app(&["dir/a.md"]);
        app.query = "zz".into();
        assert_eq!(app.update(Msg::OpenNote("dir/a.md".into())), Effect::Top);
        let note = app.note.as_ref().expect("note");
        assert!(note.error.is_some());
        assert_eq!(note.title, "a.md");
        assert!(note.source.is_empty());
        assert_eq!(app.screen, Screen::Note);
        assert_eq!(app.dir, "dir");
        assert!(app.query.is_empty());
    }

    #[test]
    fn successful_read_parses_title_body_and_links() {
        let root = std::env::temp_dir().join(format!("rbook-app-test-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("temp dir");
        std::fs::write(
            root.join("n.md"),
            "---\ntitle: x\n---\n```\n# not this\n```\n# Hello\nSee [[Other]].\n",
        )
        .expect("write note");
        let mut app = App::new(Vault::from_paths(&root, ["n.md", "Other.md"]));
        app.update(Msg::OpenNote("n.md".into()));
        let _ = std::fs::remove_dir_all(&root);
        let note = app.note.as_ref().expect("note");
        assert_eq!(note.error, None);
        assert_eq!(note.title, "Hello");
        assert!(!note.source.contains("title: x"));
        assert_eq!(note.links.len(), 1);
        assert_eq!(&note.source[note.links[0].span.clone()], "[[Other]]");
        assert_eq!(note.links[0].path.as_deref(), Some("Other.md"));
    }

    #[test]
    fn typing_builds_the_query_and_shows_the_list() {
        let mut app = app(&["alpha.md", "beta.md"]);
        app.update(Msg::OpenNote("alpha.md".into()));
        assert_eq!(app.key(&typed("b")), Effect::Top);
        assert_eq!(app.key(&typed("e")), Effect::Top);
        assert_eq!(app.query, "be");
        assert_eq!(app.screen, Screen::List);
        assert_eq!(app.key(&Key::named("backspace")), Effect::Top);
        assert_eq!(app.query, "b");
        assert_eq!(app.key(&Key::named("escape")), Effect::Top);
        assert!(app.query.is_empty());
        assert_eq!(app.key(&Key::named("backspace")), Effect::Nothing);
        app.query = "x".into();
        assert_eq!(app.update(Msg::ClearSearch), Effect::Top);
        assert!(app.query.is_empty());
    }

    #[test]
    fn ctrl_typed_keys_are_not_text() {
        let mut app = app(&["a.md"]);
        let key = Key {
            ctrl: true,
            ..typed("c")
        };
        assert_eq!(app.key(&key), Effect::Quit);
        let key = Key {
            alt: true,
            ..typed("x")
        };
        assert_eq!(app.key(&key), Effect::Nothing);
        assert!(app.query.is_empty());
    }

    #[test]
    fn paste_turns_newlines_into_spaces() {
        let mut app = app(&["a.md"]);
        let key = Key {
            text: Some("a\nb".into()),
            ..Key::named("paste")
        };
        assert_eq!(app.key(&key), Effect::Top);
        assert_eq!(app.query, "a b");
    }

    #[test]
    fn enter_opens_the_first_result() {
        let mut app = app(&["alpha.md", "beta.md"]);
        assert_eq!(app.key(&Key::named("enter")), Effect::Nothing);
        app.key(&typed("b"));
        app.key(&typed("e"));
        app.key(&typed("t"));
        assert_eq!(app.key(&Key::named("enter")), Effect::Top);
        assert_eq!(app.note.as_ref().map(|n| n.path.as_str()), Some("beta.md"));
        assert_eq!(app.screen, Screen::Note);
        assert!(app.query.is_empty());
    }

    #[test]
    fn narrow_depends_on_pixel_width() {
        let mut app = app(&[]);
        app.resize(74, Some(8.0));
        assert!(app.narrow());
        app.resize(75, Some(8.0));
        assert!(!app.narrow());
        app.resize(100, None);
        assert_eq!(app.cell_w, DEFAULT_CELL_W);
        app.resize(100, Some(0.0));
        assert_eq!(app.cell_w, DEFAULT_CELL_W);
    }
}
