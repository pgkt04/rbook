# rbook

A lightweight, Obsidian-style reader for your Markdown notes, made for the terminal. Run it where your notes live and read them from anywhere, over SSH or from your phone.

Point it at a folder and get a file list across all subfolders, links and wikilinks between notes, and search.

The interactive view needs a terminal that supports the Tern Surface Protocol, such as Tern, where it also works by touch. Other terminals get plain text: the list of notes, or a single note.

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
