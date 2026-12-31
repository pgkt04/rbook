pub mod chart;
mod doc;
pub mod graph;

pub use doc::STYLE as DOC_STYLE;

use std::hash::{DefaultHasher, Hash, Hasher};

use tern_sdk::Capabilities;
use tern_sdk::ui::{self, Node, View, html};
use tern_sdk::wire::{feature, kind};

use crate::app::{App, Find, Msg, Screen};
use crate::graph::Scope;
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
const GLIDE_MS: u32 = 200;
const WIDE_CRUMBS: u32 = 6;
const NARROW_CRUMBS: u32 = 3;

// A layout transition translates the note *inside* its new clip. Instead
// animate the actual split pane, so the scrollport follows its contents.
// Override Tern's inline share only while closed; leave dragging immediate.
pub const SPLIT_STYLE: &str = r#"
.sf-split[data-role="rbook.files"]:not(.held) > .sf-split-box > .sf-split-pane:first-child,
.sf-split[data-role="rbook.note"] > .sf-split-box > .sf-split-pane:first-child {
  transition: flex-grow 200ms cubic-bezier(0.3, 0.2, 0.5, 1);
}
.sf-split[data-role^="rbook.note"] > .sf-split-box > .sf-split-pane:first-child {
  flex-grow: 0 !important;
  pointer-events: none;
}
.sf-split[data-role^="rbook.note"] > .sf-split-box > .sf-split-handle {
  display: none;
}
"#;

// rsttyd replaces the node whose role changes. Put the role on the note
// so the sticky column and its row can finish their transitions.
pub const STICKY_STYLE: &str = r#"
[data-role="rbook.row"], [data-role="rbook.side"] {
  transition-duration: var(--rbook-glide, 200ms);
  transition-timing-function: cubic-bezier(0.3, 0.2, 0.5, 1);
}
[data-role="rbook.row"] {
  transition-property: column-gap;
}
[data-role="rbook.row"]:has(> [data-role$=".still"]) {
  --rbook-glide: 0s;
}
[data-role="rbook.row"]:has(> [data-role^="rbook.note"]) {
  column-gap: 0;
}
[data-role="rbook.side"] {
  position: sticky;
  top: 12px;
  align-self: flex-start;
  overflow: clip;
  transition-property: flex-basis, max-width, content-visibility;
  transition-behavior: allow-discrete;
}
[data-role="rbook.side"]:has(+ [data-role^="rbook.note"]) {
  flex-basis: 0% !important;
  max-width: 0 !important;
  content-visibility: hidden;
  pointer-events: none;
}
[data-role="rbook.side"] :is([data-role="rbook.list"], [data-role="rbook.hits"]) {
  max-height: calc(100vh - var(--sf-dock-h, 6em) - 6em);
}
.sf-measure:has(> .net) {
  height: 100%;
  gap: 10px;
  padding-bottom: calc(var(--sf-dock-h, 6em) + 12px) !important;
}
.view {
  --grow: 240ms cubic-bezier(0.2, 0.7, 0.3, 1);
  touch-action: pan-x pan-y;
}
.view > .plane { transition: width var(--grow), height var(--grow); }
.net:has(> .jump) > .view { --grow: 0s; }
.strips {
  position: absolute;
  inset: 0;
  visibility: hidden;
  pointer-events: none;
}
.col, .row {
  --low: calc(0.5 / var(--zoom));
  --at: calc(100% * clamp(
    var(--low) + (var(--low) - var(--f)) * 0.02,
    var(--f),
    1 - var(--low) - (var(--f) - 1 + var(--low)) * 0.02
  ));
  position: absolute;
}
.col {
  --f: calc(var(--x) / 128);
  left: var(--at);
  top: 0;
  bottom: 0;
  scroll-snap-align: none center;
  transition: left var(--grow), scroll-snap-align 280ms step-end allow-discrete;
}
.row {
  --f: calc(var(--y) / 128);
  top: var(--at);
  left: 0;
  right: 0;
  scroll-snap-align: center none;
  transition: top var(--grow), scroll-snap-align 280ms step-end allow-discrete;
}
.net:has(> .z0) :is(.col:not(.x64), .row:not(.y64)) { scroll-snap-align: none; }
@media (prefers-reduced-motion: reduce) {
  .view { --grow: 80ms step-end; }
}
@media (pointer: coarse) {
  [data-role="rbook.scope"] > .zooms > button { min-width: 44px; min-height: 44px; }
}
[data-role="rbook.doc"] { font: 15px/1.65 var(--sf-sans); }
.folder, .now, .dot::after { font-family: var(--sf-sans); }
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

const OVERLAY: &str = "rmux-overlay";
pub const OVERLAY_ROLE: &str = "rmux.overlay";

// A page lower than this is a phone on its side.
const LOW_PX: f64 = 480.;

#[derive(Clone, Copy)]
pub struct Host {
    pub layout: Layout,
    styles: bool,
    crumbs: bool,
    graph: bool,
    // Says where a scrolled view rests.
    pub reports: bool,
    // Can leave its grid alive under a page, and so report the mouse there.
    pub charts: bool,
    // Is rmux, which does that for a page in its own role and keeps its status line below.
    pub overlay: bool,
}

impl Host {
    pub fn of(caps: &Capabilities) -> Self {
        Self {
            layout: if caps.has_kind(kind::SPLIT) {
                Layout::Split
            } else {
                Layout::Row
            },
            styles: caps.has_feature(feature::STYLES),
            crumbs: caps.has_kind(kind::BREADCRUMB),
            graph: caps.has_feature(feature::STYLES) && caps.has_feature(feature::BLOBS),
            reports: caps.has_kind(kind::SCROLL),
            charts: caps.has_feature(feature::STYLES)
                && caps.has_feature(feature::BLOBS)
                && (caps.has_feature(feature::FLOW) || caps.has_feature(OVERLAY)),
            overlay: caps.has_feature(OVERLAY),
        }
    }

    // A finger's drag reaches a program as the wheel, so a phone keeps the scrolled view,
    // on its side too.
    fn moused(self, app: &App) -> bool {
        let low = self.layout == Layout::Row && f64::from(app.rows) * app.cell_h < LOW_PX;
        matches!(app.screen, Screen::Graph(_)) && !app.narrow() && !low
    }

    pub fn charted(self, app: &App) -> bool {
        self.charts && self.moused(app)
    }

    pub fn chart(
        self,
        app: &App,
        plot: &graph::Plot,
        links: &[String],
        level: i32,
        apart: Option<usize>,
    ) -> View<Msg> {
        let bars = [top(app, self).into(), dock(app, self)];
        View::new()
            .main(ui::col().child(html::div().key("stand").class("stand")))
            .layer(chart::page(app, self, plot, links, level, apart, bars))
    }

    // A note's links are elements that take a click; without them it cannot be read here.
    pub fn draws(caps: &Capabilities) -> bool {
        caps.has_kind(kind::EL)
    }

    // `still` is Reduce Motion: the panes then jump instead of gliding.
    pub fn view(self, app: &App, still: bool) -> View<Msg> {
        View::new()
            .main(main(app, self, still))
            .dock(dock(app, self))
    }

    pub fn graph(
        self,
        app: &App,
        plot: &graph::Plot,
        links: &[String],
        aim: graph::Aim,
    ) -> View<Msg> {
        let main = top(app, self).children(graph::body(app, self, plot, links, aim));
        View::new().main(main).dock(dock(app, self))
    }
}

fn top(app: &App, host: Host) -> ui::Col<Msg> {
    let mut col = ui::col().child(head(app, host));
    if let Some(version) = &app.newer {
        col = col.child(muted("update", notice(version)));
    }
    col
}

fn main(app: &App, host: Host, still: bool) -> Node<Msg> {
    let col = top(app, host);
    if app.narrow() {
        return if app.screen == Screen::List {
            col.child(list_body(app))
        } else {
            col.children(note_body(app))
        }
        .into();
    }
    let basis = if app.text_search() {
        HITS_BASIS
    } else {
        LIST_BASIS
    };
    let collapsed = app.list_collapsed();
    let pane = ui::col().key("pane").children(note_body(app));
    // With styles, keep both panes mounted. A Files click changes only
    // the role and button, even with thousands of rows.
    let role = match (collapsed, still) {
        (false, false) => "rbook.files",
        (true, false) => "rbook.note",
        (false, true) => "rbook.files.still",
        (true, true) => "rbook.note.still",
    };
    let (list, pane) = if host.styles {
        (Some(list_body(app)), pane)
    } else {
        let list = (!collapsed).then(|| list_body(app).prop("motionKey", "list"));
        (list, pane.prop("motionKey", "note"))
    };
    let panes: Node<Msg> = match host.layout {
        Layout::Split => {
            let mut split = ui::split().h(split_h(app)).grow(1.0);
            if host.styles {
                split = split.role(role);
            }
            // Keep the note in its scrolling pane; no list means no handle.
            let split = if let Some(list) = list {
                split.sizes(vec![basis, 1.0 - basis]).child(list)
            } else {
                split.sizes(vec![1.0])
            };
            split.child(pane).into()
        }
        Layout::Row => {
            let mut row = ui::row().align("start").gap("md");
            if let Some(list) = list {
                let max_ch = if app.text_search() {
                    HITS_MAX_CH
                } else {
                    LIST_MAX_CH
                };
                let side = ui::col()
                    .key("side")
                    .role(SIDE)
                    .basis(basis)
                    .max(ui::Bound::w(ui::Extent::Ch(max_ch)))
                    .shrink(0.0)
                    .child(list);
                row = row.child(side);
            }
            let mut pane = pane.basis(0.0).grow(1.0);
            if host.styles {
                row = row.role("rbook.row");
                pane = pane.role(role);
            }
            row.child(pane).into()
        }
    };
    let mut panes = panes.key("split");
    if !host.styles {
        panes = panes
            .prop("transition", "layout")
            .prop("transitionMs", if still { 0 } else { GLIDE_MS });
    }
    col.child(panes).into()
}

// Tern sizes a split to its content, so a tall note made main scroll both panes.
// As in rmon, plan it from the pty rows a little short, and let grow fill the rest.
fn split_h(app: &App) -> ui::Extent {
    let chrome = CHROME_PX + if app.newer.is_some() { NOTICE_PX } else { 0.0 };
    let lines = (f64::from(app.rows) - chrome / LINE_PX - SLACK_LINES).max(MIN_LINES);
    ui::Extent::Ch((lines * app.cell_h / app.cell_w).floor())
}

fn head(app: &App, host: Host) -> Node<Msg> {
    match (app.screen, &app.note) {
        (Screen::Note, Some(note)) if app.narrow() => {
            let mut steps = steps(app, vault::parent(&note.path));
            steps.push(Step {
                path: note.path.clone(),
                label: vault::name(&note.path).to_owned(),
            });
            if note.headed() {
                return crumbs(&steps, "head", app, host);
            }
            let title = ui::text(vec![ui::span(note.title.clone()).style("strong")]);
            ui::row()
                .key("head")
                .gap("sm")
                .align("center")
                .wrap(true)
                .child(title.key("title"))
                .child(crumbs(&steps, "trail", app, host))
                .into()
        }
        _ => crumbs(&trail(app), "head", app, host),
    }
}

// Every step but the last opens its folder. A crumb's id is "/" and the path:
// never empty, and never a node's id, where a select would go first.
fn crumbs(steps: &[Step], key: &str, app: &App, host: Host) -> Node<Msg> {
    if host.crumbs {
        let items: Vec<ui::Crumb> = steps
            .iter()
            .map(|step| ui::Crumb::new(format!("/{}", step.path), step.label.clone()))
            .collect();
        let max = if app.narrow() {
            NARROW_CRUMBS
        } else {
            WIDE_CRUMBS
        };
        return ui::breadcrumb()
            .key(key)
            .variant(ui::BreadcrumbVariant::Path)
            .max(max)
            .items(items)
            .on_select(|id| Msg::OpenDir(id.strip_prefix('/').unwrap_or(id).to_owned()))
            .into();
    }
    let last = steps.len() - 1;
    let mut row = ui::row().key(key).gap("xs").align("center").wrap(true);
    for (i, step) in steps.iter().enumerate() {
        let crumb = ui::button(step.label.clone())
            .key(format!("c{i}"))
            .variant("quiet")
            .size("sm");
        row = if i == last {
            row.child(crumb.disabled(true))
        } else {
            row.child(crumb.on_click(Msg::OpenDir(step.path.clone())))
                .child(muted(&format!("s{i}"), "/"))
        };
    }
    row.into()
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

pub struct Step {
    pub path: String,
    pub label: String,
}

// The listed folder's ancestors from the vault root down, itself last.
pub fn trail(app: &App) -> Vec<Step> {
    steps(app, &app.dir)
}

pub fn steps(app: &App, dir: &str) -> Vec<Step> {
    let mut steps = vec![Step {
        path: String::new(),
        label: root_name(app),
    }];
    for name in dir.split('/').filter(|s| !s.is_empty()) {
        let path = match steps.last() {
            Some(up) if !up.path.is_empty() => format!("{}/{name}", up.path),
            _ => name.to_owned(),
        };
        steps.push(Step {
            path,
            label: name.to_owned(),
        });
    }
    steps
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

fn listing(role: &str, rows: impl IntoIterator<Item = impl Into<Node<Msg>>>) -> Node<Msg> {
    ui::list().key("list").role(role).children(rows).into()
}

fn no_rows(text: impl Into<String>) -> Node<Msg> {
    muted("list", text)
}

fn list_body(app: &App) -> Node<Msg> {
    if !app.query.trim().is_empty() {
        return search_body(app);
    }
    if app.vault.notes().is_empty() {
        let root = app.vault.root().display().to_string();
        return no_rows(format!("No Markdown files in {root}"));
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
    listing(LIST, rows)
}

fn search_body(app: &App) -> Node<Msg> {
    if app.find == Find::Text {
        return hits_body(app);
    }
    let results = app.results();
    if results.is_empty() {
        return no_rows("No matches");
    }
    let rows = results.into_iter().map(|path| {
        let dir = vault::parent(path);
        let detail = if dir.is_empty() { "/" } else { dir };
        ui::item(stem(path).to_owned())
            .key(row_key(("note", path)))
            .detail(detail.to_owned())
            .on_select(open_note(path))
    });
    listing(LIST, rows)
}

fn hits_body(app: &App) -> Node<Msg> {
    let Some(hits) = app.hits() else {
        return no_rows("Indexing notes…");
    };
    if hits.is_empty() {
        return no_rows("No matches");
    }
    let rows = hits.into_iter().map(|hit| {
        let key = row_key(("hit", hit.path.as_str()));
        let (path, line) = (hit.path.clone(), hit.line);
        ui::item(hit.path)
            .key(key)
            .detail(hit.snippet)
            .on_select(move |_| Msg::OpenHit(path.clone(), line))
    });
    listing(HITS, rows)
}

fn note_body(app: &App) -> Vec<Node<Msg>> {
    let Some(note) = &app.note else {
        return vec![muted("hint", "Pick a note")];
    };
    let mut nodes = Vec::new();
    if !app.narrow() && !note.headed() {
        nodes.push(
            ui::text(note.title.clone())
                .key("title")
                .tone("accent")
                .into(),
        );
    }
    nodes.push(match &note.error {
        Some(err) => ui::text(err.clone()).key("doc").tone("error").into(),
        None => doc::body(note),
    });
    nodes
}

fn dock(app: &App, host: Host) -> Node<Msg> {
    let mut items: Vec<Node<Msg>> = Vec::new();
    let graph = matches!(app.screen, Screen::Graph(_));
    if app.screen != Screen::List || !app.dir.is_empty() || !app.query.is_empty() {
        items.push(button("back", "Back", Msg::Back));
    }
    if app.narrow() && app.screen == Screen::Note {
        items.push(button("files", "Files", Msg::Files));
    } else if !graph && !app.narrow() && app.note.is_some() {
        let toggle = ui::button("Files")
            .key("files")
            .on(!app.list_hidden)
            .on_click(Msg::ToggleList);
        items.push(toggle.into());
    }
    if host.graph && !graph && !app.vault.notes().is_empty() {
        items.push(button("graph", "Graph", Msg::Graph(Scope::Local)));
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
        .child(ui::row().key("bar").gap("sm").wrap(true).children(items))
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
    use crate::app::Note;
    use crate::doc::tests::linked;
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
        let v = tern().view(app, false);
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

    const LINKED: &str = "see [[a/y]] and [[gone]]";

    fn with_note(mut app: App) -> App {
        app.screen = Screen::Note;
        app.note = Some(Note {
            path: "a/x.md".into(),
            title: "x".into(),
            source: LINKED.into(),
            links: linked(LINKED),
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
        assert_eq!(buttons, ["graph", "gap", "quit"]);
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
        assert_eq!(buttons, ["back", "graph", "clear", "gap", "quit"]);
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
    fn narrow_note_shows_the_text_and_files() {
        let a = with_note(app(40));
        let (main, dock) = regions(&a);
        let doc = find(&main, "doc").expect("doc");
        assert_eq!(doc.kind(), kind::EL);
        let buttons: Vec<&str> = bar(&dock).child_nodes().iter().map(key).collect();
        assert_eq!(buttons, ["back", "files", "graph", "gap", "quit"]);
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
        assert_eq!(crumbs(&main.child_nodes()[0]), [("/", "brain")]);
        let buttons: Vec<&str> = bar(&dock).child_nodes().iter().map(key).collect();
        assert_eq!(buttons, ["back", "files", "graph", "gap", "quit"]);
        let files = find(bar(&dock), "files").expect("files");
        assert_eq!(files.props()["on"], true);
    }

    fn crumbs(trail: &Node<Msg>) -> Vec<(&str, &str)> {
        assert_eq!(trail.kind(), kind::BREADCRUMB);
        trail.props()["items"]
            .as_array()
            .expect("items")
            .iter()
            .map(|crumb| {
                let text = |name| crumb[name].as_str().unwrap_or("");
                (text("id"), text("label"))
            })
            .collect()
    }

    #[test]
    fn the_head_is_a_trail_of_folders_from_the_vault_root() {
        let mut a = app(200);
        a.dir = "my notes/ünï cödé 日本/deep".into();
        let (main, _) = regions(&a);
        let head = &main.child_nodes()[0];
        assert_eq!(key(head), "head");
        assert_eq!(head.props()["variant"], "path");
        assert_eq!(head.props()["max"], 6);
        assert_eq!(
            crumbs(head),
            [
                ("/", "brain"),
                ("/my notes", "my notes"),
                ("/my notes/ünï cödé 日本", "ünï cödé 日本"),
                ("/my notes/ünï cödé 日本/deep", "deep"),
            ]
        );
        let paths: Vec<String> = trail(&a).into_iter().map(|step| step.path).collect();
        assert_eq!(
            paths,
            [
                "",
                "my notes",
                "my notes/ünï cödé 日本",
                "my notes/ünï cödé 日本/deep"
            ]
        );
    }

    #[test]
    fn a_vault_at_the_file_system_root_still_has_a_root_crumb() {
        let mut a = App::new(Vault::from_paths(PathBuf::from("/"), ["a/x.md".to_owned()]));
        a.dir = "a".into();
        let (main, _) = regions(&a);
        assert_eq!(
            crumbs(&main.child_nodes()[0]),
            [("/", "rbook"), ("/a", "a")]
        );
    }

    #[test]
    fn a_narrow_note_heads_its_title_with_the_trail_to_its_file() {
        let (main, _) = regions(&with_note(app(40)));
        let head = &main.child_nodes()[0];
        assert_eq!((head.kind(), key(head)), ("row", "head"));
        let [title, trail] = head.child_nodes() else {
            panic!("the head must be the title and the trail");
        };
        assert_eq!(title.props()["spans"][0]["t"], "x");
        assert_eq!(trail.props()["max"], 3);
        assert_eq!(
            crumbs(trail),
            [("/", "brain"), ("/a", "a"), ("/a/x.md", "x.md")]
        );
    }

    #[test]
    fn a_host_without_breadcrumb_gets_a_button_per_folder() {
        let mut a = app(200);
        a.dir = "a/b c".into();
        let v = Host::of(&Capabilities::default()).view(&a, false);
        let head = &v.regions()[0].expect("main").child_nodes()[0];
        assert_eq!((head.kind(), key(head)), ("row", "head"));
        let parts: Vec<(&str, &str, &str)> = head
            .child_nodes()
            .iter()
            .map(|n| (key(n), n.kind(), n.props()["text"].as_str().unwrap_or("")))
            .collect();
        assert_eq!(
            parts,
            [
                ("c0", "button", "brain"),
                ("s0", "text", "/"),
                ("c1", "button", "a"),
                ("s1", "text", "/"),
                ("c2", "button", "b c"),
            ]
        );
        let off = |n: &Node<Msg>| n.props().get("disabled").is_some();
        let here: Vec<bool> = head.child_nodes().iter().map(off).collect();
        assert_eq!(here, [false, false, false, false, true]);
        a.dir.clear();
        let v = Host::of(&Capabilities::default()).view(&a, false);
        let [root] = v.regions()[0].expect("main").child_nodes()[0].child_nodes() else {
            panic!("the root alone is where the list is");
        };
        assert!(off(root));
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
            let v = Host::of(&caps).view(&app, false);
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
    fn a_hidden_list_stays_mounted_until_a_search_needs_it() {
        let mut a = with_note(app(200));
        a.update(Msg::ToggleList);
        let (main, dock) = regions(&a);
        let split = find(&main, "split").expect("split");
        assert_eq!(split.props()["role"], "rbook.note");
        assert!(find(split, "list").is_some());
        assert!(find(split, "doc").is_some());
        assert_eq!(
            find(bar(&dock), "files").expect("files").props()["on"],
            false
        );
        a.query = "y".into();
        let (main, _) = regions(&a);
        let split = find(&main, "split").expect("split");
        assert_eq!(split.props()["role"], "rbook.files");
        assert_eq!(labels(find(split, "list").unwrap()), ["y"]);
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

    // What one frame carries: each op's verb and node, with the props it sets.
    fn changes(from: &View<Msg>, to: &View<Msg>) -> Vec<String> {
        use tern_sdk::Op;
        use tern_sdk::reconcile::Doc;

        let doc = |v: &View<Msg>| Doc::from_view(v.clone()).unwrap();
        let mut changes: Vec<String> = doc(from)
            .ops(&doc(to), "s1")
            .into_iter()
            .map(|op| match op {
                Op::Set { id, props } => {
                    let props: Vec<String> =
                        props.iter().map(|(k, v)| format!("{k}={v}")).collect();
                    format!("set {id} {}", props.join(" "))
                }
                Op::Add { node, .. } => format!("add {}", node.id),
                Op::Del { id } => format!("del {id}"),
                other => format!("{other:?}"),
            })
            .collect();
        changes.sort();
        changes
    }

    fn tern() -> Host {
        Host::of(&Capabilities {
            kinds: vec![kind::SPLIT.into(), kind::BREADCRUMB.into(), kind::EL.into()],
            features: vec![feature::STYLES.into(), feature::BLOBS.into()],
            ..Default::default()
        })
    }

    #[test]
    fn a_files_click_is_one_frame_that_tern_slides() {
        let mut a = with_note(app(200));
        let open = tern().view(&a, false);
        a.update(Msg::ToggleList);
        let closed = tern().view(&a, false);
        assert_eq!(
            changes(&open, &closed),
            [
                "set dock.bar.files on=false",
                "set main.split role=\"rbook.note\"",
            ]
        );
        // A second click mid-slide is again one frame; Tern starts from what it shows.
        a.update(Msg::ToggleList);
        let reopened = tern().view(&a, false);
        assert_eq!(
            changes(&closed, &reopened),
            [
                "set dock.bar.files on=true",
                "set main.split role=\"rbook.files\"",
            ]
        );
        assert_eq!(
            changes(&reopened, &tern().view(&a, true)),
            ["set main.split role=\"rbook.files.still\""]
        );
    }

    #[test]
    fn a_hidden_row_list_keeps_the_note_in_its_sliding_pane() {
        let mut a = with_note(app(200));
        let row = Host::of(&Capabilities::default());
        for hidden in [false, true] {
            let v = row.view(&a, false);
            let main = v.regions()[0].unwrap();
            let panes = find(main, "split").expect("row");
            assert_eq!(panes.props()["transition"], "layout");
            let pane = find(panes, "pane").expect("pane");
            assert_eq!(pane.props()["motionKey"], "note");
            assert!(find(pane, "doc").is_some());
            assert_eq!(find(panes, "side").is_none(), hidden);
            a.update(Msg::ToggleList);
        }
    }

    #[test]
    fn a_split_without_styles_still_removes_the_list_and_handle() {
        let mut a = with_note(app(200));
        a.update(Msg::ToggleList);
        let host = Host::of(&Capabilities {
            kinds: vec![kind::SPLIT.into()],
            ..Default::default()
        });
        let view = host.view(&a, false);
        let split = find(view.regions()[0].unwrap(), "split").unwrap();
        let [pane] = split.child_nodes() else {
            panic!("a single pane has no draggable divider");
        };
        assert_eq!(split.props()["sizes"][0], 1.0);
        assert_eq!(pane.props()["motionKey"], "note");
        assert!(find(pane, "doc").is_some());
    }

    #[test]
    fn a_search_reopens_the_split_and_a_narrow_pane_never_slides() {
        let mut a = with_note(app(200));
        a.update(Msg::ToggleList);
        let hidden = tern().view(&a, false);
        a.find = Find::Text;
        a.query = "note".into();
        let found = changes(&hidden, &tern().view(&a, false));
        assert!(
            found.contains(&"set main.split role=\"rbook.files\" sizes=[0.45,0.55]".to_owned())
        );
        a.cols = 40;
        a.screen = Screen::List;
        let (main, _) = regions(&a);
        assert!(find(&main, "split").is_none());
        let list = find(&main, "list").expect("narrow list");
        assert!(list.props().get("motionKey").is_none());
    }

    #[test]
    fn the_files_toggle_waits_for_a_note() {
        let (_, dock) = regions(&app(200));
        assert!(find(bar(&dock), "files").is_none());
    }

    #[test]
    fn narrow_list_screen_hides_the_open_note() {
        let mut a = with_note(app(40));
        a.screen = Screen::List;
        let (main, _) = regions(&a);
        assert!(find(&main, "list").is_some());
        assert!(find(&main, "doc").is_none() && find(&main, "split").is_none());
    }

    #[test]
    fn a_title_the_text_already_opens_with_is_not_repeated() {
        for cols in [40, 200] {
            let mut a = with_note(app(cols));
            assert!(find(&regions(&a).0, "title").is_some());
            a.note.as_mut().unwrap().source = "# x\n\nwords".into();
            assert!(find(&regions(&a).0, "title").is_none());
        }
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
