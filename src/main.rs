mod app;
mod doc;
mod graph;
mod links;
mod mouse;
mod plain;
mod search;
mod tui;
mod update;
mod vault;
mod view;

use std::env;
use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::io::{self, IsTerminal};
use std::path::{Component, Path, PathBuf};
use std::process;
use std::thread;
use std::time::{Duration, Instant};

use tern_sdk::term::{self, Tty};
use tern_sdk::wire::{RevealAt, ScrollBy, blob_id, feature, kind};
use tern_sdk::{
    Capabilities, Event, Font, Input, Key, Options, Session, Surface, SurfaceOptions, Waker,
};

use crate::app::{App, Effect, Msg};
use crate::graph::{Camera, Scope};
use crate::mouse::{Act, Mouse, Tap, Tracking};
use crate::search::TextIndex;
use crate::vault::Vault;
use crate::view::graph::{Aim, Plot};
use crate::view::{Host, Layout, chart};

const USAGE: &str = "usage: rbook [DIR] [NOTE]
       rbook tui [DIR] [NOTE]
       rbook update
  tui      open the terminal interface, even in a TSP terminal
  update   replace this binary with the latest release
To open a folder named tui or update: rbook ./tui, rbook ./update
rbook opens DIR (default: the current folder) to read, at NOTE when given:
a native view in a TSP terminal, its own terminal interface anywhere else.
When its input or output is not a terminal it prints the note paths, or
NOTE itself, as plain text: rbook DIR | head, rbook DIR NOTE > copy.md
rbook looks for a new release at most once a day and says when there is one;
set RBOOK_NO_UPDATE_CHECK=1 to turn that off";
const MAX_REOPENS: u32 = 3;
const EIO: i32 = 5;
// How far the pointer may slip, in pixels, before a click is a drag.
const SLIP: f32 = 4.;
// A cell this high is one of a dense screen.
const DENSE_CELL_H: f64 = 28.;

enum Stop {
    Quit,
    GaveUp(String),
}

enum Mode<S> {
    Native(S),
    Tui,
    Print,
}

enum Args {
    Help,
    Version,
    Update,
    Run {
        dir: Option<PathBuf>,
        note: Option<PathBuf>,
        tui: bool,
    },
}

fn main() -> Result<(), Box<dyn Error>> {
    let (dir, note, tui) = match parse_args(env::args_os().skip(1)) {
        Ok(Args::Help) => {
            println!("{USAGE}");
            return Ok(());
        }
        Ok(Args::Version) => {
            println!("rbook {}", update::CURRENT);
            return Ok(());
        }
        Ok(Args::Update) => self_update(),
        Ok(Args::Run { dir, note, tui }) => (dir, note, tui),
        Err(err) => usage_error(&err),
    };
    let newer = update::notice();
    let Some((root, note)) = locate(dir, note)? else {
        usage_error("can't pass NOTE when DIR is a markdown file");
    };
    let (root, vault) = match open_vault(&root) {
        Ok(opened) => opened,
        Err(err) => {
            eprintln!("rbook: cannot open {}: {err}", root.display());
            process::exit(1);
        }
    };
    let note = match note {
        Some(note) => match locate_note(&vault, &root, &note) {
            Some(path) => Some(path),
            None => {
                eprintln!(
                    "rbook: {} is not a note in {}",
                    note.display(),
                    root.display()
                );
                process::exit(2);
            }
        },
        None => None,
    };
    let mouse = Mouse::default();
    let connect = || {
        let options = Options::new().app("rbook").version(update::CURRENT);
        let session = if !direct() {
            Session::<Msg>::connect(options)?
        } else if term::is_tty() {
            Session::with_terminal(Tap::new(Tty::open()?, mouse.clone()), options)?
        } else {
            None
        };
        Ok::<_, tern_sdk::Error>(session.filter(|session| Host::draws(session.caps())))
    };
    let stdin_tty = io::stdin().is_terminal();
    let stdout_tty = io::stdout().is_terminal();
    match mode(tui, connect, stdin_tty, stdout_tty)? {
        Mode::Native(session) => {
            let app = start(vault, newer, note);
            #[cfg(unix)]
            wake_on_winch(session.waker());
            let waker = session.waker();
            build_index(&app, move || {
                if let Some(waker) = waker {
                    waker.wake();
                }
            });
            serve(session, app, &mouse)
        }
        Mode::Tui => {
            let app = start(vault, newer, note);
            build_index(&app, || {});
            match tui::run(app) {
                Err(err) if !gone(&err) => Err(err.into()),
                _ => Ok(()),
            }
        }
        Mode::Print => print(&vault, note.as_deref(), newer),
    }
}

// Whether the SDK would talk to the terminal itself. In a multiplexer it does more than
// that, so there it opens the terminal and the mouse is not read.
fn direct() -> bool {
    let set = |name: &str| env::var_os(name).is_some_and(|value| !value.is_empty());
    !set("TMUX")
        && !set("STY")
        && !set("ZELLIJ")
        && env::var_os("TERN_TSP").is_none_or(|v| v != "0")
}

fn mode<S, E>(
    tui: bool,
    connect: impl FnOnce() -> Result<Option<S>, E>,
    stdin_tty: bool,
    stdout_tty: bool,
) -> Result<Mode<S>, E> {
    let session = if tui { None } else { connect()? };
    Ok(match session {
        Some(session) => Mode::Native(session),
        None if stdin_tty && stdout_tty => Mode::Tui,
        None => Mode::Print,
    })
}

fn start(vault: Vault, newer: Option<String>, note: Option<String>) -> App {
    let mut app = App::new(vault);
    app.newer = newer;
    if let Some(path) = note {
        app.update(Msg::OpenNote(path));
    }
    app
}

fn build_index(app: &App, ready: impl FnOnce() + Send + 'static) {
    let vault = app.vault.clone();
    let index = app.index.clone();
    thread::spawn(move || {
        index.set(TextIndex::build(&vault));
        ready();
    });
}

fn print(vault: &Vault, note: Option<&str>, newer: Option<String>) -> Result<(), Box<dyn Error>> {
    let printed = plain::run(&mut io::stdout().lock(), vault, note);
    if let Some(version) = newer.filter(|_| io::stderr().is_terminal()) {
        eprintln!("rbook: version {version} is available, run `rbook update`");
    }
    match printed {
        Err(err) if err.kind() != io::ErrorKind::BrokenPipe => Err(err.into()),
        _ => Ok(()),
    }
}

fn usage_error(message: &str) -> ! {
    eprintln!("rbook: {message}\n{USAGE}");
    process::exit(2);
}

fn self_update() -> ! {
    if Path::new("update").exists() {
        eprintln!("rbook: updating rbook; to open ./update instead, run `rbook ./update`");
    }
    match update::run() {
        Ok(()) => process::exit(0),
        Err(err) => {
            eprintln!("rbook: {err}");
            process::exit(1);
        }
    }
}

fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Args, String> {
    let mut positional = Vec::new();
    for arg in args {
        match arg.to_str() {
            Some("-h" | "--help") => return Ok(Args::Help),
            Some("-V" | "--version") => return Ok(Args::Version),
            Some(text) if text.len() > 1 && text.starts_with('-') => {
                return Err(format!("unknown option {text}"));
            }
            _ => positional.push(PathBuf::from(arg)),
        }
    }
    let command = positional.first().and_then(|first| first.to_str());
    if command == Some("update") {
        if positional.len() > 1 {
            return Err(
                "update takes no arguments (to open a folder named update: rbook ./update)"
                    .to_string(),
            );
        }
        return Ok(Args::Update);
    }
    let tui = command == Some("tui");
    let mut positional = positional.into_iter().skip(usize::from(tui));
    let (dir, note) = (positional.next(), positional.next());
    if positional.next().is_some() {
        return Err("too many arguments".to_string());
    }
    Ok(Args::Run { dir, note, tui })
}

fn locate(
    dir: Option<PathBuf>,
    note: Option<PathBuf>,
) -> io::Result<Option<(PathBuf, Option<PathBuf>)>> {
    let dir = match dir {
        Some(dir) => dir,
        None => env::current_dir()?,
    };
    if !(dir.is_file() && is_markdown(&dir)) {
        return Ok(Some((dir, note)));
    }
    if note.is_some() {
        return Ok(None);
    }
    let parent = dir
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .to_path_buf();
    Ok(Some((parent, dir.file_name().map(PathBuf::from))))
}

fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
}

fn open_vault(root: &Path) -> io::Result<(PathBuf, Vault)> {
    let root = fs::canonicalize(root)?;
    let vault = Vault::open(&root)?;
    Ok((root, vault))
}

fn locate_note(vault: &Vault, root: &Path, note: &Path) -> Option<String> {
    find_note(vault, root, &root.join(note)).or_else(|| {
        let cwd = env::current_dir().ok()?;
        find_note(vault, root, &cwd.join(note))
    })
}

fn find_note(vault: &Vault, root: &Path, full: &Path) -> Option<String> {
    let lexical = full.strip_prefix(root).ok().and_then(slash_path);
    let canonical = fs::canonicalize(full)
        .ok()
        .and_then(|path| path.strip_prefix(root).ok().and_then(slash_path));
    [lexical, canonical]
        .into_iter()
        .flatten()
        .find(|path| vault.contains(path))
}

fn slash_path(relative: &Path) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(part) => parts.push(part.to_str()?),
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop()?;
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(parts.join("/"))
}

fn serve(mut session: Session<Msg>, app: App, mouse: &Mouse) -> Result<(), Box<dyn Error>> {
    let stopped = run(&mut session, app, mouse);
    // Before the session drains its input, or late reports would reach the shell.
    let quiet = session.write_raw(&mouse.turn(Tracking::Off));
    let closed = session.close().and(quiet);
    match stopped {
        Ok(Stop::Quit) => Ok(closed?),
        Ok(Stop::GaveUp(why)) => {
            eprintln!("rbook: {why}");
            process::exit(1);
        }
        Err(err) if hung_up(&err) => Ok(()),
        Err(err) => Err(err.into()),
    }
}

fn run(session: &mut Session<Msg>, mut app: App, mouse: &Mouse) -> Result<Stop, tern_sdk::Error> {
    resize(&mut app, session.caps());
    let mut host = Host::of(session.caps());
    host.charts &= direct();
    let mut sf = open_surface(session, &app, host, mouse)?;
    let mut reopens = 0;
    let mut last_error: Option<String> = None;
    loop {
        let input = session.next(sf.late())?;
        let effect = match input {
            None => {
                session.pump(sf.rest())?;
                let before = (app.rows, app.window);
                resize(&mut app, session.caps());
                let resized = before != (app.rows, app.window);
                match sf.pointed(&mut app, host) {
                    Effect::Nothing if resized || app.text_search() => Effect::Redraw,
                    effect => effect,
                }
            }
            Some(Input::Msg(msg, _)) => {
                reopens = 0;
                app.update(msg)
            }
            Some(Input::Key(key)) => {
                reopens = 0;
                if let Some(edge) = nudge(&app, host, &key).filter(|_| sf.chart.is_none()) {
                    surface_lost(session.reveal(sf.id, &edge, RevealAt::Nearest))?;
                    Effect::Nothing
                } else {
                    app.key(&key)
                }
            }
            Some(Input::Event(Event::Resize(_))) => {
                reopens = 0;
                resize(&mut app, session.caps());
                Effect::Redraw
            }
            Some(Input::Event(Event::Error(error))) => {
                last_error = Some(error.msg);
                Effect::Nothing
            }
            // The glide duration follows Reduce Motion before the next click.
            Some(Input::Event(Event::Motion(_))) => Effect::Redraw,
            Some(Input::Event(event)) => sf.scrolled(&mut app, &event),
            Some(Input::Clipboard(_)) => Effect::Nothing,
        };
        if effect == Effect::Quit {
            return Ok(Stop::Quit);
        }
        if !host.charted(&app) {
            app.camera = view::graph::settle(app.camera);
        }
        if !session.is_open(sf.id) || surface_lost(apply(session, &mut sf, &app, host, effect))? {
            if reopens == MAX_REOPENS {
                return Ok(Stop::GaveUp(gave_up(last_error.as_deref())));
            }
            reopens += 1;
            sf = open_surface(session, &app, host, mouse)?;
        }
    }
}

fn surface_lost(shown: Result<(), tern_sdk::Error>) -> Result<bool, tern_sdk::Error> {
    match shown {
        Ok(()) => Ok(false),
        Err(tern_sdk::Error::SurfaceClosed(_)) => Ok(true),
        Err(err) => Err(err),
    }
}

fn gave_up(last_error: Option<&str>) -> String {
    let why = format!("the terminal closed the surface {MAX_REOPENS} times in a row");
    match last_error {
        Some(error) => format!("{why}; last error: {error}"),
        None => why,
    }
}

fn hung_up(err: &tern_sdk::Error) -> bool {
    match err {
        tern_sdk::Error::InputClosed => true,
        tern_sdk::Error::Io(source) => gone(source),
        _ => false,
    }
}

fn gone(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset | io::ErrorKind::UnexpectedEof
    ) || err.raw_os_error() == Some(EIO)
}

fn resize(app: &mut App, caps: &Capabilities) {
    // Tern counts a cell in the screen's own pixels, rsttyd in the page's.
    let dense = |h: f64| caps.has_kind(kind::SPLIT) && h >= DENSE_CELL_H;
    let cell = caps.cell.map(|cell| {
        let scale = if dense(cell.h) { 2. } else { 1. };
        (cell.w / scale, cell.h / scale)
    });
    app.resize(caps.cols, cell.map(|(w, _)| w));
    // Under a screen surface the pty keeps the pane grid's size.
    let rows = ratatui::crossterm::terminal::size().map_or(0, |(_, rows)| rows);
    app.set_rows(u32::from(rows), cell.map(|(_, h)| h));
    // rmux corrects the pixels of a pane once the graph is up, with no change in its cells.
    app.window = ratatui::crossterm::terminal::window_size()
        .ok()
        .filter(|size| size.width > 0 && size.height > 0)
        .map(|size| (size.width.into(), size.height.into()));
}

// Tern's resize event reports only width changes; the pty reports height too.
#[cfg(unix)]
fn wake_on_winch(waker: Option<Waker>) {
    let Some(waker) = waker else { return };
    let Ok(mut signals) = signal_hook::iterator::Signals::new([signal_hook::consts::SIGWINCH])
    else {
        return;
    };
    thread::spawn(move || {
        for _ in signals.forever() {
            waker.wake();
        }
    });
}

struct Page {
    id: Surface,
    // The last graph, at every zoom it was drawn at.
    plotted: Option<Plotted>,
    plots: Vec<(f32, Plot, Vec<String>)>,
    // What the host shows as far as known, and where it was last sent.
    shown: Camera,
    aim: Aim,
    // The view's size when it last rested, and the grid's.
    rested: Option<((f64, f64), (u32, u32))>,
    mouse: Mouse,
    // Set while the surface is the one the mouse moves the graph on.
    chart: Option<Chart>,
}

#[derive(Default)]
struct Chart {
    grab: Option<Grab>,
    // The note under the pointer.
    over: Option<usize>,
    wheeled: Option<Instant>,
    // What the host was sent: the plot in `plots`, the camera and the note.
    drawn: Option<usize>,
    looked: Option<Camera>,
    marked: Option<usize>,
    apart: Option<usize>,
    moved: Option<Instant>,
    // The drawing on show is not the one for this zoom.
    late: bool,
}

// A mouse reports far more moves than a screen shows.
const STEP: Duration = Duration::from_millis(8);
// A drawing for another zoom is the slow part of zooming, so it waits for the wheel to rest.
const REST: Duration = Duration::from_millis(120);

// A press on the map: a click until it moves.
struct Grab {
    at: (f32, f32),
    camera: Camera,
    moved: bool,
}

// Tern turns a wheel's travel into one report a line. rsttyd sends one for each event: a
// notch is one, a trackpad sends dozens a second.
fn gain(host: Host, since: Option<Duration>) -> f32 {
    match (host.layout, since) {
        (Layout::Split, _) => 1.04,
        (Layout::Row, Some(since)) if since < Duration::from_millis(80) => 1.03,
        (Layout::Row, _) => 1.2,
    }
}

fn window(app: &App) -> (f64, f64) {
    app.window.unwrap_or((
        f64::from(app.cols) * app.cell_w,
        f64::from(app.rows) * app.cell_h,
    ))
}

// A host that does not say where its view is can still move it by a step.
fn nudge(app: &App, host: Host, key: &Key) -> Option<String> {
    match app.screen {
        app::Screen::Graph(scope) if !host.reports => view::graph::beyond(scope, key),
        _ => None,
    }
}

// What a drawn graph depends on besides the zoom.
#[derive(PartialEq)]
struct Plotted {
    scope: Scope,
    note: Option<usize>,
    size: (u32, u32),
    cell: (f64, f64),
    window: Option<(f64, f64)>,
}

impl Page {
    fn new(id: Surface, mouse: Mouse, chart: Option<Chart>) -> Page {
        Page {
            id,
            mouse,
            chart,
            plotted: None,
            plots: Vec::new(),
            shown: Camera::HOME,
            aim: Aim {
                camera: Camera::HOME,
                jump: false,
            },
            rested: None,
        }
    }

    fn search(&self) -> &'static str {
        if self.chart.is_some() {
            chart::SEARCH
        } else {
            view::SEARCH
        }
    }

    // How long until a drawing that waits is due.
    fn late(&self) -> Option<Duration> {
        let chart = self.chart.as_ref().filter(|chart| chart.late)?;
        let wheeled = chart.wheeled.map_or(REST, |wheeled| wheeled.elapsed());
        Some(REST.saturating_sub(wheeled))
    }

    // How long until the map may move again.
    fn rest(&self) -> Duration {
        let moved = self.chart.as_ref().and_then(|chart| chart.moved);
        moved.map_or(Duration::ZERO, |moved| STEP.saturating_sub(moved.elapsed()))
    }

    // What the mouse did since the last look.
    fn pointed(&mut self, app: &mut App, host: Host) -> Effect {
        let reports = self.mouse.take();
        let Some(chart) = &mut self.chart else {
            return Effect::Nothing;
        };
        let Some((_, plot, _)) = chart.drawn.and_then(|at| self.plots.get(at)) else {
            return Effect::Nothing;
        };
        let size = chart::size(app);
        let window = window(app);
        let mut camera = app.camera;
        for report in reports {
            let at = chart::share(app, host, report, window);
            match report.act {
                Act::Press => {
                    chart.grab = Some(Grab {
                        at,
                        camera,
                        moved: false,
                    });
                }
                Act::Move { held: true } => {
                    let Some(grab) = &mut chart.grab else {
                        continue;
                    };
                    let by = (grab.at.0 - at.0, grab.at.1 - at.1);
                    grab.moved |= (by.0 * size.0).hypot(by.1 * size.1) > SLIP;
                    if grab.moved {
                        camera = grab.camera.pan(by);
                        chart.over = None;
                    }
                }
                Act::Move { held: false } => {
                    chart.grab = None;
                    chart.over = chart::hit(plot, camera, at);
                }
                Act::Release => {
                    let clicked = chart.grab.take().is_some_and(|grab| !grab.moved);
                    chart.over = chart::hit(plot, camera, at);
                    if let Some(id) = chart.over.filter(|_| clicked) {
                        return app.update(Msg::OpenNode(id));
                    }
                }
                Act::WheelUp | Act::WheelDown => {
                    let now = Instant::now();
                    let since = chart.wheeled.replace(now).map(|last| now - last);
                    let by = gain(host, since);
                    let by = if report.act == Act::WheelUp {
                        by
                    } else {
                        1. / by
                    };
                    camera = camera.zoom_to(camera.zoom * by, at);
                    chart.grab = None;
                    chart.over = chart::hit(plot, camera, at);
                }
            }
        }
        if camera != app.camera {
            app.update(Msg::Look(camera))
        } else if chart.over != chart.marked || self.late() == Some(Duration::ZERO) {
            Effect::Redraw
        } else {
            Effect::Nothing
        }
    }

    fn draw_chart(
        &mut self,
        session: &mut Session<Msg>,
        app: &App,
        host: Host,
        wanted: Plotted,
    ) -> Result<(), tern_sdk::Error> {
        let Some(chart) = &mut self.chart else {
            return Ok(());
        };
        let scope = wanted.scope;
        if self.plotted.as_ref() != Some(&wanted) {
            if self.plotted.is_none() {
                session.stylesheet(self.id, "graph", Some(&view::graph::stylesheet(host)))?;
                session.stylesheet(self.id, "chart", Some(chart::STYLE))?;
            }
            session.stylesheet(self.id, "bars", Some(&chart::bars(app, host, window(app))))?;
            self.plotted = Some(wanted);
            self.plots.clear();
            chart.drawn = None;
            chart.over = None;
        }
        if chart.looked != Some(app.camera) {
            session.stylesheet(self.id, "look", Some(&chart::look(app.camera)))?;
            chart.looked = Some(app.camera);
            chart.moved = Some(Instant::now());
        }
        if chart.marked != chart.over {
            let sheet = chart.over.and_then(|id| chart::over(app, id));
            session.stylesheet(self.id, "over", sheet.as_deref())?;
            chart.marked = chart.over;
        }
        let zoom = view::graph::zoom_at(view::graph::level_under(app.camera));
        let resting = chart
            .wheeled
            .is_none_or(|wheeled| wheeled.elapsed() >= REST);
        let ready = self.plots.iter().position(|(drawn, ..)| *drawn == zoom);
        chart.late = !resting && chart.drawn.is_some() && chart.drawn != ready;
        let at = match chart.drawn.filter(|_| chart.late).or(ready) {
            Some(at) => at,
            None => {
                let plot = Plot::new(app, host, scope, chart::size(app), zoom);
                let links = send_links(session, &plot)?;
                self.plots.push((zoom, plot, links));
                self.plots.len() - 1
            }
        };
        let (zoom, plot, links) = &self.plots[at];
        let level = view::graph::level_under(Camera {
            zoom: *zoom,
            ..app.camera
        });
        let apart = plot.apart(chart.over);
        if (chart.drawn, chart.apart) != (Some(at), apart) {
            session.render(self.id, host.chart(app, plot, links, level, apart))?;
            (chart.drawn, chart.apart) = (Some(at), apart);
        }
        Ok(())
    }

    fn scrolled(&mut self, app: &mut App, event: &Event) -> Effect {
        if !matches!(app.screen, app::Screen::Graph(_)) {
            return Effect::Nothing;
        }
        let Some(camera) = view::graph::seen(app.camera, event) else {
            return Effect::Nothing;
        };
        let now = (view::graph::extent(event), (app.cols, app.rows));
        let before = self.rested.replace(now);
        // The host resized the view and says so next: this is not where the user went.
        if before.is_some_and(|(view, grid)| view != now.0 && grid == now.1) {
            return Effect::Nothing;
        }
        self.shown = camera;
        app.update(Msg::Look(camera))
    }

    fn render(
        &mut self,
        session: &mut Session<Msg>,
        app: &App,
        host: Host,
    ) -> Result<(), tern_sdk::Error> {
        if host.charted(app) != self.chart.is_some() {
            let mouse = self.mouse.clone();
            session.close_surface(self.id, false)?;
            *self = open_surface(session, app, host, &mouse)?;
            return Ok(());
        }
        let app::Screen::Graph(scope) = app.screen else {
            self.shown = Camera::HOME;
            return session.render(self.id, host.view(app, session.caps().reduce_motion));
        };
        let wanted = Plotted {
            scope,
            note: app.current_id(),
            size: (app.cols, app.rows),
            cell: (app.cell_w, app.cell_h),
            window: app.window,
        };
        if self.chart.is_some() {
            return self.draw_chart(session, app, host, wanted);
        }
        let camera = app.camera;
        let before = std::mem::replace(&mut self.shown, camera);
        let mut moved = camera != before;
        if moved {
            self.aim.jump = false;
        }
        if self.plotted.as_ref() != Some(&wanted) {
            if self.plotted.is_none() {
                session.stylesheet(self.id, "graph", Some(&view::graph::stylesheet(host)))?;
            }
            self.plotted = Some(wanted);
            self.plots.clear();
            moved = true;
        }
        // Without reports only the host knows the middle, and its sheet keeps it.
        let kept = !host.reports && camera == before.zoom_to(camera.zoom, view::graph::MIDDLE);
        moved &= camera.zoom > 1. && !kept;
        if moved {
            self.aim = Aim { camera, jump: true };
        }
        let drawn = self
            .plots
            .iter()
            .position(|(zoom, ..)| *zoom == camera.zoom);
        let at = drawn.unwrap_or(self.plots.len());
        if drawn.is_none() {
            let view = view::graph::size(app, host, scope);
            let plot = Plot::new(app, host, scope, view, camera.zoom);
            let links = send_links(session, &plot)?;
            self.plots.push((camera.zoom, plot, links));
        }
        let (_, plot, links) = &self.plots[at];
        session.render(self.id, host.graph(app, plot, links, self.aim))?;
        if moved {
            let eye = view::graph::node(scope, "eye");
            session.reveal(self.id, &eye, RevealAt::Nearest)?;
        }
        Ok(())
    }
}

// Tern hashes a blob itself, but rmux and rsttyd 3.38 drop one that does not name its id,
// and the SDK has no field for it: it goes after the type.
fn send_links(session: &mut Session<Msg>, plot: &Plot) -> Result<Vec<String>, tern_sdk::Error> {
    let send = |svg: &String| {
        let mime = format!("image/svg+xml;id={}", blob_id(svg.as_bytes()));
        session.blob(svg.clone().into_bytes(), Some(&mime))
    };
    plot.links.iter().map(send).collect()
}

fn open_surface(
    session: &mut Session<Msg>,
    app: &App,
    host: Host,
    mouse: &Mouse,
) -> Result<Page, tern_sdk::Error> {
    let charted = host.charted(app);
    session.write_raw(&mouse.turn(if charted {
        Tracking::Pixels
    } else {
        Tracking::Off
    }))?;
    if charted && !host.overlay {
        session.write_raw(chart::make_room(app, host).as_bytes())?;
    }
    let options = match host.layout {
        _ if charted && host.overlay => SurfaceOptions::screen().role(view::OVERLAY_ROLE),
        _ if charted => SurfaceOptions::flow(),
        Layout::Split => SurfaceOptions::screen(),
        Layout::Row => SurfaceOptions::inline(),
    };
    let sf = session.open(
        options
            .title("rbook")
            .font(Font::Sans)
            .closable(true)
            .keep(false),
    )?;
    if session.caps().has_feature(feature::STYLES) {
        session.stylesheet(sf, "hits", Some(view::HITS_STYLE))?;
        session.stylesheet(sf, "doc", Some(view::DOC_STYLE))?;
        let side = match host.layout {
            Layout::Split => view::SPLIT_STYLE,
            Layout::Row => view::STICKY_STYLE,
        };
        session.stylesheet(sf, "side", Some(side))?;
    }
    let mut page = Page::new(sf, mouse.clone(), charted.then(Chart::default));
    page.render(session, app, host)?;
    session.focus(sf, Some(page.search()))?;
    if !charted {
        session.reveal(sf, view::TOP, RevealAt::Start)?;
    }
    Ok(page)
}

fn apply(
    session: &mut Session<Msg>,
    page: &mut Page,
    app: &App,
    host: Host,
    effect: Effect,
) -> Result<(), tern_sdk::Error> {
    if matches!(effect, Effect::Redraw | Effect::Top | Effect::Search) {
        page.render(session, app, host)?;
    }
    let sf = page.id;
    if matches!(effect, Effect::Top | Effect::Search) && page.chart.is_none() {
        if host.layout == Layout::Split
            && !matches!(app.screen, app::Screen::Graph(_))
            && !app.narrow()
            && session.caps().has_feature(feature::SCROLL)
        {
            // Navigation starts the newly shown content at the top, not its sibling.
            let target = if !app.list_collapsed()
                && (effect == Effect::Search || app.screen == app::Screen::List)
            {
                "main.split.list"
            } else {
                "main.split.pane"
            };
            session.scroll(sf, target, ScrollBy::Start)?;
        } else {
            session.reveal(sf, view::TOP, RevealAt::Start)?;
        }
    }
    if matches!(effect, Effect::Search | Effect::Focus) {
        session.focus(sf, Some(page.search()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;
    use std::time::Duration;

    use tern_sdk::term::Terminal;

    use super::*;

    // A host in memory: it answers the hello, acks each frame and keeps it.
    #[derive(Default)]
    struct Wire {
        input: VecDeque<Vec<u8>>,
        frames: Vec<String>,
    }

    struct Host {
        wire: Rc<RefCell<Wire>>,
        hello: String,
    }

    fn message(verb: char, body: &str) -> Vec<u8> {
        format!("\x1b_tsp;{verb};{body}\x1b\\").into_bytes()
    }

    fn field<'a>(json: &'a str, name: &str) -> &'a str {
        let value = json.split_once(name).map_or("", |(_, rest)| rest);
        value.split([',', '}']).next().unwrap_or("")
    }

    impl Terminal for Host {
        fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
            let mut wire = self.wire.borrow_mut();
            for sent in String::from_utf8_lossy(bytes).split("\x1b_tsp;").skip(1) {
                let sent = sent.split('\x1b').next().unwrap_or("");
                if sent.starts_with("q;") {
                    wire.input.push_back(message('r', &self.hello));
                } else if let Some(frame) = sent.strip_prefix("f;") {
                    let (sf, s) = (field(frame, "\"sf\":"), field(frame, "\"s\":"));
                    let ack = format!(r#"{{"ev":"ack","sf":{sf},"s":{s}}}"#);
                    wire.input.push_back(message('e', &ack));
                    wire.frames.push(frame.to_owned());
                }
            }
            Ok(())
        }

        fn read(&mut self, buf: &mut [u8], _: Option<Duration>) -> io::Result<Option<usize>> {
            let Some(mut bytes) = self.wire.borrow_mut().input.pop_front() else {
                return Ok(None);
            };
            let rest = bytes.split_off(bytes.len().min(buf.len()));
            buf[..bytes.len()].copy_from_slice(&bytes);
            if !rest.is_empty() {
                self.wire.borrow_mut().input.push_front(rest);
            }
            Ok(Some(bytes.len()))
        }
    }

    struct Bench {
        session: Session<Msg>,
        wire: Rc<RefCell<Wire>>,
        sf: Page,
        host: view::Host,
        app: App,
        opened: Vec<String>,
    }

    impl Bench {
        fn new(kinds: &str, app: App) -> Bench {
            Bench::with(kinds, r#""scroll","styles","blobs""#, app)
        }

        fn with(kinds: &str, features: &str, app: App) -> Bench {
            let wire = Rc::new(RefCell::new(Wire::default()));
            let hello = format!(
                r#"{{"r":"hello","v":1,"term":"tern","kinds":[{kinds}],"features":[{features}],"credits":2,"cols":200}}"#
            );
            let term = Host {
                wire: Rc::clone(&wire),
                hello,
            };
            let mut options = Options::new();
            options.record = None;
            let mouse = Mouse::default();
            let mut session = Session::with_terminal(Tap::new(term, mouse.clone()), options)
                .expect("handshake")
                .expect("a TSP host");
            let host = view::Host::of(session.caps());
            let sf = open_surface(&mut session, &app, host, &mouse).expect("surface");
            let mut bench = Bench {
                session,
                wire,
                sf,
                host,
                app,
                opened: Vec::new(),
            };
            bench.opened = bench.turn(None);
            bench
        }

        // Mouse reports as the terminal writes them.
        fn mouse(&mut self, reports: &str) -> Vec<String> {
            let bytes = reports.replace('<', "\x1b[<").into_bytes();
            self.wire.borrow_mut().input.push_back(bytes);
            self.turn(None)
        }

        // A pixel of the window with this note's dot under it.
        fn dot(&self, id: usize) -> (u32, u32) {
            let plot = &self.sf.plots[self.sf.chart.as_ref().unwrap().drawn.unwrap()].1;
            (0..WINDOW.1 as u32)
                .step_by(3)
                .flat_map(|y| (0..WINDOW.0 as u32).step_by(3).map(move |x| (x, y)))
                .find(|&(x, y)| {
                    let act = Act::Press;
                    let report = mouse::Report { act, x, y };
                    let at = chart::share(&self.app, self.host, report, WINDOW);
                    chart::hit(plot, self.app.camera, at) == Some(id)
                })
                .expect("a dot in view")
        }

        // One pass of the run loop for an event of the host; the frames it sent.
        fn turn(&mut self, event: Option<&str>) -> Vec<String> {
            if let Some(event) = event {
                self.wire.borrow_mut().input.push_back(message('e', event));
            }
            let input = self.session.next(Some(Duration::ZERO)).expect("input");
            let effect = match input {
                Some(Input::Msg(msg, _)) => self.app.update(msg),
                Some(Input::Event(Event::Motion(_))) => Effect::Redraw,
                Some(Input::Event(event)) => self.sf.scrolled(&mut self.app, &event),
                None => self.sf.pointed(&mut self.app, self.host),
                _ => Effect::Nothing,
            };
            if !self.host.charted(&self.app) {
                self.app.camera = view::graph::settle(self.app.camera);
            }
            apply(
                &mut self.session,
                &mut self.sf,
                &self.app,
                self.host,
                effect,
            )
            .expect("frame");
            // Drain the acks, as the next wait of the loop does.
            assert!(matches!(self.session.next(Some(Duration::ZERO)), Ok(None)));
            std::mem::take(&mut self.wire.borrow_mut().frames)
        }
    }

    fn reading() -> App {
        let paths = ["a b/ünï/x.md", "a b/y.md", "z.md"].map(String::from);
        let mut app = App::new(Vault::from_paths(PathBuf::from("/notes/brain"), paths));
        app.cols = 200;
        app.update(Msg::OpenNote("a b/ünï/x.md".into()));
        app
    }

    #[test]
    fn graph_click_opens_the_selected_note_and_back_returns() {
        let root = std::env::temp_dir().join(format!("rbook-nodes-{}", process::id()));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("home.md"), "[[trip]]").unwrap();
        fs::write(root.join("trip.md"), "# Journey").unwrap();
        let app = start(Vault::open(&root).unwrap(), None, Some("home.md".into()));
        let mut bench = Bench::new(r#""el","split""#, app);
        bench.turn(Some(
            r#"{"ev":"action","sf":"s1","id":"dock.bar.graph","act":"click"}"#,
        ));
        bench.turn(Some(
            r#"{"ev":"action","sf":"s1","id":"main.local.view.plane.n1","act":"click"}"#,
        ));
        assert_eq!(bench.app.note.as_ref().unwrap().title, "Journey");
        bench.turn(Some(
            r#"{"ev":"action","sf":"s1","id":"dock.bar.back","act":"click"}"#,
        ));
        assert_eq!(bench.app.note.as_ref().unwrap().path, "home.md");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_click_on_a_link_in_the_text_opens_that_note_and_back_returns() {
        let root = std::env::temp_dir().join(format!("rbook-inline-{}", process::id()));
        fs::create_dir_all(&root).unwrap();
        let text = "plain\n\nto [[trip]] or\n\n| a |\n|---|\n| [**x**](trip.md) |\n";
        fs::write(root.join("home.md"), text).unwrap();
        fs::write(root.join("trip.md"), "# Journey").unwrap();
        for kinds in [r#""el","split""#, r#""el""#] {
            let app = start(Vault::open(&root).unwrap(), None, Some("home.md".into()));
            let mut bench = Bench::new(kinds, app);
            let page = bench.opened.concat();
            let links: Vec<String> = page
                .split(r#"{"id":""#)
                .filter(|node| node.split(r#""c":["#).next().unwrap().contains("rb-link"))
                .map(|node| node.split('"').next().unwrap().to_owned())
                .collect();
            assert_eq!(links.len(), 2, "{page}");
            for id in links {
                bench.turn(Some(&format!(
                    r#"{{"ev":"action","sf":"s1","id":"{id}","act":"click"}}"#
                )));
                assert_eq!(bench.app.note.as_ref().unwrap().title, "Journey");
                bench.turn(Some(
                    r#"{"ev":"action","sf":"s1","id":"dock.bar.back","act":"click"}"#,
                ));
                assert_eq!(bench.app.note.as_ref().unwrap().path, "home.md");
            }
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn reopening_a_graph_sends_its_drawing_once() {
        let root = std::env::temp_dir().join(format!("rbook-drawn-{}", process::id()));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("home.md"), "[[trip]]").unwrap();
        fs::write(root.join("trip.md"), "").unwrap();
        let app = start(Vault::open(&root).unwrap(), None, Some("home.md".into()));
        fs::remove_dir_all(&root).ok();
        let mut bench = Bench::new(r#""el","split""#, app);
        let open = r#"{"ev":"action","sf":"s1","id":"dock.bar.graph","act":"click"}"#;
        let back = r#"{"ev":"action","sf":"s1","id":"dock.bar.back","act":"click"}"#;
        bench.turn(Some(open));
        let drawn = bench.sf.plots[0].2.clone();
        bench.turn(Some(back));
        let frames = bench.turn(Some(open)).concat();
        assert!(drawn.iter().all(|links| frames.contains(links)));
        assert_eq!(bench.sf.plots.len(), 1);
        assert_eq!(bench.sf.plots[0].2, drawn);
    }

    // A graph of two linked notes on a host with these kinds.
    fn charted(name: &str, kinds: &str) -> Bench {
        let root = std::env::temp_dir().join(format!("rbook-{name}-{}", process::id()));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("home.md"), "[[trip]]").unwrap();
        fs::write(root.join("trip.md"), "").unwrap();
        let mut app = start(Vault::open(&root).unwrap(), None, Some("home.md".into()));
        app.update(Msg::Graph(Scope::Local));
        app.map(Scope::Local);
        fs::remove_dir_all(&root).unwrap();
        Bench::new(kinds, app)
    }

    // Twice as fine as the page's own pixels, as on a dense screen.
    const WINDOW: (f64, f64) = (3200., 1600.);

    // The same two notes where the terminal's mouse moves the graph.
    fn moused(name: &str, kinds: &str) -> Bench {
        let mut app = charted(name, r#""el""#).app;
        app.resize(200, Some(8.));
        app.set_rows(50, Some(16.));
        app.window = Some(WINDOW);
        app.camera = Camera::HOME;
        Bench::with(kinds, r#""scroll","styles","blobs","flow""#, app)
    }

    #[test]
    fn the_wheel_zooms_the_native_graph_at_the_pointer_without_a_frame() {
        let mut bench = moused("wheeled", r#""el","split","scroll""#);
        let (x, y) = bench.dot(1);
        let sent = bench.mouse(&format!("<64;{x};{y}M").repeat(5));
        assert!(sent.is_empty(), "{sent:?}");
        assert!(bench.app.camera.zoom > 1.1);
        let (now_x, now_y) = bench.dot(1);
        assert!(now_x.abs_diff(x) <= 9 && now_y.abs_diff(y) <= 9);
        bench.mouse(&format!("<65;{x};{y}M").repeat(9));
        assert_eq!(bench.app.camera, Camera::HOME);
    }

    #[test]
    fn a_window_of_other_pixels_is_measured_again() {
        let mut bench = moused("measured", r#""el","split","scroll""#);
        let bars = |bench: &Bench| chart::bars(&bench.app, bench.host, window(&bench.app));
        let before = bars(&bench);
        bench.app.window = Some((WINDOW.0, WINDOW.1 * 1.03));
        assert_ne!(bars(&bench), before);
        let plotted = |bench: &Bench| bench.sf.plotted.as_ref().unwrap().window;
        assert_eq!(plotted(&bench), Some(WINDOW));
        bench
            .sf
            .render(&mut bench.session, &bench.app, bench.host)
            .unwrap();
        assert_eq!(plotted(&bench), bench.app.window);
    }

    #[test]
    fn a_drawing_for_another_zoom_waits_for_the_wheel_to_rest() {
        let mut bench = moused("rested", r#""el","split","scroll""#);
        let (x, y) = bench.dot(1);
        let sent = bench.mouse(&format!("<64;{x};{y}M").repeat(20));
        assert!(bench.app.camera.zoom > Camera::STEP);
        assert!(sent.is_empty() && bench.sf.plots.len() == 1, "{sent:?}");
        assert!(bench.sf.late().is_some_and(|left| left <= REST));
        std::thread::sleep(REST);
        assert_eq!(bench.sf.late(), Some(Duration::ZERO));
        assert!(!bench.turn(None).is_empty());
        assert_eq!((bench.sf.plots.len(), bench.sf.late()), (2, None));
    }

    #[test]
    fn a_drag_moves_the_native_graph_with_the_pointer_and_a_click_opens_a_note() {
        for kinds in [r#""el","split","scroll""#, r#""el""#] {
            let mut bench = moused("dragged", kinds);
            bench.mouse(&"<64;1600;800M".repeat(12));
            let (x, y) = bench.dot(1);
            let (to_x, to_y) = (x.abs_diff(60), y.abs_diff(40));
            bench.mouse(&format!("<0;{x};{y}M<32;{to_x};{to_y}M"));
            let (now_x, now_y) = bench.dot(1);
            assert!(now_x.abs_diff(to_x) <= 9 && now_y.abs_diff(to_y) <= 9);
            bench.mouse(&format!("<0;{to_x};{to_y}m"));
            assert!(matches!(bench.app.screen, app::Screen::Graph(_)));
            assert!(bench.sf.chart.is_some());

            bench.mouse(&format!("<0;{now_x};{now_y}M<0;{now_x};{now_y}m"));
            assert_eq!(bench.app.note.as_ref().unwrap().path, "trip.md");
            assert!(bench.sf.chart.is_none());
            assert!(bench.sf.mouse.turn(Tracking::Off).is_empty());
        }
    }

    #[test]
    fn a_phone_keeps_the_scrolled_graph_upright_and_on_its_side() {
        for (cols, rows) in [(48, 45), (105, 20)] {
            let mut app = charted("phoned", r#""el""#).app;
            app.resize(cols, Some(8.));
            app.set_rows(rows, Some(16.));
            let bench = Bench::with(r#""el""#, r#""scroll","styles","blobs","flow""#, app);
            assert!(bench.sf.chart.is_none(), "{cols}x{rows}");
        }
    }

    fn acted(id: &str, act: &str) -> String {
        format!(r#"{{"ev":"action","sf":"s1","id":"main.local.{id}","act":"{act}"}}"#)
    }

    fn zoomed(way: &str) -> String {
        format!(r#"{{"ev":"action","sf":"s1","id":"main.scope.zoom.{way}","act":"click"}}"#)
    }

    const REVEAL: &str = r#"["reveal","main.local.view.plane.eye","nearest"]"#;

    #[test]
    fn the_zoom_buttons_grow_the_plane_around_the_middle() {
        let mut bench = charted("zoomed", r#""el","split","scroll""#);
        let near = bench.turn(Some(&zoomed("in"))).concat();
        assert!(near.contains(r#"["set","main.local.view.plane",{"class":"plane z1"}]"#));
        assert!(near.contains(REVEAL) && !near.contains("plane.links"));
        assert_eq!(bench.app.camera, Camera::HOME.zoom_to(1.5, (0.5, 0.5)));
        assert_eq!(bench.sf.aim.camera, bench.app.camera);
        let far = bench.turn(Some(&zoomed("out"))).concat();
        assert!(!far.contains(REVEAL) && !far.contains("plane.links"));
        bench.turn(Some(&zoomed("in")));
        assert_eq!(bench.sf.plots.len(), 2);
    }

    #[test]
    fn a_scroll_report_moves_the_camera_and_sends_nothing() {
        let mut bench = charted("panned", r#""el","split","scroll""#);
        bench.turn(Some(&zoomed("in")));
        bench.turn(Some(&zoomed("in")));
        let report = |left: u32, width: u32| {
            format!(
                r#"{{"ev":"scroll","sf":"s1","id":"main.local.view","value":{{"top":0,"left":{left},"view":{{"w":400,"h":200}},"content":{{"w":{width},"h":450}}}}}}"#
            )
        };
        assert!(bench.turn(Some(&report(250, 900))).is_empty());
        let camera = bench.app.camera;
        assert_eq!((camera.zoom, camera.x), (2.25, 0.5));
        assert!((camera.y - 0.5 / 2.25).abs() < 1e-6);
        let resized = report(0, 900).replace(r#""w":400"#, r#""w":401"#);
        assert!(bench.turn(Some(&resized)).is_empty());
        assert_eq!(bench.app.camera, camera);
        // Late news from another zoom says nothing about this one.
        assert!(bench.turn(Some(&report(0, 600))).is_empty());
        assert_eq!(bench.app.camera, camera);
        let near = bench.turn(Some(&zoomed("in"))).concat();
        assert!(near.contains(REVEAL));
        assert_eq!(
            (bench.app.camera.x, bench.app.camera.y),
            (camera.x, camera.y)
        );
    }

    #[test]
    fn a_double_click_zooms_in_on_its_cell() {
        let corner = "view.plane.ground.r0.c0";
        let mut bench = charted("doubled", r#""el","split","scroll""#);
        let near = bench.turn(Some(&acted(corner, "dblclick"))).concat();
        assert!(near.contains(REVEAL));
        let camera = bench.app.camera;
        assert!(camera.zoom == 1.5 && camera.x < 0.4 && camera.y < 0.5);
    }

    #[test]
    fn a_host_without_reports_keeps_the_middle_itself() {
        let mut bench = charted("kept", r#""el""#);
        let near = bench.turn(Some(&zoomed("in"))).concat();
        assert!(near.contains(r#"["set","main.local.mark",{"class":"z1"}]"#));
        assert!(!near.contains(r#"["reveal""#));
        for node in ["main.local", "main.local.view", "main.local.view.plane"] {
            assert!(!near.contains(&format!(r#"["set","{node}","#)), "{node}");
        }
        assert!(!near.contains(r#""main.local.view.plane.strips"#));
        let jump = acted("view.plane.ground.r0.c0", "dblclick");
        let near = bench.turn(Some(&jump)).concat();
        assert!(near.contains(REVEAL) && near.contains(r#"{"class":"z2 jump"}"#));
        assert_eq!(
            nudge(&bench.app, bench.host, &Key::named("left")).unwrap(),
            "main.local.view.plane.frame.left"
        );
    }

    const FILES: &str = r#"{"ev":"action","sf":"s1","id":"dock.bar.files","act":"click"}"#;

    #[test]
    fn a_files_click_is_one_frame_with_the_glide_already_set() {
        let mut bench = Bench::new(r#""split""#, reading());
        assert!(bench.opened.concat().contains(r#""role":"rbook.files""#));
        let [close] = &bench.turn(Some(FILES))[..] else {
            panic!("closing the list must be one frame");
        };
        assert!(close.contains(r#"["set","main.split",{"role":"rbook.note"}]"#));
        assert!(!close.contains("main.split.list"));
        assert!(bench.turn(None).is_empty());
        let [open] = &bench.turn(Some(FILES))[..] else {
            panic!("a second click, even mid-slide, must be one frame");
        };
        assert!(open.contains(r#"["set","main.split",{"role":"rbook.files"}]"#));
        assert!(!open.contains("main.split.list"));
        assert!(bench.turn(None).is_empty());
    }

    #[test]
    fn reduce_motion_stops_the_glide_before_the_next_click() {
        let mut bench = Bench::new(r#""split""#, reading());
        let [still] = &bench.turn(Some(r#"{"ev":"motion","reduce":true}"#))[..] else {
            panic!("Reduce Motion must reach the host at once");
        };
        assert!(still.contains(r#""role":"rbook.files.still""#));
        let [close] = &bench.turn(Some(FILES))[..] else {
            panic!("closing the list must be one frame");
        };
        assert!(close.contains(r#""role":"rbook.note.still""#));
    }

    #[test]
    fn a_styled_row_keeps_the_scrolled_list_across_files_clicks() {
        let mut bench = Bench::new(r#""row""#, reading());
        for role in ["rbook.note", "rbook.files"] {
            let [frame] = &bench.turn(Some(FILES))[..] else {
                panic!("a Files click must be one frame");
            };
            assert!(frame.contains(&format!(r#"["set","main.split.pane",{{"role":"{role}"}}]"#)));
            assert!(!frame.contains("main.split.side"));
        }
    }

    #[test]
    fn a_crumb_opens_its_folder_in_the_list() {
        let mut bench = Bench::new(r#""split","breadcrumb""#, reading());
        assert_eq!(bench.app.dir, "a b/ünï");
        bench.turn(Some(FILES));
        let middle = r#"{"ev":"select","sf":"s1","id":"main.head","item":"/a b"}"#;
        let frames = bench.turn(Some(middle));
        assert_eq!(bench.app.dir, "a b");
        // The hidden list comes back at that folder.
        assert!(frames[0].contains(r#""role":"rbook.files""#));
        assert!(frames[0].contains(r#""label":"ünï/""#) && frames[0].contains("y.md"));
        let root = r#"{"ev":"select","sf":"s1","id":"main.head","item":"/"}"#;
        let frames = bench.turn(Some(root));
        assert_eq!(bench.app.dir, "");
        assert!(frames[0].contains(r#""label":"a b/""#) && frames[0].contains("z.md"));
    }

    #[test]
    fn a_host_without_breadcrumb_opens_folders_from_buttons() {
        let mut bench = Bench::new(r#""row""#, reading());
        let middle = r#"{"ev":"action","sf":"s1","id":"main.head.c1","act":"click"}"#;
        let frames = bench.turn(Some(middle));
        assert_eq!(bench.app.dir, "a b");
        assert!(frames[0].contains(r#""label":"ünï/""#));
        let root = r#"{"ev":"action","sf":"s1","id":"main.head.c0","act":"click"}"#;
        bench.turn(Some(root));
        assert_eq!(bench.app.dir, "");
    }

    fn parse(args: &[&str]) -> Result<Args, String> {
        parse_args(args.iter().map(OsString::from))
    }

    #[test]
    fn bare_update_is_the_command() {
        assert!(matches!(parse(&["update"]), Ok(Args::Update)));
    }

    #[test]
    fn a_folder_named_update_opens_by_path() {
        for spelled in ["./update", "update/"] {
            let Ok(Args::Run { dir, note, tui }) = parse(&[spelled]) else {
                panic!("{spelled} should open a folder");
            };
            assert_eq!(dir, Some(PathBuf::from(spelled)));
            assert_eq!(note, None);
            assert!(!tui);
        }
        assert!(matches!(
            parse(&["notes", "update"]),
            Ok(Args::Run { note: Some(_), .. })
        ));
    }

    #[test]
    fn tui_is_a_command_that_takes_dir_and_note() {
        let Ok(Args::Run { dir, note, tui }) = parse(&["tui", "notes", "a.md"]) else {
            panic!("tui notes a.md should open the TUI");
        };
        assert!(tui);
        assert_eq!(dir, Some(PathBuf::from("notes")));
        assert_eq!(note, Some(PathBuf::from("a.md")));
        assert!(matches!(
            parse(&["tui"]),
            Ok(Args::Run {
                dir: None,
                note: None,
                tui: true
            })
        ));
        assert!(parse(&["tui", "notes", "a.md", "b.md"]).is_err());
    }

    #[test]
    fn a_folder_named_tui_opens_by_path() {
        let Ok(Args::Run { dir, tui, .. }) = parse(&["./tui"]) else {
            panic!("./tui should open a folder");
        };
        assert!(!tui);
        assert_eq!(dir, Some(PathBuf::from("./tui")));
        assert!(matches!(
            parse(&["notes", "tui"]),
            Ok(Args::Run {
                note: Some(_),
                tui: false,
                ..
            })
        ));
    }

    fn picked(tui: bool, host: bool, stdin_tty: bool, stdout_tty: bool) -> &'static str {
        let connect = || Ok::<_, ()>(host.then_some(()));
        match mode(tui, connect, stdin_tty, stdout_tty) {
            Ok(Mode::Native(())) => "native",
            Ok(Mode::Tui) => "tui",
            Ok(Mode::Print) => "print",
            Err(()) => "error",
        }
    }

    #[test]
    fn a_tsp_host_gets_the_native_view_unless_tui() {
        assert_eq!(picked(false, true, true, true), "native");
        assert_eq!(picked(true, true, true, true), "tui");
    }

    #[test]
    fn a_terminal_without_tsp_gets_the_tui() {
        assert_eq!(picked(false, false, true, true), "tui");
        assert_eq!(picked(true, false, true, true), "tui");
    }

    #[test]
    fn a_pipe_on_either_side_prints() {
        for tui in [false, true] {
            assert_eq!(picked(tui, false, true, false), "print");
            assert_eq!(picked(tui, false, false, true), "print");
            assert_eq!(picked(tui, false, false, false), "print");
        }
    }

    #[test]
    fn tui_never_asks_the_host_and_a_failed_handshake_is_an_error() {
        let refused = || Err::<Option<()>, _>("refused");
        assert!(matches!(mode(true, refused, true, true), Ok(Mode::Tui)));
        assert!(matches!(mode(false, refused, true, true), Err("refused")));
    }

    #[test]
    fn update_rejects_extra_arguments() {
        assert!(parse(&["update", "note.md"]).is_err());
    }
}
