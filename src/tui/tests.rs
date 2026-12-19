use std::fs;
use std::path::PathBuf;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;

use super::*;
use crate::search::TextIndex;
use crate::vault::Vault;

const NOTES: [(&str, &str); 5] = [
    (
        "inbox.md",
        "# Inbox\n\nSee [[Plan]] and [[Missing]], or the [site](https://example.com).\n\n\
         - first item\n- second item\n\n```\nlet x = 1;\n```\n",
    ),
    (
        "projects/Plan.md",
        "# The Plan\n\nBack to [the inbox](../inbox.md).\n",
    ),
    ("projects/ideas.md", "# Ideas\n\nNothing yet.\n"),
    ("archive/old/deep.md", "deep\n"),
    ("long.md", ""),
];

struct Fixture(PathBuf);

impl Fixture {
    fn new(name: &str) -> Fixture {
        let root = std::env::temp_dir().join(format!("rbook-tui-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for (path, text) in NOTES {
            let file = root.join(path);
            fs::create_dir_all(file.parent().expect("parent")).expect("folder");
            let text = match path {
                "long.md" => (1..=40).map(|n| format!("line {n}\n\n")).collect(),
                _ => text.to_owned(),
            };
            fs::write(file, text).expect("note");
        }
        Fixture(root)
    }

    fn tui(&self) -> Tui {
        Tui::new(App::new(Vault::open(&self.0).expect("vault")))
    }

    fn indexed(&self) -> Tui {
        let tui = self.tui();
        tui.app.index.set(TextIndex::build(&tui.app.vault));
        tui
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn buffer(tui: &mut Tui, width: u16, height: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
    terminal.draw(|frame| tui.draw(frame)).expect("draw");
    terminal.backend().buffer().clone()
}

fn screen(tui: &mut Tui, width: u16, height: u16) -> Vec<String> {
    let buffer = buffer(tui, width, height);
    (0..height)
        .map(|y| {
            let line: String = (0..width).map(|x| buffer[(x, y)].symbol()).collect();
            line.trim_end().to_owned()
        })
        .collect()
}

fn panes(screen: &[String]) -> (Vec<&str>, Vec<&str>) {
    screen[1..screen.len() - 1]
        .iter()
        .filter_map(|line| line.split_once('│'))
        .map(|(list, note)| (list.trim_end(), note.strip_prefix(' ').unwrap_or(note)))
        .unzip()
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn press(tui: &mut Tui, code: KeyCode) -> ControlFlow<()> {
    tui.handle(Event::Key(key(code)))
}

fn keys(tui: &mut Tui, text: &str) {
    for ch in text.chars() {
        let _ = press(tui, KeyCode::Char(ch));
    }
}

fn mouse(tui: &mut Tui, kind: MouseEventKind, column: u16, row: u16) {
    let _ = tui.handle(Event::Mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    }));
}

fn open_inbox(tui: &mut Tui) {
    keys(tui, "jj");
    let _ = press(tui, KeyCode::Enter);
    assert_eq!(
        tui.app.note.as_ref().map(|note| note.path.as_str()),
        Some("inbox.md")
    );
}

#[test]
fn root_list_shows_folders_then_notes_beside_an_empty_pane() {
    let fixture = Fixture::new("root");
    let mut tui = fixture.tui();
    let screen = screen(&mut tui, 100, 8);
    assert!(screen[0].starts_with("rbook-tui-"), "{screen:?}");
    let (list, note) = panes(&screen);
    assert_eq!(
        list[..5],
        ["archive/", "projects/", "inbox.md", "long.md", ""]
    );
    assert_eq!(note[0], "Pick a note");
    assert_eq!(
        screen[7],
        "j/k move  enter open  v graph  / names  ? text  q quit"
    );
}

#[test]
fn the_list_takes_a_quarter_of_a_wide_terminal_up_to_32_columns() {
    let fixture = Fixture::new("split");
    let mut tui = fixture.tui();
    for (width, divider) in [(80, 20), (100, 25), (200, 32)] {
        let buffer = buffer(&mut tui, width, 6);
        assert_eq!(buffer[(divider, 2)].symbol(), "│", "{width}");
    }
}

#[test]
fn folders_open_and_back_returns_to_the_folder_just_left() {
    let fixture = Fixture::new("folders");
    let mut tui = fixture.tui();
    keys(&mut tui, "j");
    let _ = press(&mut tui, KeyCode::Enter);
    let shown = screen(&mut tui, 100, 8);
    assert!(shown[0].ends_with(" / projects"), "{shown:?}");
    assert_eq!(panes(&shown).0[..3], ["..", "ideas.md", "Plan.md"]);
    assert_eq!(tui.rows[tui.row.at], Row::Note("projects/ideas.md".into()));
    keys(&mut tui, "h");
    assert_eq!(tui.app.dir, "");
    assert_eq!(tui.rows[tui.row.at], Row::Dir("projects".into()));
}

#[test]
fn an_open_note_is_rendered_beside_the_list() {
    let fixture = Fixture::new("note");
    let mut tui = fixture.tui();
    open_inbox(&mut tui);
    let buffer = buffer(&mut tui, 100, 14);
    let shown = screen(&mut tui, 100, 14);
    let (list, note) = panes(&shown);
    assert_eq!(list[..4], ["archive/", "projects/", "inbox.md", "long.md"]);
    assert_eq!(
        note[..9],
        [
            "Inbox  inbox.md",
            "Inbox",
            "",
            "See [[Plan]] and [[Missing]], or the site (https://example.com).",
            "",
            "• first item",
            "• second item",
            "",
            "  let x = 1;",
        ]
    );
    let column = |text: &str| {
        27 + shown[4]
            .split_once(" │ ")
            .expect("pane")
            .1
            .find(text)
            .expect("text") as u16
    };
    let link = buffer[(column("[[Plan]]"), 4)].style();
    assert!(link.add_modifier.contains(Modifier::UNDERLINED));
    assert!(
        !buffer[(column("See"), 4)]
            .style()
            .add_modifier
            .contains(Modifier::UNDERLINED)
    );
    assert!(
        buffer[(27, 2)]
            .style()
            .add_modifier
            .contains(Modifier::BOLD)
    );
    assert_eq!(
        shown[13],
        "j/k scroll  h back  v graph  l links 2  / names  ? text  tab files  b sidebar  q quit"
    );
}

#[test]
fn the_sidebar_key_gives_the_note_the_whole_width_centered() {
    let fixture = Fixture::new("sidebar");
    let mut tui = fixture.tui();
    assert_eq!(tui.command(&key(KeyCode::Char('b'))), Command::Nothing);
    open_inbox(&mut tui);
    assert_eq!(
        tui.command(&key(KeyCode::Char('b'))),
        Command::Send(Msg::ToggleList)
    );
    keys(&mut tui, "b");
    let shown = screen(&mut tui, 140, 14);
    assert!(shown.iter().all(|line| !line.contains('│')), "{shown:?}");
    assert_eq!(shown[1], format!("{:20}Inbox  inbox.md", ""));
    assert_eq!(shown[2], format!("{:20}Inbox", ""));
    assert_eq!(
        shown[13],
        "j/k scroll  h back  v graph  l links 2  / names  ? text  b sidebar  q quit"
    );
    let _ = press(&mut tui, KeyCode::Tab);
    assert_eq!(tui.app.screen, Screen::Note);
    assert_eq!(screen(&mut tui, 90, 14)[1], "Inbox  inbox.md");
    keys(&mut tui, "/");
    let shown = screen(&mut tui, 140, 14);
    assert_eq!(panes(&shown).0[2], "inbox.md");
    let _ = press(&mut tui, KeyCode::Esc);
    assert!(screen(&mut tui, 140, 14)[1].starts_with("    "));
    keys(&mut tui, "b");
    let shown = screen(&mut tui, 140, 14);
    assert_eq!(panes(&shown).0[2], "inbox.md");
    assert_eq!(tui.app.screen, Screen::Note);
    keys(&mut tui, "b");
    screen(&mut tui, 60, 14);
    assert_eq!(tui.command(&key(KeyCode::Char('b'))), Command::Nothing);
    let _ = press(&mut tui, KeyCode::Tab);
    assert_eq!(screen(&mut tui, 60, 14)[1], "archive/");
}

#[test]
fn search_from_a_narrow_note_shows_the_list_and_escape_returns() {
    let fixture = Fixture::new("narrow-search");
    let mut tui = fixture.tui();
    screen(&mut tui, 60, 14);
    open_inbox(&mut tui);
    keys(&mut tui, "/");
    let shown = screen(&mut tui, 60, 14);
    assert!(shown[0].starts_with("rbook-tui-"));
    assert_eq!(shown[1], "archive/");
    let _ = press(&mut tui, KeyCode::Esc);
    assert_eq!(screen(&mut tui, 60, 14)[..2], ["Inbox  inbox.md", "Inbox"]);
}

#[test]
fn links_list_follows_a_link_and_back_returns() {
    let fixture = Fixture::new("links");
    let mut tui = fixture.tui();
    open_inbox(&mut tui);
    keys(&mut tui, "l");
    let shown = screen(&mut tui, 100, 10);
    let (_, note) = panes(&shown);
    assert_eq!(
        note[..4],
        [
            "Inbox  inbox.md",
            "Plan  projects/Plan.md",
            "Missing  missing",
            ""
        ]
    );
    assert_eq!(
        shown[9],
        "j/k move  enter follow  h close  v graph  tab files  b sidebar  q quit"
    );
    keys(&mut tui, "j");
    let _ = press(&mut tui, KeyCode::Enter);
    assert_eq!(
        tui.app.note.as_ref().map(|n| n.path.as_str()),
        Some("inbox.md")
    );
    keys(&mut tui, "k");
    let _ = press(&mut tui, KeyCode::Enter);
    let shown = screen(&mut tui, 100, 10);
    let (list, note) = panes(&shown);
    assert_eq!(list[..3], ["..", "ideas.md", "Plan.md"]);
    assert_eq!(
        note[..4],
        [
            "The Plan  projects/Plan.md",
            "The Plan",
            "",
            "Back to the inbox."
        ]
    );
    keys(&mut tui, "h");
    let shown = screen(&mut tui, 100, 14);
    assert_eq!(panes(&shown).1[0], "Inbox  inbox.md");
    assert!(!tui.app.links_open);
}

#[test]
fn closing_the_links_keeps_the_reading_position() {
    let fixture = Fixture::new("links-scroll");
    let mut tui = fixture.tui();
    keys(&mut tui, "jjj");
    let _ = press(&mut tui, KeyCode::Enter);
    screen(&mut tui, 100, 10);
    keys(&mut tui, "jjjj");
    keys(&mut tui, "l");
    assert_eq!(panes(&screen(&mut tui, 100, 10)).1[1], "No links");
    keys(&mut tui, "h");
    assert_eq!(panes(&screen(&mut tui, 100, 10)).1[1], "line 3");
}

#[test]
fn search_lists_matches_as_you_type_and_enter_opens_the_chosen_one() {
    let fixture = Fixture::new("search");
    let mut tui = fixture.tui();
    keys(&mut tui, "/");
    let shown = screen(&mut tui, 100, 8);
    assert_eq!(shown[6], "/ Search file names");
    assert_eq!(
        shown[7],
        "enter open  ↑/↓ choose  tab search text  esc cancel"
    );
    keys(&mut tui, "idea");
    let shown = screen(&mut tui, 100, 8);
    assert_eq!(panes(&shown).0[..2], ["ideas  projects", ""]);
    assert_eq!(shown[6], "/ idea");
    keys(&mut tui, "qq");
    let shown = screen(&mut tui, 100, 8);
    assert_eq!(panes(&shown).0[0], "No matches");
    let _ = press(&mut tui, KeyCode::Backspace);
    let _ = press(&mut tui, KeyCode::Backspace);
    let _ = press(&mut tui, KeyCode::Enter);
    assert_eq!(
        tui.app.note.as_ref().map(|n| n.path.as_str()),
        Some("projects/ideas.md")
    );
    assert!(!tui.typing);
    assert!(tui.app.query.is_empty());
    let shown = screen(&mut tui, 100, 8);
    assert_eq!(panes(&shown).1[1], "Ideas");
    assert_eq!(shown.len(), 8);
    assert!(!shown[6].starts_with('/'));
}

#[test]
fn text_search_lists_the_path_over_the_matching_line() {
    let fixture = Fixture::new("text");
    let mut tui = fixture.indexed();
    keys(&mut tui, "?");
    let shown = screen(&mut tui, 100, 10);
    assert_eq!(shown[8], "? Search inside notes");
    assert_eq!(
        shown[9],
        "enter open  ↑/↓ choose  tab search names  esc cancel"
    );
    keys(&mut tui, "nothing");
    let shown = screen(&mut tui, 100, 10);
    let (list, _) = panes(&shown);
    assert_eq!(list[..3], ["projects/ideas.md", "  Nothing yet.", ""]);
    assert_eq!(shown[1].find('│'), Some(50));
    assert_eq!(shown[8], "? nothing");
    let _ = press(&mut tui, KeyCode::Tab);
    assert_eq!(tui.app.find, Find::Names);
    assert!(tui.typing);
    assert_eq!(panes(&screen(&mut tui, 100, 10)).0[0], "No matches");
    let _ = press(&mut tui, KeyCode::Tab);
    let _ = press(&mut tui, KeyCode::Enter);
    assert_eq!(
        tui.app.note.as_ref().map(|n| n.path.as_str()),
        Some("projects/ideas.md")
    );
    assert!(!tui.typing && tui.app.query.is_empty());
}

#[test]
fn opening_a_text_hit_scrolls_the_note_to_the_matching_line() {
    let fixture = Fixture::new("reveal");
    let mut tui = fixture.indexed();
    screen(&mut tui, 60, 12);
    keys(&mut tui, "?line 31");
    let Some(Row::Text(hit)) = tui.rows.first().cloned() else {
        panic!("{:?}", tui.rows);
    };
    assert_eq!(
        (hit.path.as_str(), hit.line, hit.snippet.as_str()),
        ("long.md", 61, "line 31")
    );
    let _ = press(&mut tui, KeyCode::Enter);
    let shown = screen(&mut tui, 60, 12);
    assert_eq!(shown[1..4], ["line 30", "", "line 31"]);
    keys(&mut tui, "k");
    assert_eq!(screen(&mut tui, 60, 12)[2], "line 30");
}

#[test]
fn text_hits_are_two_rows_tall_for_the_cursor_and_the_mouse() {
    let fixture = Fixture::new("tall");
    let mut tui = fixture.indexed();
    keys(&mut tui, "?the");
    let shown = screen(&mut tui, 100, 12);
    let hits: Vec<String> = tui
        .rows
        .iter()
        .map(|row| match row {
            Row::Text(hit) => hit.path.clone(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert!(hits.len() >= 2, "{hits:?}");
    let (list, _) = panes(&shown);
    assert_eq!(list[0], hits[0]);
    assert_eq!(list[2], hits[1]);
    let _ = press(&mut tui, KeyCode::Down);
    assert_eq!(tui.row.at, 1);
    let click = MouseEventKind::Down(MouseButton::Left);
    mouse(&mut tui, click, 3, 4);
    assert_eq!(
        tui.app.note.as_ref().map(|n| n.path.clone()),
        Some(hits[1].clone())
    );
}

#[test]
fn text_search_says_it_is_indexing_until_the_index_arrives() {
    let fixture = Fixture::new("indexing");
    let mut tui = fixture.tui();
    keys(&mut tui, "?zzz");
    assert!(tui.indexing());
    assert_eq!(panes(&screen(&mut tui, 100, 8)).0[0], "Indexing notes…");
    assert_eq!(tui.command(&key(KeyCode::Enter)), Command::Nothing);
    tui.app.query = "nothing".into();
    tui.app.index.set(TextIndex::build(&tui.app.vault));
    assert!(!tui.indexing());
    tui.reload();
    assert_eq!(panes(&screen(&mut tui, 100, 8)).0[0], "projects/ideas.md");
}

#[test]
fn arrows_choose_among_the_matches() {
    let fixture = Fixture::new("choose");
    let mut tui = fixture.tui();
    keys(&mut tui, "/e");
    let hits: Vec<Row> = tui.rows.clone();
    assert!(hits.len() > 1, "{hits:?}");
    let _ = press(&mut tui, KeyCode::Down);
    let Row::Hit(second) = hits[1].clone() else {
        panic!("{hits:?}");
    };
    let _ = press(&mut tui, KeyCode::Enter);
    assert_eq!(tui.app.note.as_ref().map(|n| n.path.clone()), Some(second));
}

#[test]
fn escape_leaves_search_and_restores_the_folder() {
    let fixture = Fixture::new("escape");
    let mut tui = fixture.tui();
    keys(&mut tui, "/pla");
    let _ = press(&mut tui, KeyCode::Esc);
    assert!(!tui.typing);
    assert!(tui.app.query.is_empty());
    assert_eq!(tui.rows.len(), 4);
    keys(&mut tui, "/");
    let _ = press(&mut tui, KeyCode::Backspace);
    assert!(!tui.typing);
}

#[test]
fn pasted_text_goes_to_the_search_only_while_typing() {
    let fixture = Fixture::new("paste");
    let mut tui = fixture.tui();
    let _ = tui.handle(Event::Paste("q".into()));
    assert!(tui.app.query.is_empty());
    keys(&mut tui, "/");
    let _ = tui.handle(Event::Paste("the\nplan".into()));
    assert_eq!(tui.app.query, "the plan");
}

#[test]
fn a_narrow_terminal_shows_one_pane_at_a_time() {
    let fixture = Fixture::new("narrow");
    let mut tui = fixture.tui();
    let shown = screen(&mut tui, 60, 14);
    assert_eq!(
        shown[1..6],
        ["archive/", "projects/", "inbox.md", "long.md", ""]
    );
    assert!(shown.iter().all(|line| !line.contains('│')), "{shown:?}");
    open_inbox(&mut tui);
    let shown = screen(&mut tui, 60, 14);
    assert_eq!(shown[..3], ["Inbox  inbox.md", "Inbox", ""]);
    assert!(shown.iter().all(|line| !line.contains("projects/")));
    let _ = press(&mut tui, KeyCode::Tab);
    assert_eq!(screen(&mut tui, 60, 14)[1], "archive/");
    let _ = press(&mut tui, KeyCode::Tab);
    assert_eq!(screen(&mut tui, 60, 14)[1], "Inbox");
    let wide = screen(&mut tui, 75, 14);
    assert_eq!(panes(&wide).0[2], "inbox.md");
    assert_eq!(panes(&wide).1[1], "Inbox");
}

#[test]
fn a_newer_release_is_announced_under_the_head() {
    let fixture = Fixture::new("notice");
    let mut tui = fixture.tui();
    assert!(
        screen(&mut tui, 60, 6)
            .iter()
            .all(|l| !l.contains("available"))
    );
    tui.app.newer = Some("9.9.9".into());
    let shown = screen(&mut tui, 60, 6);
    assert_eq!(shown[1], "rbook 9.9.9 is available: run `rbook update`");
    assert_eq!(shown[2], "archive/");
}

#[test]
fn a_long_note_scrolls_by_line_page_and_to_either_end() {
    let fixture = Fixture::new("scroll");
    let mut tui = fixture.tui();
    keys(&mut tui, "jjj");
    let _ = press(&mut tui, KeyCode::Enter);
    let top = |tui: &mut Tui| screen(tui, 60, 12)[1].clone();
    assert_eq!(top(&mut tui), "line 1");
    assert_eq!(
        screen(&mut tui, 60, 12)[0],
        format!("long  long.md{:>47}", "12%")
    );
    keys(&mut tui, "jj");
    assert_eq!(top(&mut tui), "line 2");
    let _ = press(&mut tui, KeyCode::PageDown);
    assert_eq!(tui.scroll, 11);
    let _ = press(&mut tui, KeyCode::PageUp);
    keys(&mut tui, "G");
    let shown = screen(&mut tui, 60, 12);
    assert_eq!(shown[10], "line 40");
    assert!(shown[0].ends_with(" 100%"));
    screen(&mut tui, 100, 12);
    keys(&mut tui, "G");
    assert_eq!(
        panes(&screen(&mut tui, 100, 12)).1[0],
        format!("long  long.md{:>60}", "100%")
    );
    keys(&mut tui, "gk");
    assert_eq!(top(&mut tui), "line 1");
}

#[test]
fn hints_that_do_not_fit_are_left_out_whole() {
    let fixture = Fixture::new("hints");
    let mut tui = fixture.tui();
    open_inbox(&mut tui);
    assert_eq!(
        screen(&mut tui, 66, 6)[5],
        "j/k scroll  h back  v graph  l links 2  / names  ? text  tab files"
    );
    assert_eq!(
        screen(&mut tui, 60, 6)[5],
        "j/k scroll  h back  v graph  l links 2  / names  ? text"
    );
    assert_eq!(
        screen(&mut tui, 40, 6)[5],
        "j/k scroll  h back  v graph  l links 2"
    );
    assert_eq!(screen(&mut tui, 9, 6)[5], "");
}

#[test]
fn graph_opens_at_the_note_and_handles_mouse_and_keyboard() {
    let fixture = Fixture::new("graph");
    let mut tui = fixture.tui();
    keys(&mut tui, "v");
    assert_eq!(tui.app.screen, Screen::Graph(Scope::All));
    let _ = press(&mut tui, KeyCode::Esc);
    open_inbox(&mut tui);
    keys(&mut tui, "bv");
    let local = screen(&mut tui, 90, 12);
    assert!(local[1].contains("Local   inbox.md"));
    let (x, y) = local
        .iter()
        .enumerate()
        .find_map(|(y, line)| line.chars().position(|ch| ch == '•').map(|x| (x, y)))
        .unwrap();
    mouse(
        &mut tui,
        MouseEventKind::Down(MouseButton::Left),
        x as u16,
        y as u16,
    );
    assert_eq!(tui.app.note.as_ref().unwrap().path, "projects/Plan.md");
    let _ = press(&mut tui, KeyCode::Esc);
    keys(&mut tui, "vj");
    let _ = press(&mut tui, KeyCode::Enter);
    assert_eq!(tui.app.note.as_ref().unwrap().path, "projects/Plan.md");
}

#[test]
fn a_long_list_keeps_the_selection_in_view() {
    let paths: Vec<String> = (10..60).map(|n| format!("n{n}.md")).collect();
    let mut tui = Tui::new(App::new(Vault::from_paths(
        "/nonexistent-rbook-root",
        paths,
    )));
    assert_eq!(
        screen(&mut tui, 40, 6)[1..5],
        ["n10.md", "n11.md", "n12.md", "n13.md"]
    );
    keys(&mut tui, "jjjjj");
    assert_eq!(
        screen(&mut tui, 40, 6)[1..5],
        ["n12.md", "n13.md", "n14.md", "n15.md"]
    );
    keys(&mut tui, "G");
    assert_eq!(screen(&mut tui, 40, 6)[4], "n59.md");
    keys(&mut tui, "g");
    assert_eq!(screen(&mut tui, 40, 6)[1], "n10.md");
}

#[test]
fn a_note_that_cannot_be_read_shows_the_error() {
    let mut tui = Tui::new(App::new(Vault::from_paths(
        "/nonexistent-rbook-root",
        ["gone.md"],
    )));
    let _ = press(&mut tui, KeyCode::Enter);
    let shown = screen(&mut tui, 60, 6);
    assert_eq!(shown[0], "gone.md  gone.md");
    assert!(!shown[1].is_empty());
    assert_eq!(tui.command(&key(KeyCode::Char('l'))), Command::Nothing);
    assert_eq!(
        shown[5],
        "j/k scroll  h back  v graph  / names  ? text  tab files"
    );
}

#[test]
fn an_empty_vault_says_so() {
    let mut tui = Tui::new(App::new(Vault::from_paths(
        "/nonexistent-rbook-root",
        Vec::<String>::new(),
    )));
    assert_eq!(
        screen(&mut tui, 60, 4)[1],
        "No Markdown files in /nonexistent-rbook-root"
    );
    assert_eq!(tui.command(&key(KeyCode::Enter)), Command::Nothing);
}

#[test]
fn tiny_terminals_draw_without_panicking() {
    let fixture = Fixture::new("tiny");
    let mut tui = fixture.tui();
    tui.app.newer = Some("9.9.9".into());
    let sizes = [(1, 1), (2, 2), (5, 3), (80, 1), (80, 2), (1, 30), (76, 4)];
    for step in ["", "jj\n", "l", "/", "x"] {
        for ch in step.chars() {
            let _ = match ch {
                '\n' => press(&mut tui, KeyCode::Enter),
                ch => press(&mut tui, KeyCode::Char(ch)),
            };
        }
        for (width, height) in sizes {
            screen(&mut tui, width, height);
        }
    }
}

#[test]
fn browsing_keys_map_to_app_messages_and_moves() {
    let fixture = Fixture::new("keys");
    let mut tui = fixture.tui();
    screen(&mut tui, 100, 12);
    let command = |tui: &Tui, code| tui.command(&key(code));
    let rows = Target::Rows;
    assert_eq!(command(&tui, KeyCode::Char('q')), Command::Send(Msg::Quit));
    assert_eq!(
        command(&tui, KeyCode::Char('/')),
        Command::Send(Msg::Find(Find::Names))
    );
    assert_eq!(
        command(&tui, KeyCode::Char('?')),
        Command::Send(Msg::Find(Find::Text))
    );
    for (code, by) in [
        (KeyCode::Char('j'), 1),
        (KeyCode::Down, 1),
        (KeyCode::Char('k'), -1),
        (KeyCode::Up, -1),
        (KeyCode::PageDown, 9),
        (KeyCode::Char(' '), 9),
        (KeyCode::PageUp, -9),
        (KeyCode::Char('g'), isize::MIN),
        (KeyCode::Home, isize::MIN),
        (KeyCode::Char('G'), isize::MAX),
        (KeyCode::End, isize::MAX),
    ] {
        assert_eq!(command(&tui, code), Command::Step(rows, by), "{code:?}");
    }
    for code in [KeyCode::Enter, KeyCode::Right] {
        assert_eq!(
            command(&tui, code),
            Command::Send(Msg::OpenDir("archive".into()))
        );
    }
    for code in [
        KeyCode::Backspace,
        KeyCode::Left,
        KeyCode::Esc,
        KeyCode::Char('h'),
    ] {
        assert_eq!(command(&tui, code), Command::Send(Msg::Back), "{code:?}");
    }
    assert_eq!(command(&tui, KeyCode::Tab), Command::Send(Msg::Note));
    assert_eq!(command(&tui, KeyCode::Char('l')), Command::Nothing);
    assert_eq!(command(&tui, KeyCode::Char('x')), Command::Nothing);
    keys(&mut tui, "j");
    let _ = press(&mut tui, KeyCode::Enter);
    assert_eq!(command(&tui, KeyCode::Char('k')), Command::Step(rows, -1));
    keys(&mut tui, "k");
    assert_eq!(command(&tui, KeyCode::Enter), Command::Send(Msg::Up));
}

#[test]
fn control_chords_quit_and_other_modified_keys_do_nothing() {
    let fixture = Fixture::new("chords");
    let mut tui = fixture.tui();
    let chord = |ch, modifiers| KeyEvent::new(KeyCode::Char(ch), modifiers);
    for typing in [false, true] {
        tui.typing = typing;
        for ch in ['c', 'd'] {
            assert_eq!(
                tui.command(&chord(ch, KeyModifiers::CONTROL)),
                Command::Send(Msg::Quit)
            );
        }
        assert_eq!(
            tui.command(&chord('q', KeyModifiers::CONTROL)),
            Command::Nothing
        );
        assert_eq!(
            tui.command(&chord('q', KeyModifiers::ALT)),
            Command::Nothing
        );
    }
    assert!(press(&mut tui, KeyCode::Char('q')).is_continue());
    tui.typing = false;
    assert!(press(&mut tui, KeyCode::Char('q')).is_break());
    let release = KeyEvent::new_with_kind(
        KeyCode::Char('q'),
        KeyModifiers::NONE,
        KeyEventKind::Release,
    );
    assert!(tui.handle(Event::Key(release)).is_continue());
}

#[test]
fn typing_keys_edit_the_query_instead_of_browsing() {
    let fixture = Fixture::new("typing");
    let mut tui = fixture.tui();
    keys(&mut tui, "/");
    assert!(tui.typing);
    let command = |tui: &Tui, code| tui.command(&key(code));
    for ch in ['q', 'j', 'l', '/', ' ', 'G'] {
        let Command::Key(typed) = command(&tui, KeyCode::Char(ch)) else {
            panic!("{ch:?} should be typed");
        };
        assert_eq!(typed.typed(), Some(ch.to_string().as_str()));
    }
    assert_eq!(command(&tui, KeyCode::Esc), Command::Stop);
    assert_eq!(command(&tui, KeyCode::Backspace), Command::Stop);
    assert_eq!(
        command(&tui, KeyCode::Tab),
        Command::Send(Msg::Find(Find::Text))
    );
    assert_eq!(command(&tui, KeyCode::Down), Command::Step(Target::Rows, 1));
    keys(&mut tui, "Plan");
    assert_eq!(tui.app.query, "Plan");
    assert_eq!(
        command(&tui, KeyCode::Backspace),
        Command::Key(Key::named("backspace"))
    );
    assert_eq!(
        command(&tui, KeyCode::Enter),
        Command::Send(Msg::OpenNote("projects/Plan.md".into()))
    );
}

#[test]
fn note_keys_scroll_toggle_links_and_switch_panes() {
    let fixture = Fixture::new("note-keys");
    let mut tui = fixture.tui();
    open_inbox(&mut tui);
    let command = |tui: &Tui, code| tui.command(&key(code));
    let doc = Target::Doc;
    assert_eq!(command(&tui, KeyCode::Char('j')), Command::Step(doc, 1));
    assert_eq!(command(&tui, KeyCode::Enter), Command::Nothing);
    assert_eq!(command(&tui, KeyCode::Char('l')), Command::Links);
    assert_eq!(command(&tui, KeyCode::Tab), Command::Send(Msg::Files));
    assert_eq!(command(&tui, KeyCode::Char('h')), Command::Send(Msg::Back));
    keys(&mut tui, "l");
    let links = Target::Links;
    assert_eq!(command(&tui, KeyCode::Char('j')), Command::Step(links, 1));
    assert_eq!(
        command(&tui, KeyCode::Enter),
        Command::Send(Msg::OpenNote("projects/Plan.md".into()))
    );
    for code in [KeyCode::Esc, KeyCode::Char('h'), KeyCode::Left] {
        assert_eq!(command(&tui, code), Command::Send(Msg::ToggleLinks));
    }
    keys(&mut tui, "j");
    assert_eq!(command(&tui, KeyCode::Enter), Command::Nothing);
    let _ = press(&mut tui, KeyCode::Tab);
    assert_eq!(tui.app.screen, Screen::List);
    keys(&mut tui, "l");
    assert_eq!(tui.app.screen, Screen::Note);
    assert!(tui.app.links_open);
}

#[test]
fn a_click_on_a_folder_of_the_trail_opens_it() {
    let fixture = Fixture::new("trail");
    let mut tui = fixture.tui();
    let _ = tui.apply(Command::Send(Msg::OpenDir("archive/old".into())));
    let root = fixture.0.file_name().expect("name").to_string_lossy();
    let head = format!("{root} / archive / old");
    assert_eq!(screen(&mut tui, 100, 12)[0], head);
    let column = |text: &str| u16::try_from(head.find(text).expect("crumb")).expect("column");
    let click = MouseEventKind::Down(MouseButton::Left);
    mouse(&mut tui, click, column("old"), 0);
    mouse(&mut tui, click, column("/ archive"), 0);
    assert_eq!(tui.app.dir, "archive/old");
    mouse(&mut tui, click, column("archive") + 6, 0);
    assert_eq!(tui.app.dir, "archive");
    screen(&mut tui, 100, 12);
    mouse(&mut tui, click, 0, 0);
    assert_eq!(tui.app.dir, "");
}

#[test]
fn clicks_open_rows_and_links_and_the_wheel_scrolls_the_pane_under_it() {
    let fixture = Fixture::new("mouse");
    let mut tui = fixture.tui();
    screen(&mut tui, 100, 12);
    let click = MouseEventKind::Down(MouseButton::Left);
    mouse(&mut tui, click, 3, 9);
    mouse(&mut tui, click, 3, 11);
    assert!(tui.app.note.is_none());
    mouse(&mut tui, click, 3, 4);
    assert_eq!(
        tui.app.note.as_ref().map(|n| n.path.as_str()),
        Some("long.md")
    );
    assert_eq!(tui.row.at, 3);
    screen(&mut tui, 100, 12);
    mouse(&mut tui, MouseEventKind::ScrollDown, 50, 5);
    assert_eq!(tui.scroll, 3);
    mouse(&mut tui, MouseEventKind::ScrollUp, 3, 5);
    assert_eq!((tui.scroll, tui.row.at), (3, 0));
    mouse(&mut tui, click, 3, 3);
    keys(&mut tui, "l");
    screen(&mut tui, 100, 12);
    mouse(&mut tui, click, 40, 3);
    assert_eq!(
        tui.app.note.as_ref().map(|n| n.path.as_str()),
        Some("inbox.md")
    );
    mouse(&mut tui, click, 40, 2);
    assert_eq!(
        tui.app.note.as_ref().map(|n| n.path.as_str()),
        Some("projects/Plan.md")
    );
    mouse(&mut tui, click, 3, 1);
    assert_eq!(tui.app.dir, "");
    assert_eq!(tui.app.screen, Screen::List);
    screen(&mut tui, 100, 12);
    mouse(&mut tui, click, 50, 6);
    assert_eq!(tui.app.screen, Screen::Note);
}

#[test]
fn a_note_given_on_the_command_line_starts_open_with_its_folder_listed() {
    let fixture = Fixture::new("start");
    let mut app = App::new(Vault::open(&fixture.0).expect("vault"));
    app.update(Msg::OpenNote("projects/ideas.md".into()));
    let mut tui = Tui::new(app);
    assert_eq!(tui.rows[tui.row.at], Row::Note("projects/ideas.md".into()));
    assert_eq!(
        screen(&mut tui, 60, 6)[..2],
        ["Ideas  projects/ideas.md", "Ideas"]
    );
}
