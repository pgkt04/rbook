use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};

use tern_sdk::Capabilities;
use tern_sdk::ui::{self, Node, View};
use tern_sdk::wire::kind;

use crate::app::{App, Find, Msg, Note, Screen};
use crate::vault::{self, Entry};

pub const SEARCH: &str = "dock.find-row.search";
pub const TOP: &str = "main.head";

pub const LIST_BASIS: f64 = 0.25;
pub const LIST_MAX_CH: f64 = 32.0;

const SIDE: &str = "rbook.side";
const LIST: &str = "rbook.list";
const HITS: &str = "rbook.hits";
const HITS_BASIS: f64 = 0.45;
const HITS_MAX_CH: f64 = 60.0;

pub const STICKY_STYLE: &str = r#"
[data-role="rbook.side"] {
  position: sticky;
  top: 12px;
  align-self: flex-start;
}
[data-role="rbook.side"] :is([data-role="rbook.list"], [data-role="rbook.hits"]) {
  max-height: calc(100vh - var(--sf-dock-h, 6em) - 6em);
}
"#;

// Tern's sheets are drawn on a 16px line. Around the split sit main's padding,
// the head, the gap under it, and the dock (buttons, gap, search row). The
// slack covers a UI font larger than the terminal's, which zooms that chrome.
const LINE_PX: f64 = 16.0;
const CHROME_PX: f64 = 12.0 + 18.0 + 16.0 + 28.0 + 4.0 + 28.0;
const NOTICE_PX: f64 = 18.0 + 16.0;
const SLACK_LINES: f64 = 3.0;
const MIN_LINES: f64 = 6.0;

pub const HITS_STYLE: &str = r#"
[data-role="rbook.hits"] > * {
  flex-wrap: wrap;
  row-gap: 0;
  padding-block: 6px;
}
[data-role="rbook.hits"] > * > :nth-child(2) {
  flex-basis: 100%;
  white-space: normal;
}
"#;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Split,
    Row,
}

impl Layout {
    pub fn for_host(caps: &Capabilities) -> Self {
        if caps.has_kind(kind::SPLIT) {
            Self::Split
        } else {
            Self::Row
        }
    }
}

const SLIDE: Duration = Duration::from_millis(200);
const FRAME: Duration = Duration::from_nanos(1_000_000_000 / 60);

struct Slide {
    from: f64,
    to: f64,
    start: Instant,
    next: Instant,
}

pub struct ViewState {
    pub layout: Layout,
    share: f64,
    slide: Option<Slide>,
}

impl ViewState {
    pub fn new(app: &App, layout: Layout) -> Self {
        Self {
            layout,
            share: list_share(app),
            slide: None,
        }
    }

    pub fn build(&self, app: &App) -> View<Msg> {
        View::new()
            .main(main(app, self.layout, self.share))
            .dock(dock(app))
    }

    pub fn list_visible(&self) -> bool {
        self.share > 0.0
    }

    pub fn frame_left(&self, now: Instant) -> Option<Duration> {
        self.slide
            .as_ref()
            .map(|s| s.next.saturating_duration_since(now))
    }

    pub fn advance(&mut self, app: &App, toggle: bool, reduce_motion: bool, now: Instant) -> bool {
        let target = list_share(app);
        let old = self.share;
        if reduce_motion || self.layout != Layout::Split || app.narrow() || old == target {
            self.share = target;
            self.slide = None;
        } else if let Some(s) = &mut self.slide
            && s.to == target
        {
            if now >= s.start + SLIDE {
                self.share = target;
                self.slide = None;
            } else if now >= s.next {
                let p = (now - s.start).as_secs_f64() / SLIDE.as_secs_f64();
                self.share = s.to + (s.from - s.to) * (1.0 - p).powi(3);
                s.next = (now + FRAME).min(s.start + SLIDE);
            }
        } else if toggle {
            // Reverse from the frame on screen, even between two ticks.
            self.slide = Some(Slide {
                from: old,
                to: target,
                start: now,
                next: now + FRAME,
            });
        } else {
            // A search or navigation changed which panes belong on screen.
            self.share = target;
            self.slide = None;
        }
        old != self.share
    }
}

fn list_share(app: &App) -> f64 {
    if app.list_collapsed() {
        0.0
    } else if app.text_search() {
        HITS_BASIS
    } else {
        LIST_BASIS
    }
}

fn main(app: &App, layout: Layout, share: f64) -> Node<Msg> {
    let mut col = ui::col().child(head(app));
    if let Some(version) = &app.newer {
        col = col.child(muted("update", notice(version)));
    }
    if app.narrow() {
        match app.screen {
            Screen::List => col.child(list_body(app)),
            Screen::Note => col.children(note_body(app)),
        }
        .into()
    } else if layout == Layout::Row && share == 0.0 {
        col.children(note_body(app)).into()
    } else {
        let pane = ui::col().key("pane").children(note_body(app));
        match layout {
            Layout::Split => {
                let split = ui::split().key("split").h(split_h(app)).grow(1.0);
                // Keep the note in its scrolling pane; no list means no handle.
                let split = if share == 0.0 {
                    split.sizes(vec![1.0])
                } else {
                    split
                        .min(ui::PaneMin::Each(vec![
                            Some(ui::Extent::Fraction(0.0)),
                            None,
                        ]))
                        .sizes(vec![share, 1.0 - share])
                        .child(list_body(app))
                };
                col.child(split.child(pane))
            }
            Layout::Row => {
                let max_ch = if app.text_search() {
                    HITS_MAX_CH
                } else {
                    LIST_MAX_CH
                };
                let side = ui::col()
                    .key("side")
                    .role(SIDE)
                    .basis(share)
                    .max(ui::Bound::w(ui::Extent::Ch(max_ch)))
                    .shrink(0.0)
                    .child(list_body(app));
                col.child(
                    ui::row()
                        .key("split")
                        .align("start")
                        .gap("md")
                        .child(side)
                        .child(pane.basis(0.0).grow(1.0)),
                )
            }
        }
        .into()
    }
}

// Tern sizes a split to its content, so a tall note made main scroll both panes.
// As in rmon, plan it from the pty rows a little short, and let grow fill the rest.
fn split_h(app: &App) -> ui::Extent {
    let chrome = CHROME_PX + if app.newer.is_some() { NOTICE_PX } else { 0.0 };
    let lines = (f64::from(app.rows) - chrome / LINE_PX - SLACK_LINES).max(MIN_LINES);
    ui::Extent::Ch((lines * app.cell_h / app.cell_w).floor())
}

fn head(app: &App) -> Node<Msg> {
    match (app.screen, &app.note) {
        (Screen::Note, Some(note)) if app.narrow() => ui::text(vec![
            ui::span(note.title.clone()).style("strong"),
            ui::span("  "),
            ui::span(note.path.clone()).style("path"),
        ])
        .key("head")
        .into(),
        _ => ui::text(breadcrumb(app)).key("head").tone("muted").into(),
    }
}

fn root_name(app: &App) -> String {
    app.vault
        .root()
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "rbook".to_owned())
}

pub fn notice(version: &str) -> String {
    format!("rbook {version} is available: run `rbook update`")
}

pub fn breadcrumb(app: &App) -> String {
    let mut parts = vec![root_name(app)];
    parts.extend(
        app.dir
            .split('/')
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
    );
    parts.join(" / ")
}

pub fn stem(path: &str) -> &str {
    let name = vault::name(path);
    match name.rfind('.') {
        Some(at) if at > 0 => &name[..at],
        _ => name,
    }
}

fn row_key(seed: impl Hash) -> String {
    let mut hasher = DefaultHasher::new();
    seed.hash(&mut hasher);
    format!("n{:016x}", hasher.finish())
}

fn open_note(path: &str) -> impl Fn(&str) -> Msg + Send + Sync + 'static {
    let path = path.to_owned();
    move |_| Msg::OpenNote(path.clone())
}

fn muted(key: &str, text: impl Into<String>) -> Node<Msg> {
    ui::text(text.into()).key(key).tone("muted").into()
}

fn list_body(app: &App) -> Node<Msg> {
    if !app.query.trim().is_empty() {
        return search_body(app);
    }
    if app.vault.notes().is_empty() {
        let root = app.vault.root().display().to_string();
        return muted("list", format!("No Markdown files in {root}"));
    }
    let mut rows: Vec<Node<Msg>> = Vec::new();
    if !app.dir.is_empty() {
        rows.push(ui::item("..").key("up").on_select(|_| Msg::Up).into());
    }
    for entry in app.vault.children(&app.dir) {
        let row = match entry {
            Entry::Dir(dir) => {
                let label = format!("{}/", vault::name(&dir));
                ui::item(label)
                    .key(row_key(("dir", dir.as_str())))
                    .on_select(move |_| Msg::OpenDir(dir.clone()))
            }
            Entry::Note(path) => ui::item(vault::name(&path).to_owned())
                .key(row_key(("note", path.as_str())))
                .on_select(open_note(&path)),
        };
        rows.push(row.into());
    }
    ui::list().key("list").role(LIST).children(rows).into()
}

fn search_body(app: &App) -> Node<Msg> {
    if app.find == Find::Text {
        return hits_body(app);
    }
    let results = app.results();
    if results.is_empty() {
        return muted("list", "No matches");
    }
    let rows = results.into_iter().map(|path| {
        let dir = vault::parent(path);
        let detail = if dir.is_empty() { "/" } else { dir };
        ui::item(stem(path).to_owned())
            .key(row_key(("note", path)))
            .detail(detail.to_owned())
            .on_select(open_note(path))
    });
    ui::list().key("list").role(LIST).children(rows).into()
}

fn hits_body(app: &App) -> Node<Msg> {
    let Some(hits) = app.hits() else {
        return muted("list", "Indexing notes…");
    };
    if hits.is_empty() {
        return muted("list", "No matches");
    }
    let rows = hits.into_iter().map(|hit| {
        let key = row_key(("hit", hit.path.as_str()));
        let (path, line) = (hit.path.clone(), hit.line);
        ui::item(hit.path)
            .key(key)
            .detail(hit.snippet)
            .on_select(move |_| Msg::OpenHit(path.clone(), line))
    });
    ui::list().key("list").role(HITS).children(rows).into()
}

fn note_body(app: &App) -> Vec<Node<Msg>> {
    let Some(note) = &app.note else {
        return vec![muted("hint", "Pick a note")];
    };
    let mut nodes = Vec::new();
    if !app.narrow() {
        nodes.push(
            ui::text(note.title.clone())
                .key("title")
                .tone("accent")
                .into(),
        );
    }
    if app.links_open {
        nodes.push(links(note));
    }
    nodes.push(match &note.error {
        Some(err) => ui::text(err.clone()).key("doc").tone("error").into(),
        None => document(note),
    });
    nodes
}

fn links(note: &Note) -> Node<Msg> {
    if note.links.is_empty() {
        return muted("links", "No links");
    }
    let rows = note.links.iter().enumerate().map(|(i, link)| {
        let row = ui::item(link.label.clone()).key(row_key((i, link.target.as_str())));
        match &link.path {
            Some(path) => row.detail(path.clone()).on_select(open_note(path)),
            None => row.detail("missing").disabled(true),
        }
    });
    ui::list().key("links").children(rows).into()
}

fn document(note: &Note) -> Node<Msg> {
    let marks = note
        .marks
        .iter()
        .map(|m| ui::span(m.clone()).style("link"))
        .collect::<Vec<_>>();
    ui::md(note.source.clone()).key("doc").marks(marks).into()
}

fn dock(app: &App) -> Node<Msg> {
    let mut items: Vec<Node<Msg>> = Vec::new();
    if app.screen == Screen::Note || !app.dir.is_empty() || !app.query.is_empty() {
        items.push(button("back", "Back", Msg::Back));
    }
    if app.narrow() && app.screen == Screen::Note {
        items.push(button("files", "Files", Msg::Files));
    } else if !app.narrow() && app.note.is_some() {
        let toggle = ui::button("Files")
            .key("files")
            .on(!app.list_hidden)
            .on_click(Msg::ToggleList);
        items.push(toggle.into());
    }
    let links_shown = app.screen == Screen::Note || !app.narrow();
    if let Some(note) = app
        .note
        .as_ref()
        .filter(|n| n.error.is_none() && links_shown)
    {
        let label = format!("Links {}", note.links.len());
        let toggle = ui::button(label)
            .key("links")
            .on(app.links_open)
            .on_click(Msg::ToggleLinks);
        items.push(toggle.into());
    }
    if !app.query.is_empty() {
        items.push(quiet("clear", "×", Msg::ClearSearch));
    }
    items.push(ui::spacer().key("gap").size("none").grow(1.0).into());
    items.push(quiet("quit", "Quit", Msg::Quit));
    let find = ui::tabs()
        .key("find")
        .variant(ui::TabsVariant::Segmented)
        .tab(NAMES, "Names")
        .tab(TEXT, "Text")
        .active(match app.find {
            Find::Names => NAMES,
            Find::Text => TEXT,
        })
        .on_select(|tab| {
            Msg::Find(match tab {
                TEXT => Find::Text,
                _ => Find::Names,
            })
        });
    let search = ui::row()
        .key("find-row")
        .gap("sm")
        .align("center")
        .child(find)
        .child(search(app));
    ui::col()
        .child(ui::row().key("bar").gap("sm").children(items))
        .child(search)
        .into()
}

const NAMES: &str = "names";
const TEXT: &str = "text";

fn quiet(key: &str, label: &str, msg: Msg) -> Node<Msg> {
    ui::button(label)
        .key(key)
        .variant("quiet")
        .on_click(msg)
        .into()
}

fn button(key: &str, label: &str, msg: Msg) -> Node<Msg> {
    ui::button(label).key(key).on_click(msg).into()
}

fn search(app: &App) -> Node<Msg> {
    ui::input()
        .key("search")
        .grow(1.0)
        .text(app.query.clone())
        .cursor(app.query.encode_utf16().count())
        .placeholder(match app.find {
            Find::Names => "Search file names",
            Find::Text => "Search inside notes",
        })
        .clear(true)
        .on_action("clear", Msg::ClearSearch)
        .on_focus(Msg::FocusSearch)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::NoteLink;
    use crate::vault::Vault;
    use std::path::PathBuf;

    fn app(cols: u32) -> App {
        let paths = ["b.md", "a/x.md", "a/y.md", "c/z.md"].map(String::from);
        let mut app = App::new(Vault::from_paths(
            PathBuf::from("/notes/brain"),
            paths.to_vec(),
        ));
        app.cols = cols;
        app.cell_w = 8.0;
        app
    }

    fn key(node: &Node<Msg>) -> &str {
        node.props()
            .get("key")
            .and_then(|v| v.as_str())
            .unwrap_or("")
    }

    fn find<'a>(node: &'a Node<Msg>, k: &str) -> Option<&'a Node<Msg>> {
        if key(node) == k {
            return Some(node);
        }
        node.child_nodes().iter().find_map(|c| find(c, k))
    }

    fn regions(app: &App) -> (Node<Msg>, Node<Msg>) {
        let caps = Capabilities {
            kinds: vec![kind::SPLIT.into()],
            ..Default::default()
        };
        let v = ViewState::new(app, Layout::for_host(&caps)).build(app);
        let [main, dock, _] = v.regions();
        (main.cloned().expect("main"), dock.cloned().expect("dock"))
    }

    fn bar(dock: &Node<Msg>) -> &Node<Msg> {
        dock.child_nodes()
            .iter()
            .find(|n| key(n) == "bar")
            .expect("bar")
    }

    fn labels(list: &Node<Msg>) -> Vec<String> {
        list.child_nodes()
            .iter()
            .map(|n| n.props()["label"].as_str().unwrap_or("").to_owned())
            .collect()
    }

    fn with_note(mut app: App) -> App {
        app.screen = Screen::Note;
        app.note = Some(Note {
            path: "a/x.md".into(),
            title: "x".into(),
            source: "see [[y]] and [[gone]]".into(),
            marks: vec!["[[y]]".into(), "[[gone]]".into()],
            links: vec![
                NoteLink {
                    label: "y".into(),
                    target: "y".into(),
                    path: Some("a/y.md".into()),
                },
                NoteLink {
                    label: "gone".into(),
                    target: "gone".into(),
                    path: None,
                },
            ],
            error: None,
            line: None,
        });
        app
    }

    fn on_disk(name: &str, cols: u32) -> App {
        let root = std::env::temp_dir().join(format!("rbook-view-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("zoo")).expect("temp dir");
        std::fs::write(root.join("plan.md"), "# Plan\n\nA zebra crossing.\n").expect("note");
        std::fs::write(root.join("zoo/visit.md"), "We saw a zebra.\n").expect("note");
        let mut app = App::new(Vault::from_paths(&root, ["plan.md", "zoo/visit.md"]));
        app.index.set(crate::search::TextIndex::build(&app.vault));
        let _ = std::fs::remove_dir_all(&root);
        app.cols = cols;
        app
    }

    #[test]
    fn the_dock_switches_between_names_and_text_search() {
        let mut a = app(40);
        let (_, dock) = regions(&a);
        let tabs = find(&dock, "find").expect("find");
        assert_eq!(tabs.kind(), "tabs");
        assert_eq!(tabs.props()["active"], "names");
        let ids: Vec<&str> = tabs.props()["items"]
            .as_array()
            .expect("items")
            .iter()
            .map(|tab| tab["id"].as_str().unwrap_or(""))
            .collect();
        assert_eq!(ids, ["names", "text"]);
        let input = find(&dock, "search").expect("search");
        assert_eq!(input.props()["placeholder"], "Search file names");
        assert_eq!(a.update(Msg::Find(Find::Text)), crate::app::Effect::Search);
        let (_, dock) = regions(&a);
        assert_eq!(find(&dock, "find").expect("find").props()["active"], "text");
        let input = find(&dock, "search").expect("search");
        assert_eq!(input.props()["placeholder"], "Search inside notes");
    }

    #[test]
    fn text_results_show_the_path_and_the_matching_line() {
        let mut a = on_disk("hits", 40);
        a.find = Find::Text;
        a.query = "zebra".into();
        let (main, _) = regions(&a);
        let list = find(&main, "list").expect("list");
        assert_eq!(list.kind(), "list");
        assert_eq!(list.props()["role"], HITS);
        assert_eq!(labels(list), ["plan.md", "zoo/visit.md"]);
        let details: Vec<&str> = list
            .child_nodes()
            .iter()
            .map(|row| row.props()["detail"].as_str().unwrap_or(""))
            .collect();
        assert_eq!(details, ["A zebra crossing.", "We saw a zebra."]);
        a.query = "qqqq".into();
        let (main, _) = regions(&a);
        assert_eq!(
            find(&main, "list").expect("list").props()["text"],
            "No matches"
        );
        a.find = Find::Names;
        a.query = "visit".into();
        let (main, _) = regions(&a);
        let list = find(&main, "list").expect("list");
        assert_eq!(list.props()["role"], LIST);
        assert_eq!(labels(list), ["visit"]);
    }

    #[test]
    fn text_results_wait_for_the_index_and_widen_the_side_column() {
        let mut a = app(200);
        a.find = Find::Text;
        let (main, _) = regions(&a);
        assert_eq!(
            find(&main, "split").expect("split").props()["sizes"][0],
            LIST_BASIS
        );
        a.query = "x".into();
        let (main, _) = regions(&a);
        assert_eq!(
            find(&main, "split").expect("split").props()["sizes"][0],
            HITS_BASIS
        );
        let waiting = find(&main, "list").expect("list");
        assert_eq!(waiting.props()["text"], "Indexing notes…");
    }

    #[test]
    fn root_list_has_head_search_and_dirs_before_notes() {
        let (main, dock) = regions(&app(40));
        assert_eq!(main.kind(), "col");
        assert_eq!(key(&main.child_nodes()[0]), "head");
        let top: Vec<&str> = dock.child_nodes().iter().map(key).collect();
        assert_eq!(top, ["bar", "find-row"]);
        let row: Vec<&str> = dock.child_nodes()[1]
            .child_nodes()
            .iter()
            .map(key)
            .collect();
        assert_eq!(row, ["find", "search"]);
        assert_eq!(find(&dock, "search").expect("search").kind(), "input");
        let strip = bar(&dock);
        assert_eq!(strip.kind(), "row");
        let buttons: Vec<&str> = strip.child_nodes().iter().map(key).collect();
        assert_eq!(buttons, ["gap", "quit"]);
        let list = find(&main, "list").expect("list");
        assert_eq!(list.kind(), "list");
        assert_eq!(labels(list), ["a/", "c/", "b.md"]);
        let keys: Vec<&str> = list.child_nodes().iter().map(key).collect();
        assert!(keys.iter().all(|k| k.len() == 17 && k.starts_with('n')));
        assert_eq!(keys.len(), 3);
        assert!(keys[0] != keys[1] && keys[1] != keys[2] && keys[0] != keys[2]);
    }

    #[test]
    fn newer_release_is_announced_under_the_head() {
        let mut app = app(40);
        assert!(find(&regions(&app).0, "update").is_none());
        app.newer = Some("9.9.9".into());
        let (main, _) = regions(&app);
        let top: Vec<&str> = main.child_nodes().iter().map(key).take(2).collect();
        assert_eq!(top, ["head", "update"]);
        let text = main.child_nodes()[1].props()["text"].as_str().unwrap_or("");
        assert!(text.contains("9.9.9") && text.contains("rbook update"));
    }

    fn row<'a>(list: &'a Node<Msg>, label: &str) -> &'a Node<Msg> {
        list.child_nodes()
            .iter()
            .find(|n| n.props()["label"] == label)
            .expect("row")
    }

    #[test]
    fn note_row_key_follows_the_path_not_the_position() {
        let mut a = app(40);
        a.dir = "a".into();
        let (main, _) = regions(&a);
        let folder = key(row(find(&main, "list").expect("list"), "y.md")).to_owned();
        a.dir.clear();
        a.query = "y".into();
        let (main, dock) = regions(&a);
        let results = find(&main, "list").expect("list");
        assert_eq!(key(row(results, "y")), folder);
        let buttons: Vec<&str> = bar(&dock).child_nodes().iter().map(key).collect();
        assert_eq!(buttons, ["back", "clear", "gap", "quit"]);
    }

    #[test]
    fn subdir_list_starts_with_up() {
        let mut a = app(40);
        a.dir = "a".into();
        let (main, dock) = regions(&a);
        let list = find(&main, "list").expect("list");
        assert_eq!(labels(list), ["..", "x.md", "y.md"]);
        assert!(find(bar(&dock), "back").is_some());
    }

    #[test]
    fn search_replaces_folder_rows() {
        let mut a = app(40);
        a.query = "z".into();
        let (main, _) = regions(&a);
        let list = find(&main, "list").expect("list");
        assert_eq!(list.kind(), "list");
        assert_eq!(labels(list), ["z"]);
        assert_eq!(list.child_nodes()[0].props()["detail"], "c");
        a.query = "qqq".into();
        let (main, _) = regions(&a);
        let none = find(&main, "list").expect("list");
        assert_eq!(none.kind(), "text");
    }

    #[test]
    fn narrow_note_shows_marked_md_and_files() {
        let a = with_note(app(40));
        let (main, dock) = regions(&a);
        let doc = find(&main, "doc").expect("doc");
        assert_eq!(doc.kind(), "md");
        assert_eq!(doc.props()["marks"].as_array().map(Vec::len), Some(2));
        let buttons: Vec<&str> = bar(&dock).child_nodes().iter().map(key).collect();
        assert_eq!(buttons, ["back", "files", "links", "gap", "quit"]);
        assert!(find(&main, "list").is_none() && find(&main, "split").is_none());
    }

    #[test]
    fn wide_note_shows_both_columns_and_a_files_toggle() {
        let a = with_note(app(200));
        let (main, dock) = regions(&a);
        assert_eq!(key(&main.child_nodes()[0]), "head");
        let split = main
            .child_nodes()
            .iter()
            .find(|node| node.kind() == kind::SPLIT)
            .expect("a split sized directly by the screen's main region");
        assert_eq!(split.props()["grow"], 1.0);
        assert!(
            split.props()["h"]
                .as_str()
                .is_some_and(|h| h.ends_with("ch"))
        );
        let [files, note] = split.child_nodes() else {
            panic!("the list and note must occupy separate split panes");
        };
        assert_eq!(files.kind(), "list");
        assert_eq!(files.props()["role"], LIST);
        assert!(find(note, "doc").is_some());
        assert_eq!(main.child_nodes()[0].props()["text"], "brain");
        let buttons: Vec<&str> = bar(&dock).child_nodes().iter().map(key).collect();
        assert_eq!(buttons, ["back", "files", "links", "gap", "quit"]);
        let files = find(bar(&dock), "files").expect("files");
        assert_eq!(files.props()["on"], true);
    }

    #[test]
    fn a_host_without_split_keeps_the_sticky_row_and_width_caps() {
        let mut app = with_note(app(200));
        // The scroll feature is an operation, not support for a layout kind.
        let caps = Capabilities {
            features: vec!["scroll".into(), "styles".into()],
            ..Default::default()
        };
        for (query, basis, max_w) in [("", LIST_BASIS, "32ch"), ("x", HITS_BASIS, "60ch")] {
            app.find = Find::Text;
            app.query = query.into();
            let v = ViewState::new(&app, Layout::for_host(&caps)).build(&app);
            let row = find(v.regions()[0].unwrap(), "split").unwrap();
            assert_eq!(row.kind(), "row");
            let side = &row.child_nodes()[0];
            assert_eq!(side.props()["role"], SIDE);
            assert_eq!(side.props()["basis"], basis);
            assert_eq!(side.props()["max"]["w"], max_w);
            assert!(find(side, "list").is_some());
            assert!(find(&row.child_nodes()[1], "doc").is_some());
        }
    }

    #[test]
    fn a_hidden_list_leaves_the_note_alone_until_a_search_needs_it() {
        let mut a = with_note(app(200));
        a.update(Msg::ToggleList);
        let (main, dock) = regions(&a);
        assert!(find(&main, "side").is_none() && find(&main, "list").is_none());
        let split = find(&main, "split").expect("split");
        let [pane] = split.child_nodes() else {
            panic!("a closed list must leave no draggable divider");
        };
        assert_eq!(key(pane), "pane");
        assert!(find(pane, "doc").is_some());
        assert_eq!(split.props()["sizes"][0], 1.0);
        assert_eq!(
            find(bar(&dock), "files").expect("files").props()["on"],
            false
        );
        a.query = "y".into();
        let (main, _) = regions(&a);
        assert!(find(&main, "split").and_then(|s| find(s, "list")).is_some());
        a.query.clear();
        a.cols = 40;
        let (main, dock) = regions(&a);
        assert!(find(&main, "doc").is_some());
        assert!(
            find(bar(&dock), "files")
                .expect("files")
                .props()
                .get("on")
                .is_none()
        );
    }

    #[test]
    fn files_ease_between_the_settled_layouts() {
        use tern_sdk::reconcile::Doc;

        let mut a = with_note(app(200));
        let mut state = ViewState::new(&a, Layout::Split);
        let mut now = Instant::now();
        for (from, to) in [(LIST_BASIS, 0.0), (0.0, LIST_BASIS)] {
            let before = Doc::from_view(state.build(&a)).unwrap();
            a.update(Msg::ToggleList);
            assert!(!state.advance(&a, true, false, now));
            assert_eq!(state.share, from);
            let first = Doc::from_view(state.build(&a)).unwrap();
            assert_eq!(before.regions()[0], first.regions()[0]);
            assert!(state.advance(&a, false, false, now + SLIDE / 2));
            assert_eq!(state.share, to + (from - to) / 8.0);
            now += SLIDE;
            assert!(state.advance(&a, false, false, now));
            assert_eq!(state.share, to);
            assert_eq!(state.frame_left(now), None);
            let at_rest = ViewState::new(&a, Layout::Split).build(&a);
            assert_eq!(
                Doc::from_view(state.build(&a)).unwrap(),
                Doc::from_view(at_rest).unwrap()
            );
        }
    }

    #[test]
    fn another_click_reverses_from_the_frame_on_screen() {
        let mut a = with_note(app(200));
        let mut state = ViewState::new(&a, Layout::Split);
        let start = Instant::now();
        a.update(Msg::ToggleList);
        state.advance(&a, true, false, start);
        state.advance(&a, false, false, start + SLIDE / 2);
        let middle = state.share;
        let reverse = start + SLIDE / 2 + FRAME / 2;
        a.update(Msg::ToggleList);
        assert!(!state.advance(&a, true, false, reverse));
        assert_eq!(state.share, middle);
        state.advance(&a, false, false, reverse + SLIDE / 2);
        assert_eq!(state.share, LIST_BASIS + (middle - LIST_BASIS) / 8.0);
        state.advance(&a, false, false, reverse + SLIDE);
        assert_eq!(state.share, LIST_BASIS);
    }

    #[test]
    fn reduce_motion_settles_a_click_or_an_ongoing_slide() {
        let mut a = with_note(app(200));
        let mut state = ViewState::new(&a, Layout::Split);
        let now = Instant::now();
        a.update(Msg::ToggleList);
        assert!(state.advance(&a, true, true, now));
        assert_eq!(state.share, 0.0);
        assert_eq!(state.frame_left(now), None);
        a.update(Msg::ToggleList);
        state.advance(&a, true, false, now);
        state.advance(&a, false, false, now + FRAME);
        assert!(state.advance(&a, false, true, now + FRAME));
        assert_eq!(state.share, LIST_BASIS);
        assert_eq!(state.frame_left(now + FRAME), None);
    }

    #[test]
    fn a_search_reveals_the_hits_without_waiting_for_a_slide() {
        let mut a = with_note(app(200));
        let mut state = ViewState::new(&a, Layout::Split);
        let now = Instant::now();
        a.update(Msg::ToggleList);
        state.advance(&a, true, false, now);
        state.advance(&a, false, false, now + FRAME);
        a.find = Find::Text;
        a.query = "note".into();
        state.advance(&a, false, false, now + FRAME);
        assert_eq!(state.share, HITS_BASIS);
        assert_eq!(state.frame_left(now + FRAME), None);
    }

    #[test]
    fn the_files_toggle_waits_for_a_note() {
        let (_, dock) = regions(&app(200));
        assert!(find(bar(&dock), "files").is_none());
    }

    #[test]
    fn narrow_list_screen_hides_links_of_the_open_note() {
        let mut a = with_note(app(40));
        a.screen = Screen::List;
        let (main, dock) = regions(&a);
        assert!(find(&main, "list").is_some());
        assert!(find(&main, "doc").is_none() && find(&main, "split").is_none());
        assert!(find(bar(&dock), "links").is_none());
        a.cols = 200;
        let (_, dock) = regions(&a);
        assert!(find(bar(&dock), "links").is_some());
    }

    #[test]
    fn open_links_come_before_md_and_missing_is_disabled() {
        let mut a = with_note(app(40));
        a.links_open = true;
        let (main, _) = regions(&a);
        let kinds: Vec<&str> = main.child_nodes().iter().map(Node::kind).collect();
        assert_eq!(kinds, ["text", "list", "md"]);
        let links = &main.child_nodes()[1];
        assert_eq!(links.child_nodes()[1].props()["disabled"], true);
        assert!(links.child_nodes()[0].props().get("disabled").is_none());
    }

    #[test]
    fn dock_buttons_use_the_default_size() {
        let mut searching = app(40);
        searching.query = "x".into();
        for app in [with_note(app(40)), with_note(app(120)), searching] {
            let (_, dock) = regions(&app);
            let buttons: Vec<_> = bar(&dock)
                .child_nodes()
                .iter()
                .filter(|n| n.kind() == "button")
                .collect();
            assert!(buttons.len() >= 3);
            assert!(buttons.iter().all(|n| n.props().get("size").is_none()));
        }
    }
}
