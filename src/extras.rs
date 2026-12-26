// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 rimix

//! Generated shell completions and manual page for `fcopy`.

pub fn completions(shell: &str) -> Option<&'static str> {
    match shell {
        "bash" => Some(BASH),
        "zsh" => Some(ZSH),
        "fish" => Some(FISH),
        _ => None,
    }
}

const BASH: &str = r#"# bash completion for fcopy
_fcopy() {
    local cur prev opts
    COMPREPLY=()
    cur="${COMP_WORDS[COMP_CWORD]}"
    prev="${COMP_WORDS[COMP_CWORD-1]}"
    opts="-h --help -t --text -l --list -p --paste --install --uninstall -i --info -f --force -V --version -0 --null --json --completions --man --primary --cut --move --append --remove --clear --on-conflict --backup-suffix --dry-run --name --flatten --keep-paths --progress --stdin"

    case "$prev" in
        --completions)
            COMPREPLY=( $(compgen -W "bash zsh fish" -- "$cur") )
            return 0
            ;;
        --on-conflict)
            COMPREPLY=( $(compgen -W "rename skip overwrite backup newer" -- "$cur") )
            return 0
            ;;
        --name|--backup-suffix)
            return 0
            ;;
        -p|--paste)
            COMPREPLY=( $(compgen -d -- "$cur") )
            return 0
            ;;
    esac

    if [[ "$cur" == -* ]]; then
        COMPREPLY=( $(compgen -W "$opts" -- "$cur") )
        return 0
    fi

    case " ${COMP_WORDS[*]} " in
        *" -p "*|*" --paste "*|*" --name "*|*" --backup-suffix "*|*" --on-conflict "*) ;;
        *) COMPREPLY=( $(compgen -f -- "$cur") ) ;;
    esac
    return 0
}
complete -F _fcopy fcopy
"#;

const ZSH: &str = r#"#compdef fcopy

_fcopy() {
  local -a policies shells
  policies=(rename skip overwrite backup newer)
  shells=(bash zsh fish)

  _arguments -s -S \
    '(-h --help)'{-h,--help}'[show help]' \
    '(-t --text)'{-t,--text}'[copy absolute paths as plain text]' \
    '(-l --list)'{-l,--list}'[list files on the clipboard]' \
    '(-p --paste)'{-p,--paste}'[paste clipboard files into DEST]:DEST:_files -/' \
    '--install[link fcopy into ~/.local/bin and update PATH]' \
    '--uninstall[undo --install]' \
    '(-i --info)'{-i,--info}'[show backend, install state and clipboard contents]' \
    '(-f --force)'{-f,--force}'[with --paste: overwrite existing files]' \
    '(-V --version)'{-V,--version}'[show version]' \
    '(-0 --null)'{-0,--null}'[use NUL delimiters for -l and stdin]' \
    '--json[machine-readable --info output]' \
    '--completions[print shell completions]:SHELL:($shells)' \
    '--man[print the manual page]' \
    '--primary[use the primary selection]' \
    '--cut[cut files instead of copying]' \
    '--move[alias for --cut]' \
    '--append[append files to the clipboard list]' \
    '--remove[remove files from the clipboard list]' \
    '--clear[empty the clipboard]' \
    '--on-conflict[conflict policy]:POLICY:($policies)' \
    '--backup-suffix[suffix for backup conflict policy]:SUFFIX:' \
    '--dry-run[show what would happen without changing files]' \
    '--name[paste a single item under this name]:NAME:' \
    '--flatten[flatten pasted folders into DEST]' \
    '--keep-paths[preserve source directory hierarchy]' \
    '--progress[report progress for large folders]' \
    '--stdin[read paths from stdin]' \
    '*:FILE:_files'
}

_fcopy "$@"
"#;

const FISH: &str = r#"# fish completion for fcopy
complete -c fcopy -s h -l help -d 'show help'
complete -c fcopy -s t -l text -d 'copy absolute paths as plain text'
complete -c fcopy -s l -l list -d 'list files on the clipboard'
complete -c fcopy -s p -l paste -r -F -d 'paste clipboard files into a directory'
complete -c fcopy -l install -d 'link fcopy into ~/.local/bin and update PATH'
complete -c fcopy -l uninstall -d 'undo --install'
complete -c fcopy -s i -l info -d 'show backend, install state and clipboard contents'
complete -c fcopy -s f -l force -d 'with --paste: overwrite existing files'
complete -c fcopy -s V -l version -d 'show version'
complete -c fcopy -s 0 -l null -d 'use NUL delimiters for -l and stdin'
complete -c fcopy -l json -d 'machine-readable --info output'
complete -c fcopy -l completions -xa 'bash zsh fish' -d 'print shell completions'
complete -c fcopy -l man -d 'print the manual page'
complete -c fcopy -l primary -d 'use the primary selection'
complete -c fcopy -l cut -d 'cut files instead of copying'
complete -c fcopy -l move -d 'alias for --cut'
complete -c fcopy -l append -d 'append files to the clipboard list'
complete -c fcopy -l remove -d 'remove files from the clipboard list'
complete -c fcopy -l clear -d 'empty the clipboard'
complete -c fcopy -l on-conflict -xa 'rename skip overwrite backup newer' -d 'conflict policy'
complete -c fcopy -l backup-suffix -r -d 'suffix for backup conflict policy'
complete -c fcopy -l dry-run -d 'show what would happen without changing files'
complete -c fcopy -l name -r -d 'paste a single item under this name'
complete -c fcopy -l flatten -d 'flatten pasted folders into DEST'
complete -c fcopy -l keep-paths -d 'preserve source directory hierarchy'
complete -c fcopy -l progress -d 'report progress for large folders'
complete -c fcopy -l stdin -d 'read paths from stdin'
complete -c fcopy -F
"#;

const MAN: &str = r#".TH FCOPY 1 "December 2026" "fcopy 1.0.0" "User Commands"
.SH NAME
fcopy \- copy files to the clipboard as real files
.SH SYNOPSIS
.B fcopy
[\-h] [\-t] [\-l | \-p [DEST] | \-\-install | \-\-uninstall | \-i]
[\-f] [\-V] [FILE ...]
.SH DESCRIPTION
.B fcopy
puts files and folders on the clipboard as real file references
(RFC 2483 \fItext/uri-list\fR), so they can be pasted in a file manager
with Ctrl+V. It also lists, edits and pastes clipboard file lists.
.PP
On Wayland it uses \fBwl-copy\fR and \fBwl-paste\fR (wl-clipboard). On X11
it uses \fBxclip\fR, falling back to \fBxsel\fR. On macOS it uses
\fBosascript\fR and on Windows the Win32 clipboard API.
.SH OPTIONS
.TP
.BR \-h ", " \-\-help
Show help and exit.
.TP
.BR \-t ", " \-\-text
Copy absolute paths as plain text instead of file references. With no FILE
arguments, paths are read from stdin when stdin is not a terminal.
.TP
.BR \-l ", " \-\-list
List the files currently on the clipboard. Missing entries are marked
\fB(missing)\fR.
.TP
.BR \-p ", " \-\-paste " [" DEST ]
Paste the clipboard's files into DEST (default: current directory). With no
conflict policy, existing files are renamed like
\fIname (1).txt\fR. A source already in the destination is skipped.
.TP
.B \-\-install
Link (or copy, on Windows without symlink privileges) fcopy into
\fI~/.local/bin\fR (or \fB$XDG_BIN_HOME\fR) and add it to PATH in the
appropriate shell rc file.
.TP
.B \-\-uninstall
Remove the installed link and any fcopy PATH blocks.
.TP
.BR \-i ", " \-\-info
Show version, executable path, clipboard backend, install state, PATH
resolution and clipboard contents.
.TP
.BR \-f ", " \-\-force
With \-\-paste: overwrite existing files and merge into folders. Equivalent
to \fB\-\-on\-conflict=overwrite\fR.
.TP
.BR \-0 ", " \-\-null
Use NUL delimiters for \fB\-l\fR output and newline-delimited stdin input.
.TP
.B \-\-json
With \-\-info: print machine-readable JSON.
.TP
.BR \-\-completions " " SHELL
Print shell completions for \fBbash\fR, \fBzsh\fR or \fBfish\fR.
.TP
.B \-\-man
Print this manual page in roff format.
.TP
.B \-\-primary
Use the primary selection instead of the clipboard (Wayland and X11).
.TP
.BR \-\-cut ", " \-\-move
Cut files instead of copying. The clipboard uses the
\fIx\-special/gnome\-copied\-files\fR format (or Win32 drop effect) and
successfully pasted sources are removed.
.TP
.B \-\-append
Append FILE arguments to the existing clipboard file list.
.TP
.B \-\-remove
Remove FILE arguments from the clipboard file list and exit.
.TP
.B \-\-clear
Empty the clipboard and exit.
.TP
.BR \-\-on\-conflict " " POLICY
Set the paste conflict policy: \fBrename\fR (default), \fBskip\fR,
\fBoverwrite\fR, \fBbackup\fR or \fBnewer\fR.
.TP
.BR \-\-backup\-suffix " " SUFFIX
Suffix for backups with \fB\-\-on\-conflict=backup\fR (default: \fB~\fR).
.TP
.B \-\-dry\-run
Show what would be copied, skipped, backed up, overwritten or deleted without
modifying files or the clipboard.
.TP
.BR \-\-name " " NAME
With \-\-paste: paste a single clipboard item under NAME.
.TP
.B \-\-flatten
With \-\-paste: copy files from folders directly into DEST, dropping the
folder structure.
.TP
.B \-\-keep\-paths
With \-\-paste: recreate the paths of the pasted items relative to their
common parent directory under DEST.
.TP
.B \-\-progress
Print each copied path to stderr while pasting large folders.
.TP
.B \-\-stdin
Read paths from stdin (NUL-separated with \-\-null).
.TP
.BR \-V ", " \-\-version
Show the version and exit.
.SH CONFIGURATION
Configuration is read from
\fI$XDG_CONFIG_HOME/fcopy/config.toml\fR (default
\fI~/.config/fcopy/config.toml\fR). Recognized keys:
\fBbackend\fR (\fBauto\fR, \fBwayland\fR, \fBx11\fR, \fBmacos\fR,
\fBwindows\fR), \fBon_conflict\fR, \fBbackup_suffix\fR, \fBprimary\fR and
\fBinstall.bin_dir\fR. Environment overrides:
\fBFCOPY_BACKEND\fR, \fBFCOPY_ON_CONFLICT\fR, \fBFCOPY_BACKUP_SUFFIX\fR,
\fBFCOPY_PRIMARY\fR, \fBFCOPY_INSTALL_DIR\fR and \fBFCOPY_CONFIG\fR.
.SH EXAMPLES
.TP
.B fcopy report.pdf photo.png
Copy files (Ctrl+V in Dolphin, Nautilus or Thunar).
.TP
.B fcopy -t report.pdf
Copy the absolute path as plain text.
.TP
.B fcopy -l
List the files on the clipboard.
.TP
.B fcopy -p ~/Downloads
Paste clipboard files into ~/Downloads.
.TP
.B find . -name '*.png' -print0 | fcopy -t --stdin --null
Copy paths read from stdin as plain text.
.TP
.B fcopy -p ~/Downloads --on-conflict backup --dry-run
Preview a paste with backups enabled.
.SH EXIT STATUS
0 on success, 1 on runtime errors, 2 on command-line usage errors.
.SH SEE ALSO
.BR wl-copy (1),
.BR wl-paste (1),
.BR xclip (1),
.BR xsel (1)
"#;

pub fn man_page() -> &'static str {
    MAN
}
