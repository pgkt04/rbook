mod app;
mod links;
mod plain;
mod search;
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

use tern_sdk::wire::RevealAt;
use tern_sdk::{Capabilities, Event, Font, Input, Options, Session, Surface, SurfaceOptions};

use crate::app::{App, Effect, Msg};
use crate::vault::Vault;

const USAGE: &str = "usage: rbook [--plain] [DIR] [NOTE]
       rbook update
  --plain  print note paths (or NOTE) as plain text
  update   replace this binary with the latest release
           (to open a folder named update: rbook ./update)
rbook looks for a new release at most once a day and says when there is one;
set RBOOK_NO_UPDATE_CHECK=1 to turn that off";
const MAX_REOPENS: u32 = 3;
const EIO: i32 = 5;

enum Stop {
    Quit,
    GaveUp(String),
}

enum Args {
    Help,
    Version,
    Update,
    Run {
        dir: Option<PathBuf>,
        note: Option<PathBuf>,
        plain: bool,
    },
}

fn main() -> Result<(), Box<dyn Error>> {
    let (dir, note, plain) = match parse_args(env::args_os().skip(1)) {
        Ok(Args::Help) => {
            println!("{USAGE}");
            return Ok(());
        }
        Ok(Args::Version) => {
            println!("rbook {}", update::CURRENT);
            return Ok(());
        }
        Ok(Args::Update) => self_update(),
        Ok(Args::Run { dir, note, plain }) => (dir, note, plain),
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
    let session = if plain {
        None
    } else {
        let options = Options::new().app("rbook").version(update::CURRENT);
        Session::<Msg>::connect(options)?
    };
    let Some(session) = session else {
        let printed = plain::run(&mut io::stdout().lock(), &vault, note.as_deref());
        if let Some(version) = newer.filter(|_| io::stderr().is_terminal()) {
            eprintln!("rbook: version {version} is available, run `rbook update`");
        }
        return match printed {
            Err(err) if err.kind() != io::ErrorKind::BrokenPipe => Err(err.into()),
            _ => Ok(()),
        };
    };
    let mut app = App::new(vault);
    app.newer = newer;
    if let Some(path) = note {
        app.update(Msg::OpenNote(path));
    }
    serve(session, app)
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
    let mut plain = false;
    for arg in args {
        match arg.to_str() {
            Some("-h" | "--help") => return Ok(Args::Help),
            Some("-V" | "--version") => return Ok(Args::Version),
            Some("--plain") => plain = true,
            Some(text) if text.len() > 1 && text.starts_with('-') => {
                return Err(format!("unknown option {text}"));
            }
            _ => positional.push(PathBuf::from(arg)),
        }
    }
    if positional
        .first()
        .is_some_and(|first| first.as_os_str() == "update")
    {
        if plain || positional.len() > 1 {
            return Err(
                "update takes no arguments (to open a folder named update: rbook ./update)"
                    .to_string(),
            );
        }
        return Ok(Args::Update);
    }
    if positional.len() > 2 {
        return Err("too many arguments".to_string());
    }
    let mut positional = positional.into_iter();
    Ok(Args::Run {
        dir: positional.next(),
        note: positional.next(),
        plain,
    })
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

fn serve(mut session: Session<Msg>, app: App) -> Result<(), Box<dyn Error>> {
    let stopped = run(&mut session, app);
    let closed = session.close();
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

fn run(session: &mut Session<Msg>, mut app: App) -> Result<Stop, tern_sdk::Error> {
    resize(&mut app, session.caps());
    let mut sf = open_surface(session, &app)?;
    let mut reopens = 0;
    let mut last_error: Option<String> = None;
    loop {
        let Some(input) = session.next(None)? else {
            return Ok(Stop::Quit);
        };
        let effect = match input {
            Input::Msg(msg, _) => {
                reopens = 0;
                app.update(msg)
            }
            Input::Key(key) => {
                reopens = 0;
                app.key(&key)
            }
            Input::Event(Event::Resize(_)) => {
                reopens = 0;
                resize(&mut app, session.caps());
                Effect::Redraw
            }
            Input::Event(Event::Error(error)) => {
                last_error = Some(error.msg);
                Effect::Nothing
            }
            Input::Event(_) | Input::Clipboard(_) => Effect::Nothing,
        };
        if effect == Effect::Quit {
            return Ok(Stop::Quit);
        }
        if !session.is_open(sf) || surface_lost(apply(session, sf, &app, effect))? {
            if reopens == MAX_REOPENS {
                return Ok(Stop::GaveUp(gave_up(last_error.as_deref())));
            }
            reopens += 1;
            sf = open_surface(session, &app)?;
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
        tern_sdk::Error::Io(source) => {
            matches!(
                source.kind(),
                io::ErrorKind::BrokenPipe
                    | io::ErrorKind::ConnectionReset
                    | io::ErrorKind::UnexpectedEof
            ) || source.raw_os_error() == Some(EIO)
        }
        _ => false,
    }
}

fn resize(app: &mut App, caps: &Capabilities) {
    app.resize(caps.cols, caps.cell.map(|cell| cell.w));
}

fn open_surface(session: &mut Session<Msg>, app: &App) -> Result<Surface, tern_sdk::Error> {
    let options = SurfaceOptions::inline()
        .title("rbook")
        .font(Font::Sans)
        .closable(true)
        .keep(false);
    let sf = session.open(options)?;
    session.render(sf, view::view(app))?;
    session.focus(sf, Some(view::SEARCH))?;
    session.reveal(sf, view::TOP, RevealAt::Start)?;
    Ok(sf)
}

fn apply(
    session: &mut Session<Msg>,
    sf: Surface,
    app: &App,
    effect: Effect,
) -> Result<(), tern_sdk::Error> {
    match effect {
        Effect::Nothing | Effect::Quit => Ok(()),
        Effect::Redraw => session.render(sf, view::view(app)),
        Effect::Top => {
            session.render(sf, view::view(app))?;
            session.reveal(sf, view::TOP, RevealAt::Start)
        }
        Effect::Focus => session.focus(sf, Some(view::SEARCH)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            let Ok(Args::Run { dir, note, plain }) = parse(&[spelled]) else {
                panic!("{spelled} should open a folder");
            };
            assert_eq!(dir, Some(PathBuf::from(spelled)));
            assert_eq!(note, None);
            assert!(!plain);
        }
        assert!(matches!(
            parse(&["notes", "update"]),
            Ok(Args::Run { note: Some(_), .. })
        ));
    }

    #[test]
    fn update_rejects_extra_arguments() {
        assert!(parse(&["update", "note.md"]).is_err());
        assert!(parse(&["--plain", "update"]).is_err());
    }
}
