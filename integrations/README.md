# File-manager integrations

These are optional front-ends for `fcopy`; make sure `fcopy` is on `PATH`
(for example after `fcopy --install`).

## Dolphin (KDE Plasma)

Copy the `.desktop` service menus:

```sh
install -Dm644 integrations/dolphin/*.desktop -t ~/.local/share/kio/servicemenus/
```

On Plasma 5 the directory is `~/.local/share/kservices5/ServiceMenus/`.
Restart Dolphin (or `kbuildsycoca6` / `kbuildsycoca5`) and right-click files
or folders:

- **Copy with fcopy** / **Cut with fcopy** — put the selection on the clipboard.
- **Paste with fcopy here** — paste into the folder containing the selection.
- **Paste with fcopy into this folder** — right-click a folder and paste into it.

## Nautilus (GNOME Files)

Install the scripts and make them executable:

```sh
install -Dm755 integrations/nautilus/fcopy-copy integrations/nautilus/fcopy-cut integrations/nautilus/fcopy-paste -t ~/.local/share/nautilus/scripts/
```

Select files and use **Scripts → fcopy-copy** / **fcopy-cut**. To paste, open
the destination folder and use **Scripts → fcopy-paste**.

## Thunar (Xfce)

Thunar stores custom actions in `~/.config/Thunar/uca.xml`. Either open
**Edit → Configure Custom Actions** and recreate the four actions from
`integrations/thunar/uca-snippet.xml`, or merge the `<action>` entries into an
existing `uca.xml` (do not overwrite the file if it already has actions).

The available placeholders used are `%F` (all selected files), `%f` (first
selected file/folder) and `%d` (directory containing the selection).

## Notes

- These integrations call `fcopy` directly, so they use the same conflict
  policy, config file and backend as the CLI.
- For a different policy, append e.g. `--on-conflict backup` to the `Exec=`
  lines / commands, or set `on_conflict` in `~/.config/fcopy/config.toml`.
