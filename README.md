# rbook

A terminal (TUI/CLI) alternative to Obsidian for reading Markdown notes remotely, over SSH or from your phone. Point it at a folder to open your notes and all subfolders, with a file list, links and wikilinks between notes, and search. It's read-only and doesn't edit files.

It also supports terminals that speak the Tern Surface Protocol (TSP).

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

```sh
rbook
rbook ~/notes
rbook ~/notes index.md
rbook tui ~/notes
```

Run `rbook` to open the current folder, or `rbook DIR [NOTE]` to open a folder, starting at `NOTE` if you pass one. It opens an interactive terminal interface in any terminal. In a TSP terminal, it opens the native view instead; run `rbook tui` to get the terminal interface there.

Keys in the terminal interface:

| Key | Action |
|-----|--------|
| Arrows, `j`/`k` | Move |
| `PageUp`/`PageDown`, `g`/`G` | Scroll |
| `Enter` | Open, or follow the picked link |
| `h`, `Backspace` | Go back |
| `l`, `L` | Pick the next or previous link in the note |
| `v` | Show the graph of linked notes (arrows move, `Tab` switches between this note and all notes) |
| `+`, `-`, `0` | Zoom the graph in or out, or fit it all again |
| `/` | Search file names |
| `?` | Search inside notes (words, with fuzzy matching) |
| `Tab` | Switch between the two searches while typing |
| `Esc` | Clear the search |
| `b` | Hide or show the file list |
| `q` | Quit |

The mouse works too (click a file, a link or a note in the graph to open it, wheel to scroll). In the graph, the wheel zooms at the pointer and dragging moves the map.

When you pipe or redirect output, `rbook` prints the note paths, or the note itself, as plain text: `rbook ~/notes | grep todo`, `rbook ~/notes index.md > copy.md`.

## Update

```sh
rbook update
```

At most once a day, `rbook` checks for a new release and tells you when one is out. Set `RBOOK_NO_UPDATE_CHECK=1` to turn that off.
