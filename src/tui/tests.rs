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
        .map(|(list, note)| (row(list), note.trim_start_matches("  ")))
        .unzip()
}

// A line of the list without the two columns its marker stands in.
fn row(line: &str) -> &str {
    let mut chars = line.chars();
    chars.by_ref().take(2).for_each(drop);
    chars.as_str().trim_end()
}

fn spot(screen: &[String], text: &str) -> (u16, u16) {
    screen
        .iter()
        .enumerate()
        .find_map(|(y, line)| {
            let x = line[..line.find(text)?].chars().count();
            Some((x as u16, y as u16))
        })
        .unwrap_or_else(|| panic!("no {text:?} in {screen:#?}"))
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
    assert!(screen[0].starts_with(" rbook-tui-"), "{screen:?}");
    let (list, note) = panes(&screen);
    assert_eq!(list[..5], ["▸ archive", "▸ projects", "inbox", "long", ""]);
    assert_eq!(note[0], "Pick a note");
    assert_eq!(
        screen[7],
        " j/k move   enter open   v graph   / names   ? text   q quit"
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
    assert!(shown[0].ends_with(" › projects"), "{shown:?}");
    assert_eq!(panes(&shown).0[..3], ["..", "ideas", "Plan"]);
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
    let buffer = buffer(&mut tui, 110, 15);
    let shown = screen(&mut tui, 110, 15);
    assert!(shown[0].ends_with(" › inbox"), "{shown:?}");
    let (list, note) = panes(&shown);
    assert_eq!(list[..4], ["▸ archive", "▸ projects", "inbox", "long"]);
    let line = "─".repeat(78);
    assert_eq!(
        note[..8],
        [
            "Inbox",
            &line,
            "",
            "See Plan and Missing, or the site (https://example.com).",
            "",
            "• first item",
            "• second item",
            "",
        ]
    );
    assert_eq!(note[9], format!("│ let x = 1;{}│", " ".repeat(65)));
    let link = |text| {
        let style = buffer[spot(&shown, text)].style();
        style.add_modifier.contains(Modifier::UNDERLINED)
    };
    assert!(link("Plan and"));
    assert!(!link("Missing") && !link("See"));
    assert!(
        buffer[spot(&shown, "Inbox")]
            .style()
            .add_modifier
            .contains(Modifier::BOLD)
    );
    assert_eq!(
        shown[14],
        " j/k scroll   l next link   h back   v graph   / names   ? text   tab files   b sidebar   q quit"
    );
}

#[test]
fn a_note_without_a_heading_shows_its_title_over_the_text() {
    let fixture = Fixture::new("untitled");
    let mut tui = fixture.tui();
    keys(&mut tui, "jjj");
    let _ = press(&mut tui, KeyCode::Enter);
    assert_eq!(
        panes(&screen(&mut tui, 100, 9)).1[..3],
        ["long", "", "line 1"]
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
    assert_eq!(shown[2], format!("{:24}Inbox", ""));
    assert_eq!(shown[3], format!("{:24}{}", "", "─".repeat(92)));
    assert_eq!(
        shown[13],
        " j/k scroll   l next link   h back   v graph   / names   ? text   b sidebar   q quit"
    );
    let _ = press(&mut tui, KeyCode::Tab);
    assert_eq!(tui.app.screen, Screen::Note);
    assert_eq!(screen(&mut tui, 90, 14)[2], " Inbox");
    keys(&mut tui, "/");
    let shown = screen(&mut tui, 140, 14);
    assert_eq!(panes(&shown).0[2], "inbox");
    let _ = press(&mut tui, KeyCode::Esc);
    assert!(screen(&mut tui, 140, 14)[2].starts_with("    "));
    keys(&mut tui, "b");
    let shown = screen(&mut tui, 140, 14);
    assert_eq!(panes(&shown).0[2], "inbox");
    assert_eq!(tui.app.screen, Screen::Note);
    keys(&mut tui, "b");
    screen(&mut tui, 60, 14);
    assert_eq!(tui.command(&key(KeyCode::Char('b'))), Command::Nothing);
    let _ = press(&mut tui, KeyCode::Tab);
    assert_eq!(screen(&mut tui, 60, 14)[2], "  ▸ archive");
}

#[test]
fn search_from_a_narrow_note_shows_the_list_and_escape_returns() {
    let fixture = Fixture::new("narrow-search");
    let mut tui = fixture.tui();
    screen(&mut tui, 60, 14);
    open_inbox(&mut tui);
    keys(&mut tui, "/");
    let shown = screen(&mut tui, 60, 14);
    assert!(shown[0].starts_with(" rbook-tui-"));
    assert_eq!(shown[2], "  ▸ archive");
    let _ = press(&mut tui, KeyCode::Esc);
    let shown = screen(&mut tui, 60, 14);
    assert!(shown[0].ends_with(" › inbox"));
    assert_eq!(shown[2], " Inbox");
}

#[test]
fn a_click_on_a_link_in_the_text_opens_the_note_and_back_returns() {
    let fixture = Fixture::new("links");
    let mut tui = fixture.tui();
    let click = MouseEventKind::Down(MouseButton::Left);
    for size in [(100, 14), (60, 14), (40, 9)] {
        tui.app.update(Msg::OpenNote("inbox.md".into()));
        let shown = screen(&mut tui, size.0, size.1);
        for text in ["See", "Missing", "site"] {
            let (x, y) = spot(&shown, text);
            mouse(&mut tui, click, x, y);
            assert_eq!(tui.app.note.as_ref().unwrap().path, "inbox.md");
        }
        let (x, y) = spot(&shown, "Plan and");
        mouse(&mut tui, click, x + 4, y);
        assert_eq!(tui.app.note.as_ref().unwrap().path, "inbox.md");
        mouse(&mut tui, click, x + 3, y);
        assert_eq!(tui.app.note.as_ref().unwrap().path, "projects/Plan.md");
        screen(&mut tui, size.0, size.1);
        keys(&mut tui, "h");
        assert_eq!(tui.app.note.as_ref().unwrap().path, "inbox.md");
    }
}

#[test]
fn keys_step_through_the_links_of_a_scrolled_note_and_follow_one() {
    let root = std::env::temp_dir().join(format!("rbook-steps-{}", std::process::id()));
    fs::create_dir_all(&root).expect("folder");
    let gap = "filler\n\n".repeat(20);
    let text = format!("# Home\n\n[[a]] [[gone]] [[b]]\n\n{gap}[[a|again]]\n");
    for (name, text) in [("a.md", ""), ("b.md", ""), ("home.md", &text)] {
        fs::write(root.join(name), text).expect("note");
    }
    let mut app = App::new(Vault::open(&root).expect("vault"));
    app.update(Msg::OpenNote("home.md".into()));
    let mut tui = Tui::new(app);
    let picked = |tui: &mut Tui| {
        let buffer = buffer(tui, 60, 12);
        let lit = |x: &u16, y: u16| {
            let style = buffer[(*x, y)].style();
            style.add_modifier.contains(Modifier::REVERSED)
        };
        (0..12)
            .flat_map(|y| (0..60).filter(move |x| lit(x, y)).map(move |x| (x, y)))
            .map(|at| buffer[at].symbol())
            .collect::<String>()
    };
    assert_eq!(picked(&mut tui), "");
    for (step, expected) in [("l", "a"), ("l", "b"), ("l", "again"), ("l", "again")] {
        keys(&mut tui, step);
        assert_eq!(picked(&mut tui), expected);
    }
    assert!(tui.scroll > 20);
    keys(&mut tui, "L");
    assert_eq!(picked(&mut tui), "b");
    let hint = screen(&mut tui, 60, 12)[11].clone();
    assert!(hint.starts_with(" enter follow "), "{hint}");
    let _ = press(&mut tui, KeyCode::Enter);
    fs::remove_dir_all(root).expect("cleanup");
    assert_eq!(tui.app.note.as_ref().unwrap().path, "b.md");
    assert_eq!(picked(&mut tui), "");
}

#[test]
fn search_lists_matches_as_you_type_and_enter_opens_the_chosen_one() {
    let fixture = Fixture::new("search");
    let mut tui = fixture.tui();
    keys(&mut tui, "/");
    let shown = screen(&mut tui, 100, 8);
    assert_eq!(shown[6], " / Search file names");
    assert_eq!(
        shown[7],
        " enter open   ↑/↓ choose   tab search text   esc cancel"
    );
    keys(&mut tui, "idea");
    let shown = screen(&mut tui, 100, 8);
    assert_eq!(panes(&shown).0[..2], ["ideas  projects", ""]);
    assert_eq!(shown[6], " / idea");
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
    assert_eq!(panes(&shown).1[0], "Ideas");
    assert!(!shown[6].starts_with(" /"));
}

#[test]
fn text_search_lists_the_path_over_the_matching_line() {
    let fixture = Fixture::new("text");
    let mut tui = fixture.indexed();
    keys(&mut tui, "?");
    let shown = screen(&mut tui, 100, 10);
    assert_eq!(shown[8], " ? Search inside notes");
    assert_eq!(
        shown[9],
        " enter open   ↑/↓ choose   tab search names   esc cancel"
    );
    keys(&mut tui, "nothing");
    let shown = screen(&mut tui, 100, 10);
    let (list, _) = panes(&shown);
    assert_eq!(list[..3], ["projects/ideas.md", "Nothing yet.", ""]);
    assert_eq!(spot(&shown, "│").0, 50);
    assert_eq!(shown[8], " ? nothing");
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
    assert_eq!(shown[4..7], [" line 30", "", " line 31"]);
    keys(&mut tui, "k");
    assert_eq!(screen(&mut tui, 60, 12)[5], " line 30");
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
    mouse(&mut tui, click, 3, 5);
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
        shown[2..7],
        ["▌ ▸ archive", "  ▸ projects", "  inbox", "  long", ""]
    );
    assert!(shown.iter().all(|line| !line.contains('│')), "{shown:?}");
    open_inbox(&mut tui);
    let shown = screen(&mut tui, 60, 14);
    assert_eq!(shown[2], " Inbox");
    assert!(shown.iter().all(|line| !line.contains("projects")));
    let _ = press(&mut tui, KeyCode::Tab);
    assert_eq!(screen(&mut tui, 60, 14)[2], "  ▸ archive");
    let _ = press(&mut tui, KeyCode::Tab);
    assert_eq!(screen(&mut tui, 60, 14)[2], " Inbox");
    let wide = screen(&mut tui, 75, 14);
    assert_eq!(panes(&wide).0[2], "inbox");
    assert_eq!(panes(&wide).1[0], "Inbox");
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
    assert_eq!(shown[1], " rbook 9.9.9 is available: run `rbook update`");
    assert_eq!(shown[2], "▌ ▸ archive");
}

#[test]
fn a_long_note_scrolls_by_line_page_and_to_either_end() {
    let fixture = Fixture::new("scroll");
    let mut tui = fixture.tui();
    keys(&mut tui, "jjj");
    let _ = press(&mut tui, KeyCode::Enter);
    let top = |tui: &mut Tui| screen(tui, 60, 13)[4].clone();
    assert_eq!(top(&mut tui), " line 1");
    let head = screen(&mut tui, 60, 13)[0].clone();
    assert!(head.ends_with(" 10%"), "{head}");
    keys(&mut tui, "jj");
    assert_eq!(top(&mut tui), " line 2");
    let _ = press(&mut tui, KeyCode::PageDown);
    assert_eq!(tui.scroll, 9);
    let _ = press(&mut tui, KeyCode::PageUp);
    keys(&mut tui, "G");
    let shown = screen(&mut tui, 60, 13);
    assert_eq!(shown[11], " line 40");
    assert!(shown[0].ends_with(" 100%"));
    let shown = screen(&mut tui, 100, 13);
    assert!(shown[0].ends_with(" 100%"));
    keys(&mut tui, "gk");
    assert_eq!(top(&mut tui), " line 1");
}

#[test]
fn hints_that_do_not_fit_are_left_out_whole() {
    let fixture = Fixture::new("hints");
    let mut tui = fixture.tui();
    open_inbox(&mut tui);
    let full = screen(&mut tui, 200, 6)[5].clone();
    for width in 1..120 {
        let hints = screen(&mut tui, width, 6)[5].clone();
        assert!(hints.chars().count() <= usize::from(width));
        let rest = full.strip_prefix(&hints).expect("a prefix of the hints");
        assert!(hints.is_empty() || rest.is_empty() || rest.starts_with("   "));
    }
    assert_eq!(
        screen(&mut tui, 40, 6)[5],
        " j/k scroll   l next link   h back"
    );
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
    let local = screen(&mut tui, 90, 16);
    assert!(local[0].ends_with(" › inbox"), "{local:#?}");
    assert!(local[2].starts_with(" This note · All notes   2 notes, 1 links"));
    let at = local[3..]
        .iter()
        .enumerate()
        .find_map(|(y, line)| {
            let x = line.chars().position(|ch| ch == '•')?;
            let named = line.contains("Plan") || !line.contains("inbox");
            named.then_some((x as u16, y as u16 + 3))
        })
        .expect("the other note");
    click(&mut tui, at.0, at.1);
    let opened = tui.app.note.as_ref().unwrap().path.clone();
    keys(&mut tui, "v");
    screen(&mut tui, 90, 16);
    for arrow in [KeyCode::Left, KeyCode::Right, KeyCode::Up, KeyCode::Down] {
        let _ = press(&mut tui, arrow);
    }
    let picked = tui.app.map(Scope::Local).nodes[tui.node].id;
    assert_ne!(tui.app.vault.notes()[picked], opened);
    let _ = press(&mut tui, KeyCode::Enter);
    assert_ne!(tui.app.note.as_ref().unwrap().path, opened);
}

fn click(tui: &mut Tui, column: u16, row: u16) {
    mouse(tui, MouseEventKind::Down(MouseButton::Left), column, row);
    mouse(tui, MouseEventKind::Up(MouseButton::Left), column, row);
}

fn is_dot(symbol: &str) -> bool {
    matches!(symbol, "·" | "•" | "●")
}

// Hubs in a ring, each with notes of its own, all with short names.
fn web(name: &str) -> Tui {
    let root = std::env::temp_dir().join(format!("rbook-web-{}-{name}", std::process::id()));
    fs::create_dir_all(&root).expect("folder");
    for hub in 0..10 {
        let links: String = (0..9).map(|n| format!("[[n{hub}{n}]] ")).collect();
        let text = format!("{links}[[h{}]]", (hub + 1) % 10);
        fs::write(root.join(format!("h{hub}.md")), text).expect("note");
        for n in 0..9 {
            fs::write(root.join(format!("n{hub}{n}.md")), "").expect("note");
        }
    }
    let mut tui = Tui::new(App::new(Vault::open(&root).expect("vault")));
    keys(&mut tui, "v");
    screen(&mut tui, 100, 30);
    fs::remove_dir_all(&root).ok();
    tui
}

// Where a note is drawn, found by what a click there opens.
fn drawn(tui: &mut Tui, node: usize) -> Option<Position> {
    let buffer = buffer(tui, 100, 30);
    let area = tui.panes.note;
    let id = tui.app.map(Scope::All).nodes[node].id;
    area.positions().find(|&at| {
        is_dot(buffer[at].symbol())
            && tui.node_at(Scope::All, at) == Command::Send(Msg::OpenNode(id))
    })
}

#[test]
fn the_wheel_zooms_with_the_note_under_the_pointer_staying_there() {
    let mut tui = web("wheel");
    for node in 0..100 {
        tui.app.camera = Camera::HOME;
        let Some(at) = drawn(&mut tui, node) else {
            continue;
        };
        for kind in [MouseEventKind::ScrollUp; 14]
            .into_iter()
            .chain([MouseEventKind::ScrollDown; 5])
        {
            mouse(&mut tui, kind, at.x, at.y);
            let now = drawn(&mut tui, node).expect("still in view");
            let off = (now.x.abs_diff(at.x), now.y.abs_diff(at.y));
            assert!(off.0 <= 1 && off.1 <= 1, "{node} at {at:?} went to {now:?}");
        }
        assert!(tui.app.camera.zoom > 2.);
    }
}

#[test]
fn dragging_moves_the_map_with_the_pointer_and_opens_nothing() {
    let mut tui = web("drag");
    keys(&mut tui, "++");
    let node = tui.node;
    let at = drawn(&mut tui, node).expect("the picked note");
    mouse(
        &mut tui,
        MouseEventKind::Down(MouseButton::Left),
        at.x,
        at.y,
    );
    for step in 1..=4 {
        let drag = MouseEventKind::Drag(MouseButton::Left);
        mouse(&mut tui, drag, at.x + 2 * step, at.y + step);
        let now = drawn(&mut tui, node).expect("still in view");
        assert!(now.x.abs_diff(at.x + 2 * step) <= 1, "{at:?} {now:?}");
        assert!(now.y.abs_diff(at.y + step) <= 1, "{at:?} {now:?}");
    }
    let drag = MouseEventKind::Drag(MouseButton::Left);
    mouse(&mut tui, drag, at.x, at.y);
    assert_eq!(drawn(&mut tui, node), Some(at));
    mouse(&mut tui, MouseEventKind::Up(MouseButton::Left), at.x, at.y);
    assert_eq!(tui.app.screen, Screen::Graph(Scope::All));
}

#[test]
fn the_graph_alone_takes_raw_reports_and_ends_when_a_note_opens() {
    let mut app = web("alone").app;
    app.update(Msg::Graph(Scope::All));
    let mut graph = Graph::new(app);
    let report = |act, at: Position| Report {
        act,
        x: u32::from(at.x) + 1,
        y: u32::from(at.y) + 1,
    };
    let at = drawn(&mut graph.0, 0).expect("in view");
    for _ in 0..8 {
        let _ = graph.pointer(report(Act::WheelUp, at));
    }
    assert!(graph.app().camera.zoom > 1.5);
    let from = drawn(&mut graph.0, 0).expect("in view");
    let to = Position::new(from.x + 6, from.y + 2);
    let _ = graph.pointer(report(Act::Press, from));
    let _ = graph.pointer(report(Act::Move { held: true }, to));
    let _ = graph.pointer(report(Act::Release, to));
    let now = drawn(&mut graph.0, 0).expect("in view");
    assert!(now.x.abs_diff(to.x) <= 1 && now.y.abs_diff(to.y) <= 1);
    assert_eq!(graph.app().screen, Screen::Graph(Scope::All));

    let typed = |text: &str| Key {
        text: Some(text.into()),
        ..Key::named(text)
    };
    let _ = graph.key(&typed("0"));
    assert_eq!(graph.app().camera, Camera::HOME);
    let at = drawn(&mut graph.0, 0).expect("in view");
    let _ = graph.pointer(report(Act::Press, at));
    let _ = graph.pointer(report(Act::Release, at));
    assert_eq!(graph.app().screen, Screen::Note);
    graph.app().update(Msg::Graph(Scope::All));
    assert!(graph.key(&typed("q")).is_break());
    let interrupt = Key {
        ctrl: true,
        ..Key::named("c")
    };
    assert!(graph.key(&interrupt).is_break());
    let _ = graph.key(&Key::named("escape"));
    assert_eq!(graph.app().screen, Screen::Note);
}

#[test]
fn a_far_drag_never_leaves_the_map() {
    let mut tui = web("far");
    for (to, sign) in [((0, 0), "up and left"), ((99, 29), "down and right")] {
        keys(&mut tui, "0+++++");
        for _ in 0..12 {
            screen(&mut tui, 100, 30);
            let press = MouseEventKind::Down(MouseButton::Left);
            mouse(&mut tui, press, 50, 15);
            for step in 1..=10u16 {
                let part = |from: u16, to: u16| (from * (10 - step) + to * step) / 10;
                let drag = MouseEventKind::Drag(MouseButton::Left);
                mouse(&mut tui, drag, part(50, to.0), part(15, to.1));
            }
            mouse(&mut tui, MouseEventKind::Up(MouseButton::Left), to.0, to.1);
            let left = (0..tui.app.map(Scope::All).nodes.len())
                .any(|node| drawn(&mut tui, node).is_some());
            assert!(left, "{sign}");
        }
    }
}

#[test]
fn a_click_opens_the_zoomed_note_drawn_there_once_released() {
    let mut tui = web("click");
    for _ in 0..14 {
        mouse(&mut tui, MouseEventKind::ScrollUp, 40, 12);
    }
    let shown = buffer(&mut tui, 100, 30);
    let area = tui.panes.note;
    let empty = |at: &Position| {
        (-1..=1).all(|dx| {
            let x = at.x.saturating_add_signed(dx);
            !area.contains((x, at.y).into()) || shown[(x, at.y)].symbol() == " "
        })
    };
    let at = area.positions().find(empty).expect("an empty cell");
    click(&mut tui, at.x, at.y);
    assert_eq!(tui.app.screen, Screen::Graph(Scope::All));
    // A name right of its dot, with nothing else on the row beside it.
    let (at, name) = area
        .positions()
        .filter(|at| at.x > 0 && at.x + 5 < area.right() && is_dot(shown[*at].symbol()))
        .find_map(|at| {
            let text: String = (at.x + 1..at.x + 6)
                .map(|x| shown[(x, at.y)].symbol())
                .collect();
            let name = text.strip_prefix(' ')?.split(' ').next()?.to_owned();
            let real = name.len() > 1 && tui.app.vault.notes().contains(&format!("{name}.md"));
            (real && !is_dot(shown[(at.x - 1, at.y)].symbol())).then_some((at, name))
        })
        .expect("a named note");
    mouse(
        &mut tui,
        MouseEventKind::Down(MouseButton::Left),
        at.x,
        at.y,
    );
    assert_eq!(tui.app.screen, Screen::Graph(Scope::All));
    mouse(&mut tui, MouseEventKind::Up(MouseButton::Left), at.x, at.y);
    assert_eq!(tui.app.screen, Screen::Note);
    assert_eq!(tui.app.note.as_ref().unwrap().path, format!("{name}.md"));
    keys(&mut tui, "v");
    let _ = press(&mut tui, KeyCode::Tab);
    let shown = screen(&mut tui, 100, 30);
    let (x, y) = spot(&shown[3..], "h4");
    click(&mut tui, x + 1, y + 3);
    assert_eq!(tui.app.note.as_ref().unwrap().path, "h4.md");
}

#[test]
fn keys_zoom_at_the_picked_note_and_fit_the_graph_again() {
    let mut tui = web("zoom-keys");
    let node = tui.node;
    let at = drawn(&mut tui, node).expect("the picked note");
    let fitted = screen(&mut tui, 100, 30);
    keys(&mut tui, "+=");
    assert!(screen(&mut tui, 100, 30)[2].ends_with(" 2.2x"));
    let now = drawn(&mut tui, node).expect("still in view");
    assert!(now.x.abs_diff(at.x) <= 1 && now.y.abs_diff(at.y) <= 1);
    keys(&mut tui, "-");
    assert!(screen(&mut tui, 100, 30)[2].ends_with(" 1.5x"));
    keys(&mut tui, "-");
    assert_eq!(screen(&mut tui, 100, 30), fitted);
    keys(&mut tui, "+++0");
    assert_eq!(screen(&mut tui, 100, 30), fitted);
    keys(&mut tui, "++");
    let _ = press(&mut tui, KeyCode::Esc);
    keys(&mut tui, "v");
    assert_eq!(screen(&mut tui, 100, 30), fitted);
}

#[test]
fn arrows_keep_the_picked_note_in_a_zoomed_view() {
    let mut tui = web("follow");
    keys(&mut tui, "++++");
    let start = tui.app.camera;
    let mut picks = 0;
    for arrow in "llllllllkkkkkkkkhhhhhhhhhhhhhhhhjjjjjjjjjjjjjjjj".chars() {
        let before = tui.node;
        keys(&mut tui, &arrow.to_string());
        picks += usize::from(tui.node != before);
        let shown = buffer(&mut tui, 100, 30);
        let marked = tui.panes.note.positions().any(|at| {
            is_dot(shown[at].symbol()) && shown[at].modifier.contains(Modifier::REVERSED)
        });
        assert!(marked, "{arrow} lost note {}", tui.node);
    }
    assert!(picks > 8);
    assert_ne!(tui.app.camera, start);
    mouse(&mut tui, MouseEventKind::Down(MouseButton::Left), 50, 15);
    mouse(&mut tui, MouseEventKind::Drag(MouseButton::Left), 500, 0);
    let picked = tui.node;
    if drawn(&mut tui, picked).is_none() {
        let view = tui.app.camera;
        keys(&mut tui, "l");
        let node = tui.node;
        assert!(drawn(&mut tui, node).is_some());
        assert_eq!(tui.app.camera.zoom, view.zoom);
    }
}

#[test]
fn a_zoomed_graph_of_any_size_draws_without_panicking() {
    let mut tui = web("tiny");
    for (width, height) in [(1, 1), (2, 2), (5, 3), (80, 1), (1, 30), (3, 40), (300, 90)] {
        for zoom in ["", "+", "++++++++", "0"] {
            keys(&mut tui, zoom);
            screen(&mut tui, width, height);
            for step in ["h", "j", "k", "l", "-", "+"] {
                keys(&mut tui, step);
                screen(&mut tui, width, height);
            }
            let (x, y) = (width / 2, height / 2);
            mouse(&mut tui, MouseEventKind::ScrollUp, x, y);
            mouse(&mut tui, MouseEventKind::Down(MouseButton::Left), x, y);
            for to in [(0, 0), (u16::MAX, u16::MAX)] {
                mouse(
                    &mut tui,
                    MouseEventKind::Drag(MouseButton::Left),
                    to.0,
                    to.1,
                );
                screen(&mut tui, width, height);
            }
            mouse(&mut tui, MouseEventKind::Up(MouseButton::Left), x, y);
        }
    }
}

#[test]
fn arrows_reach_every_linked_note_of_a_graph() {
    let root = std::env::temp_dir().join(format!("rbook-arrows-{}", std::process::id()));
    fs::create_dir_all(&root).expect("folder");
    fs::write(
        root.join("hub.md"),
        (0..9).map(|n| format!("[[n{n}]] ")).collect::<String>(),
    )
    .expect("note");
    for n in 0..9 {
        fs::write(root.join(format!("n{n}.md")), "").expect("note");
    }
    let mut tui = Tui::new(App::new(Vault::open(&root).expect("vault")));
    fs::remove_dir_all(&root).ok();
    keys(&mut tui, "v");
    screen(&mut tui, 100, 30);
    let mut seen = vec![tui.node];
    let mut next = 0;
    while let Some(&from) = seen.get(next) {
        next += 1;
        for arrow in ['h', 'j', 'k', 'l'] {
            tui.node = from;
            keys(&mut tui, &arrow.to_string());
            if !seen.contains(&tui.node) {
                seen.push(tui.node);
            }
        }
    }
    assert_eq!(seen.len(), tui.app.map(Scope::All).nodes.len());
}

#[test]
fn a_long_list_keeps_the_selection_in_view() {
    let paths: Vec<String> = (10..60).map(|n| format!("n{n}.md")).collect();
    let mut tui = Tui::new(App::new(Vault::from_paths(
        "/nonexistent-rbook-root",
        paths,
    )));
    let shown = |tui: &mut Tui| -> Vec<String> {
        screen(tui, 40, 6)[1..5]
            .iter()
            .map(|line| row(line).to_owned())
            .collect()
    };
    assert_eq!(shown(&mut tui), ["n10", "n11", "n12", "n13"]);
    keys(&mut tui, "jjjjj");
    assert_eq!(shown(&mut tui), ["n12", "n13", "n14", "n15"]);
    keys(&mut tui, "G");
    assert_eq!(shown(&mut tui)[3], "n59");
    keys(&mut tui, "g");
    assert_eq!(shown(&mut tui)[0], "n10");
}

#[test]
fn a_note_that_cannot_be_read_shows_the_error() {
    let mut tui = Tui::new(App::new(Vault::from_paths(
        "/nonexistent-rbook-root",
        ["gone.md"],
    )));
    let _ = press(&mut tui, KeyCode::Enter);
    let shown = screen(&mut tui, 60, 6);
    assert!(shown[0].ends_with(" › gone"));
    assert!(!shown[1].is_empty());
    keys(&mut tui, "l");
    assert_eq!(tui.link, None);
    assert_eq!(
        shown[5],
        " j/k scroll   h back   v graph   / names   ? text"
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
        "  No Markdown files in /nonexistent-rbook-root"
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
        (KeyCode::PageDown, 8),
        (KeyCode::Char(' '), 8),
        (KeyCode::PageUp, -8),
        (KeyCode::Char('g'), isize::MIN),
        (KeyCode::Home, isize::MIN),
        (KeyCode::Char('G'), isize::MAX),
        (KeyCode::End, isize::MAX),
    ] {
        assert_eq!(command(&tui, code), Command::Step(rows, by), "{code:?}");
    }
    for code in [KeyCode::Enter, KeyCode::Right, KeyCode::Char('l')] {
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
fn note_keys_scroll_pick_links_and_switch_panes() {
    let fixture = Fixture::new("note-keys");
    let mut tui = fixture.tui();
    open_inbox(&mut tui);
    let command = |tui: &Tui, code| tui.command(&key(code));
    let doc = Target::Doc;
    assert_eq!(command(&tui, KeyCode::Char('j')), Command::Step(doc, 1));
    assert_eq!(command(&tui, KeyCode::Enter), Command::Nothing);
    assert_eq!(command(&tui, KeyCode::Char('l')), Command::Link(1));
    assert_eq!(command(&tui, KeyCode::Right), Command::Link(1));
    assert_eq!(command(&tui, KeyCode::Char('L')), Command::Link(-1));
    assert_eq!(command(&tui, KeyCode::Tab), Command::Send(Msg::Files));
    for code in [KeyCode::Esc, KeyCode::Char('h'), KeyCode::Left] {
        assert_eq!(command(&tui, code), Command::Send(Msg::Back));
    }
}

#[test]
fn a_click_on_a_folder_of_the_trail_opens_it() {
    let fixture = Fixture::new("trail");
    let mut tui = fixture.tui();
    let _ = tui.apply(Command::Send(Msg::OpenDir("archive/old".into())));
    let root = fixture.0.file_name().expect("name").to_string_lossy();
    let head = format!(" {root} › archive › old");
    let shown = screen(&mut tui, 100, 12);
    assert_eq!(shown[0], head);
    let column = |text: &str| spot(&shown, text).0;
    let click = MouseEventKind::Down(MouseButton::Left);
    mouse(&mut tui, click, column("old"), 0);
    mouse(&mut tui, click, column("› archive"), 0);
    assert_eq!(tui.app.dir, "archive/old");
    mouse(&mut tui, click, column("archive") + 6, 0);
    assert_eq!(tui.app.dir, "archive");
    screen(&mut tui, 100, 12);
    mouse(&mut tui, click, 1, 0);
    assert_eq!(tui.app.dir, "");
}

#[test]
fn clicks_open_rows_and_the_wheel_scrolls_the_pane_under_it() {
    let fixture = Fixture::new("mouse");
    let mut tui = fixture.tui();
    let shown = screen(&mut tui, 100, 13);
    let click = MouseEventKind::Down(MouseButton::Left);
    mouse(&mut tui, click, 3, 9);
    mouse(&mut tui, click, 3, 12);
    assert!(tui.app.note.is_none());
    mouse(&mut tui, click, 3, spot(&shown, "long").1);
    assert_eq!(
        tui.app.note.as_ref().map(|n| n.path.as_str()),
        Some("long.md")
    );
    assert_eq!(tui.row.at, 3);
    screen(&mut tui, 100, 13);
    mouse(&mut tui, MouseEventKind::ScrollDown, 50, 5);
    assert_eq!(tui.scroll, 3);
    mouse(&mut tui, MouseEventKind::ScrollUp, 3, 5);
    assert_eq!((tui.scroll, tui.row.at), (3, 0));
    tui.app.update(Msg::OpenDir("projects".into()));
    tui.reload();
    let shown = screen(&mut tui, 100, 13);
    mouse(&mut tui, click, 3, spot(&shown, " ..").1);
    assert_eq!(tui.app.dir, "");
    assert_eq!(tui.app.screen, Screen::List);
    screen(&mut tui, 100, 13);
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
    let shown = screen(&mut tui, 60, 6);
    assert!(shown[0].ends_with(" › projects › ideas"));
    assert_eq!(shown[1], " Ideas");
}
