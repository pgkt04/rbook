# rbook

A Markdown vault reader built on `tern-sdk`. It opens a folder of notes and subfolders with a file list, links between notes, and search. In a terminal that speaks the Tern Surface Protocol (such as Tern), it draws as a native touch app. Anywhere else it prints plain text.

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/pgkt04/rbook/main/install.sh | sh
```

This installs the latest Linux (`x86_64`, `aarch64`) or Apple Silicon macOS binary to `~/.local/bin`. Set `RBOOK_INSTALL_DIR` to put it somewhere else.

For other platforms (including Intel Macs), build from source:

```sh
cargo install --git https://github.com/pgkt04/rbook
```

## Use

Run `rbook` for the current directory, `rbook DIR [NOTE]` for a vault or specific note, or `rbook --plain` for plain text output:

```sh
rbook
rbook ~/notes
rbook ~/notes index.md
rbook --plain ~/notes
```

## Update

```sh
rbook update
```

At most once a day, `rbook` checks for a new release and tells you when one is out. Set `RBOOK_NO_UPDATE_CHECK=1` to turn that off.
