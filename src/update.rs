use std::env;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{self, IsTerminal, Read, Write as _};
use std::path::{Path, PathBuf};
use std::process::{self, Child, Command, Stdio};
use std::thread;
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

const RELEASES: &str = "https://github.com/pgkt04/rbook/releases";
const RELEASES_VAR: &str = "RBOOK_RELEASES_URL";
const OFF_VAR: &str = "RBOOK_NO_UPDATE_CHECK";
const SUMS: &str = "SHA256SUMS";
const CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
const TRAILER: &str = "\n%{http_code} %{redirect_url}";
const BAR_WIDTH: u64 = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Version {
    core: [u64; 3],
    release: bool,
}

impl Version {
    fn parse(text: &str) -> Option<Version> {
        let text = text.strip_prefix('v').unwrap_or(text);
        let text = text.split_once('+').map_or(text, |(version, _)| version);
        let (core, release) = match text.split_once('-') {
            Some((core, _)) => (core, false),
            None => (text, true),
        };
        let mut parts = core.split('.').map(|part| {
            let digits = !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
            digits.then(|| part.parse().ok()).flatten()
        });
        let core = [parts.next()??, parts.next()??, parts.next()??];
        parts.next().is_none().then_some(Version { core, release })
    }
}

struct Reply {
    status: u16,
    redirect: String,
    body: Vec<u8>,
}

struct Progress {
    total: Option<u64>,
    line: String,
}

impl Progress {
    fn show(&mut self, done: usize) {
        let line = progress_line(done as u64, self.total);
        if line != self.line {
            eprint!("\r{line}\x1b[K");
            self.line = line;
        }
    }

    fn finish(&self) {
        if !self.line.is_empty() {
            eprintln!();
        }
    }
}

pub fn run() -> Result<(), String> {
    let base = releases();
    let tag = latest(&base)?;
    if !newer(&tag, CURRENT).ok_or_else(|| format!("release tag {tag} is not a version"))? {
        println!("rbook {CURRENT} is up to date (latest release is {tag})");
        return Ok(());
    }
    let asset = asset(env::consts::OS, env::consts::ARCH);
    let missing = || {
        format!(
            "release {tag} has no binary for {} {}; build rbook from source instead",
            env::consts::OS,
            env::consts::ARCH
        )
    };
    let sums = download(&format!("{base}/download/{tag}/{SUMS}"), None)?
        .ok_or_else(|| format!("release {tag} has no {SUMS} file"))?;
    let sums = String::from_utf8_lossy(&sums);
    let expected = checksum(&sums, &asset).ok_or_else(missing)?;
    let url = format!("{base}/download/{tag}/{asset}");
    let progress = io::stderr().is_terminal().then(|| {
        eprintln!("downloading {asset} {tag}");
        Progress {
            total: size(&url),
            line: String::new(),
        }
    });
    let binary = download(&url, progress)?.ok_or_else(missing)?;
    let actual = sha256(&binary);
    if !actual.eq_ignore_ascii_case(expected) {
        return Err(format!(
            "checksum mismatch for {asset} (expected {expected}, got {actual}); rbook was left unchanged"
        ));
    }
    let exe = env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(|err| format!("cannot find the running rbook binary: {err}"))?;
    install(&exe, &binary).map_err(|err| install_error(&exe, &err))?;
    println!("updated rbook {CURRENT} to {tag} at {}", exe.display());
    Ok(())
}

pub fn notice() -> Option<String> {
    if env::var_os(OFF_VAR).is_some_and(|off| !off.is_empty()) {
        return None;
    }
    let cache = cache_file(
        env::var_os("XDG_CACHE_HOME"),
        env::var_os("HOME"),
        env::consts::OS,
    )?;
    let seen = fs::read(&cache).ok();
    let checked = fs::metadata(&cache).and_then(|meta| meta.modified()).ok();
    if due(SystemTime::now(), checked) {
        refresh(&cache, &releases());
    }
    available(seen?, CURRENT)
}

fn releases() -> String {
    env::var(RELEASES_VAR)
        .ok()
        .filter(|url| !url.is_empty())
        .map_or_else(
            || RELEASES.to_owned(),
            |url| url.trim_end_matches('/').to_owned(),
        )
}

fn newer(candidate: &str, current: &str) -> Option<bool> {
    Some(Version::parse(candidate)? > Version::parse(current)?)
}

fn asset(os: &str, arch: &str) -> String {
    format!("rbook-{os}-{arch}")
}

fn checksum<'a>(sums: &'a str, asset: &str) -> Option<&'a str> {
    sums.lines().find_map(|line| {
        let (hash, name) = line.split_once(char::is_whitespace)?;
        let name = name.trim();
        let hex = hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit());
        (hex && name.strip_prefix('*').unwrap_or(name) == asset).then_some(hash)
    })
}

fn sha256(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn tag(redirect: &str) -> Option<&str> {
    let (_, tag) = redirect.rsplit_once("/tag/")?;
    (!tag.is_empty()).then_some(tag)
}

fn parse_reply(mut out: Vec<u8>) -> Option<Reply> {
    let at = out.iter().rposition(|byte| *byte == b'\n')?;
    let (status, redirect) = str::from_utf8(&out[at + 1..]).ok()?.split_once(' ')?;
    let status = status.parse().ok()?;
    let redirect = redirect.to_owned();
    out.truncate(at);
    Some(Reply {
        status,
        redirect,
        body: out,
    })
}

fn available(cached: Vec<u8>, current: &str) -> Option<String> {
    let reply = parse_reply(cached)?;
    let tag = tag(&reply.redirect)?;
    newer(tag, current)?.then(|| tag.strip_prefix('v').unwrap_or(tag).to_owned())
}

fn cache_file(xdg: Option<OsString>, home: Option<OsString>, os: &str) -> Option<PathBuf> {
    let dir = match xdg.map(PathBuf::from).filter(|dir| dir.is_absolute()) {
        Some(dir) => dir,
        None => {
            let home = PathBuf::from(home.filter(|home| !home.is_empty())?);
            home.join(if os == "macos" {
                "Library/Caches"
            } else {
                ".cache"
            })
        }
    };
    Some(dir.join("rbook").join("latest"))
}

fn due(now: SystemTime, checked: Option<SystemTime>) -> bool {
    checked
        .and_then(|at| now.duration_since(at).ok())
        .is_none_or(|age| age >= CHECK_EVERY)
}

fn curl(url: &str, follow: bool, seconds: &str) -> Command {
    let mut curl = Command::new("curl");
    curl.args(["--silent", "--show-error", "--connect-timeout", "10"])
        .args(["--max-time", seconds])
        .args(["--write-out", TRAILER]);
    if follow {
        curl.arg("--location");
    }
    curl.arg(url).stdin(Stdio::null());
    curl
}

fn refresh(cache: &Path, base: &str) {
    let spawned = cache
        .parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| File::create(cache))
        .and_then(|out| {
            let mut check = curl(&format!("{base}/latest"), false, "10");
            // its own process group, so the terminal's Ctrl-C and hangup don't reach it
            #[cfg(unix)]
            std::os::unix::process::CommandExt::process_group(&mut check, 0);
            check.stdout(out).stderr(Stdio::null()).spawn()
        });
    if let Ok(child) = spawned {
        reap(child);
    }
}

fn reap(mut child: Child) {
    thread::spawn(move || {
        let _ = child.wait();
    });
}

fn fetch(url: &str, follow: bool, mut progress: Option<Progress>) -> Result<Reply, String> {
    let mut child = curl(url, follow, "300")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| match err.kind() {
            io::ErrorKind::NotFound => "rbook update needs curl, which is not installed".to_owned(),
            _ => format!("cannot run curl: {err}"),
        })?;
    let mut stdout = child.stdout.take().expect("curl's stdout is piped");
    let mut out = Vec::new();
    let mut chunk = [0; 64 * 1024];
    let read = loop {
        match stdout.read(&mut chunk) {
            Ok(0) => break Ok(()),
            Ok(n) => {
                out.extend_from_slice(&chunk[..n]);
                if let Some(progress) = &mut progress {
                    progress.show(out.len());
                }
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => break Err(err),
        }
    };
    drop(stdout);
    if let Some(progress) = &progress {
        progress.finish();
    }
    let mut why = String::new();
    if let Some(mut stderr) = child.stderr.take() {
        let _ = stderr.read_to_string(&mut why);
    }
    let status = child
        .wait()
        .map_err(|err| format!("cannot run curl: {err}"))?;
    read.map_err(|err| format!("cannot read from curl: {err}"))?;
    if !status.success() {
        return Err(format!(
            "cannot reach {url}; are you offline? ({})",
            why.trim()
        ));
    }
    let reply = parse_reply(out).ok_or_else(|| format!("curl gave no HTTP status for {url}"))?;
    if matches!(reply.status, 403 | 429) {
        return Err(format!(
            "the release server is rate limiting this address (HTTP {} from {url}); try again later",
            reply.status
        ));
    }
    Ok(reply)
}

fn latest(base: &str) -> Result<String, String> {
    let url = format!("{base}/latest");
    let reply = fetch(&url, false, None)?;
    match tag(&reply.redirect) {
        Some(tag) => Ok(tag.to_owned()),
        None if reply.redirect.is_empty() => Err(format!("{url} answered HTTP {}", reply.status)),
        None => Err(format!("no release has been published at {base} yet")),
    }
}

fn download(url: &str, progress: Option<Progress>) -> Result<Option<Vec<u8>>, String> {
    let reply = fetch(url, true, progress)?;
    match reply.status {
        200 => Ok(Some(reply.body)),
        404 => Ok(None),
        status => Err(format!("{url} answered HTTP {status}")),
    }
}

fn size(url: &str) -> Option<u64> {
    let out = curl(url, true, "30")
        .arg("--head")
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| content_length(&String::from_utf8_lossy(&out.stdout)))?
}

fn content_length(headers: &str) -> Option<u64> {
    let mut ok = false;
    let mut length = None;
    for line in headers.lines() {
        if line.starts_with("HTTP/") {
            ok = line.split_whitespace().nth(1) == Some("200");
            length = None;
        } else if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().ok();
        }
    }
    length.filter(|_| ok)
}

fn progress_line(done: u64, total: Option<u64>) -> String {
    let mb = |bytes: u64| bytes as f64 / 1_000_000.0;
    match total.filter(|&total| total > 0) {
        Some(total) => {
            let done = done.min(total);
            let filled = done * BAR_WIDTH / total;
            format!(
                "[{}{}] {:>3}%  {:.1}/{:.1} MB",
                "█".repeat(filled as usize),
                "░".repeat((BAR_WIDTH - filled) as usize),
                done * 100 / total,
                mb(done),
                mb(total)
            )
        }
        None => format!("{:.1} MB", mb(done)),
    }
}

fn install(exe: &Path, binary: &[u8]) -> io::Result<()> {
    let staged = exe.with_file_name(format!(".rbook-update-{}", process::id()));
    let swapped = stage(&staged, binary, exe).and_then(|()| fs::rename(&staged, exe));
    if swapped.is_err() {
        let _ = fs::remove_file(&staged);
    }
    swapped
}

fn stage(staged: &Path, binary: &[u8], exe: &Path) -> io::Result<()> {
    let mode = fs::metadata(exe)?.permissions();
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(staged)?;
    file.write_all(binary)?;
    file.set_permissions(mode)?;
    file.sync_all()
}

fn install_error(exe: &Path, err: &io::Error) -> String {
    let denied = matches!(
        err.kind(),
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem
    );
    match exe.parent() {
        Some(dir) if denied => format!(
            "no permission to replace {}; rerun as a user who can write to {}",
            exe.display(),
            dir.display()
        ),
        _ => format!("cannot replace {}: {err}", exe.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: Duration = Duration::from_secs(60 * 60);

    fn version(text: &str) -> Version {
        Version::parse(text).expect(text)
    }

    #[test]
    fn size_comes_from_the_last_hop_of_a_redirect() {
        let head = "HTTP/2 302 \r\nlocation: https://cdn.example/x\r\ncontent-length: 0\r\n\r\n\
                    HTTP/2 200 \r\nContent-Length: 2659808\r\n\r\n\n200 ";
        assert_eq!(content_length(head), Some(2_659_808));
        assert_eq!(
            content_length("HTTP/2 404 \r\ncontent-length: 9\r\n\r\n"),
            None
        );
        assert_eq!(content_length("HTTP/2 200 \r\n\r\n"), None);
    }

    #[test]
    fn progress_bar_fills_with_the_download_and_stops_at_full() {
        let half = progress_line(1_300_000, Some(2_600_000));
        assert!(
            half.contains(" 50%") && half.contains("1.3/2.6 MB"),
            "{half}"
        );
        assert_eq!(half.matches('█').count() as u64, BAR_WIDTH / 2);
        let over = progress_line(2_600_035, Some(2_600_000));
        assert!(over.contains("100%") && !over.contains('░'), "{over}");
        assert_eq!(progress_line(1_500_000, None), "1.5 MB");
    }

    #[test]
    fn versions_order_by_number_not_by_text() {
        assert!(version("0.10.0") > version("0.9.9"));
        assert!(version("v1.0.0") > version("0.99.99"));
        assert!(version("1.2.10") > version("1.2.9"));
        assert_eq!(version("v1.2.3"), version("1.2.3"));
        assert_eq!(version("1.2.3+build.5"), version("1.2.3"));
    }

    #[test]
    fn prerelease_sorts_before_its_release() {
        assert!(version("1.0.0-rc.1") < version("1.0.0"));
        assert!(version("1.0.0-rc.1") > version("0.9.0"));
    }

    #[test]
    fn malformed_versions_are_rejected() {
        for text in [
            "", "v", "1.2", "1.2.3.4", "1.x.3", "1..3", "+1.2.3", "latest",
        ] {
            assert_eq!(Version::parse(text), None, "{text}");
        }
    }

    #[test]
    fn only_a_higher_release_counts_as_newer() {
        assert_eq!(newer("v0.2.0", "0.1.0"), Some(true));
        assert_eq!(newer("v0.1.0", "0.1.0"), Some(false));
        assert_eq!(newer("v0.1.0", "0.2.0"), Some(false));
        assert_eq!(newer("nightly", "0.1.0"), None);
    }

    #[test]
    fn asset_names_match_the_release_workflow() {
        assert_eq!(asset("linux", "x86_64"), "rbook-linux-x86_64");
        assert_eq!(asset("linux", "aarch64"), "rbook-linux-aarch64");
        assert_eq!(asset("macos", "aarch64"), "rbook-macos-aarch64");
    }

    #[test]
    fn checksum_is_found_by_exact_asset_name() {
        let a = "a".repeat(64);
        let b = "B".repeat(64);
        let sums =
            format!("{a}  rbook-linux-x86_64.sig\n{b} *rbook-linux-x86_64\r\n{a}  rbook-macos\n");
        assert_eq!(checksum(&sums, "rbook-linux-x86_64"), Some(b.as_str()));
        assert_eq!(checksum(&sums, "rbook-macos"), Some(a.as_str()));
        assert_eq!(checksum(&sums, "rbook-linux-aarch64"), None);
    }

    #[test]
    fn checksum_lines_without_a_sha256_are_skipped() {
        let short = "a".repeat(63);
        let sums = format!("{short}  rbook-linux-x86_64\nnot-a-hash  rbook-linux-x86_64\n\n");
        assert_eq!(checksum(&sums, "rbook-linux-x86_64"), None);
    }

    #[test]
    fn sha256_is_lowercase_hex() {
        assert_eq!(
            sha256(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn reply_splits_body_from_the_status_trailer() {
        let reply = parse_reply(b"line one\nline two\n200 ".to_vec()).expect("reply");
        assert_eq!(reply.status, 200);
        assert_eq!(reply.redirect, "");
        assert_eq!(reply.body, b"line one\nline two");
        assert!(parse_reply(b"no trailer".to_vec()).is_none());
        assert!(parse_reply(Vec::new()).is_none());
    }

    #[test]
    fn cached_check_reports_only_a_newer_release() {
        let cached =
            |tag: &str| format!("\n302 https://example.com/releases/tag/{tag}").into_bytes();
        assert_eq!(
            available(cached("v0.2.0"), "0.1.0").as_deref(),
            Some("0.2.0")
        );
        assert_eq!(available(cached("v0.1.0"), "0.1.0"), None);
        assert_eq!(available(cached("v0.1.0"), "0.3.0"), None);
        assert_eq!(
            available(b"\n302 https://example.com/releases".to_vec(), "0.1.0"),
            None
        );
        assert_eq!(available(Vec::new(), "0.1.0"), None);
    }

    #[test]
    fn check_is_due_once_a_day() {
        let now = SystemTime::UNIX_EPOCH + 1000 * HOUR;
        assert!(due(now, None));
        assert!(!due(now, Some(now)));
        assert!(!due(now, Some(now - 23 * HOUR)));
        assert!(due(now, Some(now - 24 * HOUR)));
        assert!(due(now, Some(now + HOUR)));
    }

    #[test]
    fn cache_file_prefers_xdg_then_the_platform_default() {
        let home = || Some(OsString::from("/home/user"));
        assert_eq!(
            cache_file(Some("/tmp/cache".into()), home(), "linux"),
            Some(PathBuf::from("/tmp/cache/rbook/latest"))
        );
        assert_eq!(
            cache_file(Some("relative".into()), home(), "linux"),
            Some(PathBuf::from("/home/user/.cache/rbook/latest"))
        );
        assert_eq!(
            cache_file(None, home(), "macos"),
            Some(PathBuf::from("/home/user/Library/Caches/rbook/latest"))
        );
        assert_eq!(cache_file(None, None, "linux"), None);
    }
}
