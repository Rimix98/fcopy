# fcopy

Copy files to the clipboard as real files, ready to paste in a file manager
(Dolphin, Nautilus, Thunar, Nemo, Finder, Explorer, …).

`fcopy` is a Rust rewrite of the original Python `fcopy` script. The default
`copy` / `-t` / `-l` / `-p` / `--install` / `--uninstall` / `-i` behavior,
output text and exit codes are kept compatible; all newer features are opt-in.

## Features

- Put files and folders on the clipboard as `text/uri-list` references.
- List (`-l`), paste (`-p [DEST]`), and inspect (`-i`, `--json`) the clipboard.
- Copy absolute paths as plain text (`-t`), including paths piped on stdin.
- Cut/move files (`--cut` / `--move`) using GNOME/KDE clipboard formats.
- Edit the clipboard file list (`--append`, `--remove`, `--clear`).
- Conflict policies (`rename`, `skip`, `overwrite`, `backup`, `newer`),
  `--force`, custom backup suffix, `--dry-run`.
- Paste layouts: `--name`, `--flatten`, `--keep-paths`, `--progress`.
- Primary selection (`--primary`) on Wayland/X11, `xsel` fallback.
- Atomic file replacement, rollback on failure, reflink / sparse-file aware
  copies, hardlink, permission, timestamp, ownership and xattr preservation.
- Byte-safe paths (non-UTF-8 names, newlines and other odd characters).
- Config file (`~/.config/fcopy/config.toml`) and `FCOPY_*` env overrides.
- Shell completions (`--completions bash|zsh|fish`) and a man page (`--man`).
- Optional file-manager integrations for Dolphin, Nautilus and Thunar.

## Build and install

```sh
cargo build --release
# binary: target/release/fcopy

# or install with Cargo
cargo install --path . --locked

# or from git
cargo install --git https://github.com/Rimix98/fcopy --locked

# fully static musl build (Linux)
rustup target add x86_64-unknown-linux-musl
cargo build --release --locked --target x86_64-unknown-linux-musl
```

After building, `fcopy --install` links (or copies, on Windows when symlinks
are unavailable) the executable into the install directory and adds it to
`PATH` in the appropriate shell rc file. It prefers `$FCOPY_INSTALL_DIR`,
config `install.bin_dir`, `$XDG_BIN_HOME`, then `~/.local/bin`.

### Packaging templates

Ready-to-adapt packaging files live in this repository:

- `packaging/PKGBUILD` — AUR/Arch package (builds and installs the binary,
  completions and man page).
- `flake.nix` — Nix flake (`nix build .`, `nix run .`, `nix profile install .`).
- `packaging/fcopy.rb` — Homebrew formula template.

Packaging metadata (homepage, repository and license) already points at
`https://github.com/Rimix98/fcopy` and `GPL-3.0-or-later`. Update the release
archive checksum (and the AUR maintainer contact) before publishing. The binary
can also be copied anywhere and invoked directly; it has no runtime dependencies
other than the platform clipboard tools.

## Usage

```text
fcopy FILE...        put files/folders on the clipboard (text/uri-list)
fcopy -t FILE...     copy the absolute paths as plain text instead
fcopy -l             list the files currently on the clipboard
fcopy -p [DEST]      paste clipboard files into DEST (default: .)
fcopy --install      link fcopy into ~/.local/bin and put it on PATH
fcopy --uninstall    undo --install
fcopy -i             show backend, install state and clipboard contents
```

Run `fcopy --help` for the full option list.

### Copying and pasting

- Existing files are renamed (`name (1).txt`, …) by default.
- `fcopy -p DEST --force` overwrites existing files and merges into folders.
- Pasting a file into the folder it already lives in is skipped with `--force`.
- Options and `DEST` may appear in any order: `fcopy -p --dry-run DEST`,
  `fcopy -p DEST --force`, etc.

Conflict policies for `--paste`:

| Policy                  | Behavior |
| ----------------------- | -------- |
| `rename` (default)      | Copy under a free `name (N)` name |
| `skip`                  | Leave existing targets untouched |
| `overwrite`             | Replace files; merge folders (`--force` is an alias) |
| `backup`                | Rename the existing target to `<name><suffix>` first (default suffix `~`; see `--backup-suffix`) |
| `newer`                 | Replace only when the source mtime is newer; merge folders entry by entry |

`--dry-run` prints what would be copied, skipped, backed up or deleted without
touching files or the clipboard. `--progress` reports copy progress on stderr.

Paste layouts:

- `--name NAME` — paste a single clipboard item under `NAME`.
- `--flatten` — copy files from pasted folders directly into `DEST`.
- `--keep-paths` — recreate paths relative to the common parent of the pasted
  items under `DEST`.

### Cut / move

```sh
fcopy --cut report.pdf folder/     # or: fcopy --move ...
fcopy -p ~/Documents               # copies, then deletes sources
```

Cut lists use `x-special/gnome-copied-files` on Wayland/X11 (understood by
Dolphin, Nautilus, Thunar, Nemo) and the Win32 preferred drop effect on
Windows. On macOS a temporary cut marker file accompanies the clipboard. When a
cut paste succeeds, moved sources are deleted and removed from the clipboard.
Folders that were only partially moved (for example entries skipped by
`--on-conflict newer`) are intentionally left in place.

### Editing the clipboard file list

```sh
fcopy --append extra.pdf       # add to the existing clipboard file list
fcopy --remove old.pdf         # remove an entry from the list
fcopy --clear                  # empty the clipboard
```

`--remove` and `--clear` also accept `--dry-run`; with `--null` they print
NUL-terminated machine-readable output. `--append` accepts `--stdin`/`--null`
for reading additional paths from stdin.

### Text, stdin and NUL delimiters

- `fcopy -t FILE...` copies absolute paths as plain text.
- With no FILE arguments, `-t` (or `--stdin`) reads paths from stdin, one per
  line; combine with `-0`/`--null` for NUL-separated input.

```sh
find . -name '*.png' -print0 | fcopy -t --stdin --null
fcopy -l -0                    # NUL-terminated list output
```

### Primary selection

`--primary` uses the PRIMARY selection instead of the clipboard on Wayland
(`wl-copy --primary`) and X11 (`xclip -selection primary` / `xsel --primary`).
It can be made the default with `primary = true` in the config file or
`FCOPY_PRIMARY=1`.

### Shell completions and man page

```sh
fcopy --completions bash > ~/.local/share/bash-completion/completions/fcopy
fcopy --completions zsh  > ~/.zsh/completions/_fcopy
fcopy --completions fish > ~/.config/fish/completions/fcopy.fish
fcopy --man > fcopy.1
```

## Configuration

Configuration is read from `$XDG_CONFIG_HOME/fcopy/config.toml` (default
`~/.config/fcopy/config.toml`):

```toml
backend = "auto"          # auto, wayland, x11, xclip, xsel, macos, windows
on_conflict = "rename"    # rename, skip, overwrite, backup, newer
backup_suffix = "~"
primary = false

[install]
bin_dir = "~/.local/bin"
```

Environment variables override the config file:

| Variable              | Purpose |
| --------------------- | ------- |
| `FCOPY_BACKEND`       | Backend override (`wayland`, `x11`, `xclip`, `xsel`, `macos`, `windows`, `auto`/`none`) |
| `FCOPY_ON_CONFLICT`   | Default conflict policy |
| `FCOPY_BACKUP_SUFFIX` | Suffix for the `backup` policy |
| `FCOPY_PRIMARY`       | `1`/`true` to default to the primary selection |
| `FCOPY_INSTALL_DIR`   | Directory used by `--install`/`--uninstall` |
| `FCOPY_CONFIG`        | Alternative config file path (empty disables config loading) |

## Clipboard backends

| Session       | Tools                     |
| ------------- | ------------------------- |
| Wayland       | `wl-copy` / `wl-paste`    |
| X11           | `xclip` (fallback `xsel`) |
| macOS         | `osascript`               |
| Windows       | Win32 clipboard API       |

Automatic selection follows the original script: Windows first, then
`osascript` on macOS, then Wayland (`WAYLAND_DISPLAY` + `wl-clipboard`), then
X11 (`DISPLAY` + `xclip` or `xsel`). `-i` reports the active backend and
`-i --json` prints the same information as JSON.

## File-manager integrations

Optional Dolphin service menus, Nautilus scripts and a Thunar custom-action
snippet are in `integrations/` with installation notes in
[`integrations/README.md`](integrations/README.md).

## Reliability notes

- Regular files are written to a temporary file in the destination directory
  and atomically renamed into place.
- Failed multi-file pastes roll back newly created targets and restore backups
  moved aside by the `backup` policy.
- On Linux/macOS reflink (`FICLONE`/`clonefile`) is attempted first; Linux also
  uses `copy_file_range` and `SEEK_DATA`/`SEEK_HOLE` to preserve sparse files.
- Permissions, timestamps, ownership (when permitted), Linux/macOS xattrs and
  hardlinks inside copied trees are preserved; symlinks are copied as symlinks
  (including broken ones).
- Destination-inside-source checks resolve symlinks in existing path prefixes
  so pasting a folder into itself through a symlink is rejected.
- Paths are handled as bytes on Unix, so invalid UTF-8 and newlines survive
  clipboard round-trips via percent-encoded `file://` URIs.

## Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --locked
```

The Unix integration tests in `tests/cli.rs` use fake `wl-copy`, `wl-paste`,
`xclip` and `xsel` scripts and per-test `FCOPY_*`/XDG environment overrides, so
they never touch the real clipboard. `tests/smoke.rs` runs cross-platform tests
of `--version`, `--help`, completions and the man page. Unit tests include
property-style URI round-trips over arbitrary bytes, collision naming, config
parsing, and cross-platform copy/policy engine tests. CI runs formatting,
clippy, and tests on Linux, macOS and Windows, plus cross-target checks for
musl, Windows and macOS.

Source layout:

- `src/main.rs` — CLI parsing, help, dispatch
- `src/commands.rs` — copy/list/paste/info/edit commands
- `src/config.rs` — `config.toml` parser and env overrides
- `src/extras.rs` — shell completions and man page
- `src/paths.rs` — `~` expansion, lexical paths, `file://` URIs, collision names
- `src/fsops.rs` — atomic copying, conflict policies, rollback, metadata
- `src/clipboard.rs` — Wayland/X11/xsel/macOS/Windows clipboard backends
- `src/install.rs` — `--install` / `--uninstall` shell integration
- `src/util.rs` — output helpers, PATH lookup, stdin path parsing

## License

Copyright (C) 2026 rimix.

This project is free software: you can redistribute it and/or modify it under
the terms of the GNU General Public License as published by the Free Software
Foundation, either version 3 of the License, or (at your option) any later
version. SPDX identifier: `GPL-3.0-or-later`.

It is distributed in the hope that it will be useful, but WITHOUT ANY WARRANTY;
without even the implied warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR
PURPOSE. See [LICENSE](LICENSE) for the full GNU General Public License v3.0 text.
