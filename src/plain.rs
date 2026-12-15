use std::io::{self, Write};

use crate::vault::Vault;

pub fn run(out: &mut impl Write, vault: &Vault, note: Option<&str>) -> io::Result<()> {
    let mut out = io::BufWriter::new(out);
    match note {
        None => list(&mut out, vault)?,
        Some(path) => show(&mut out, &vault.read(path)?)?,
    }
    out.flush()
}

fn list(out: &mut impl Write, vault: &Vault) -> io::Result<()> {
    for path in vault.notes() {
        writeln!(out, "{path}")?;
    }
    Ok(())
}

fn show(out: &mut impl Write, text: &str) -> io::Result<()> {
    out.write_all(text.as_bytes())?;
    if !text.ends_with('\n') {
        out.write_all(b"\n")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn vault() -> Vault {
        Vault::from_paths(
            PathBuf::from("/nonexistent-rbook-root"),
            vec!["b.md", "a/x.md"],
        )
    }

    #[test]
    fn lists_every_note_path() {
        let v = vault();
        let mut out = Vec::new();
        run(&mut out, &v, None).expect("list");
        let expected: String = v.notes().iter().map(|p| format!("{p}\n")).collect();
        assert_eq!(String::from_utf8(out).expect("utf8"), expected);
    }

    #[test]
    fn read_error_is_returned() {
        let mut out = Vec::new();
        assert!(run(&mut out, &vault(), Some("a/x.md")).is_err());
        assert!(out.is_empty());
    }

    #[test]
    fn shown_text_ends_with_newline() {
        let mut out = Vec::new();
        show(&mut out, "# hi").expect("show");
        assert_eq!(out, b"# hi\n");
    }
}
