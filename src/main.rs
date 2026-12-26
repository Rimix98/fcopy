// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 rimix

#[macro_use]
mod util;

mod clipboard;
mod commands;
mod config;
mod extras;
mod fsops;
mod install;
mod paths;

use std::env;
use std::ffi::{OsStr, OsString};

use clipboard::Selection;
use fsops::ConflictPolicy;
use util::{Error, Result};

const APP: &str = "fcopy";
const VERSION: &str = env!("CARGO_PKG_VERSION");

const USAGE: &str = "\
usage: fcopy [-h] [-t] [-l | -p [DEST] | --install | --uninstall | -i] [-f]
             [-V]
             [FILE ...]";

const HELP: &str = r#"usage: fcopy [-h] [-t] [-l | -p [DEST] | --install | --uninstall | -i] [-f]
             [-V]
             [FILE ...]

Copy files to the clipboard as real files, so you can paste them in your file manager.

positional arguments:
  FILE                file(s) or folder(s) to put on the clipboard

options:
  -h, --help          show this help message and exit
  -t, --text          copy absolute paths as plain text instead of files
  -l, --list          list the files currently on the clipboard
  -p, --paste [DEST]  paste the clipboard's files into DEST (default: current
                      directory)
  --install           link fcopy into ~/.local/bin and make sure it is on PATH
  --uninstall         undo --install
  -i, --info          show clipboard backend, install state and clipboard
                      contents
  -f, --force         with --paste: overwrite existing files instead of
                      renaming
  -V, --version       show program's version number and exit
  -0, --null          NUL-delimit -l output and stdin paths
  --json              with -i: print machine-readable JSON
  --completions SHELL print shell completions (bash, zsh, fish)
  --man               print the manual page
  --primary           use the primary selection (Wayland/X11)
  --cut, --move       cut files instead of copying; paste moves them
  --append            append FILEs to the clipboard's file list
  --remove            remove FILEs from the clipboard's file list
  --clear             empty the clipboard
  --on-conflict POLICY
                      with --paste: rename (default), skip, overwrite, backup
                      or newer
  --backup-suffix S   suffix for --on-conflict=backup (default: ~)
  --dry-run           show what would happen without changing files/clipboard
  --name NAME         with --paste: paste a single item under NAME
  --flatten           with --paste: put files from folders directly in DEST
  --keep-paths        with --paste: recreate source hierarchy under DEST
  --progress          print copied paths on stderr for large folders
  --stdin             read paths from stdin (NUL-delimited with --null)

examples:
  fcopy report.pdf photo.png     copy files (Ctrl+V in Dolphin/Nautilus/Thunar)
  fcopy -t report.pdf            copy the absolute path as plain text
  fcopy -l                       list the files on the clipboard
  fcopy -p ~/Downloads           paste clipboard files into ~/Downloads
  fcopy --install                add fcopy to PATH (~/.local/bin + shell rc)"#;

// ---------------------------------------------------------------------------
// CLI parsing
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Args {
    files: Vec<OsString>,
    text: bool,
    list: bool,
    paste: Option<OsString>,
    install: bool,
    uninstall: bool,
    info: bool,
    force: bool,
    null: bool,
    json: bool,
    primary: bool,
    cut: bool,
    append: bool,
    remove: bool,
    clear: bool,
    on_conflict: Option<ConflictPolicy>,
    backup_suffix: Option<String>,
    dry_run: bool,
    name: Option<OsString>,
    flatten: bool,
    keep_paths: bool,
    progress: bool,
    stdin: bool,
}

enum Parsed {
    Run(Args),
    Help,
    Version,
    Completions(String),
    Man,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    List,
    Paste,
    Install,
    Uninstall,
    Info,
    Append,
    Remove,
    Clear,
}

impl Group {
    fn display(self) -> &'static str {
        match self {
            Group::List => "-l/--list",
            Group::Paste => "-p/--paste",
            Group::Install => "--install",
            Group::Uninstall => "--uninstall",
            Group::Info => "-i/--info",
            Group::Append => "--append",
            Group::Remove => "--remove",
            Group::Clear => "--clear",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LongOpt {
    Help,
    Text,
    List,
    Paste,
    Install,
    Uninstall,
    Info,
    Force,
    Version,
    Null,
    Json,
    Completions,
    Man,
    Primary,
    Cut,
    Append,
    Remove,
    Clear,
    OnConflict,
    BackupSuffix,
    DryRun,
    Name,
    Flatten,
    KeepPaths,
    Progress,
    Stdin,
}

const LONG_OPTS: [(&str, LongOpt); 27] = [
    ("help", LongOpt::Help),
    ("text", LongOpt::Text),
    ("list", LongOpt::List),
    ("paste", LongOpt::Paste),
    ("install", LongOpt::Install),
    ("uninstall", LongOpt::Uninstall),
    ("info", LongOpt::Info),
    ("force", LongOpt::Force),
    ("version", LongOpt::Version),
    ("null", LongOpt::Null),
    ("json", LongOpt::Json),
    ("completions", LongOpt::Completions),
    ("man", LongOpt::Man),
    ("primary", LongOpt::Primary),
    ("cut", LongOpt::Cut),
    ("move", LongOpt::Cut),
    ("append", LongOpt::Append),
    ("remove", LongOpt::Remove),
    ("clear", LongOpt::Clear),
    ("on-conflict", LongOpt::OnConflict),
    ("backup-suffix", LongOpt::BackupSuffix),
    ("dry-run", LongOpt::DryRun),
    ("name", LongOpt::Name),
    ("flatten", LongOpt::Flatten),
    ("keep-paths", LongOpt::KeepPaths),
    ("progress", LongOpt::Progress),
    ("stdin", LongOpt::Stdin),
];

impl LongOpt {
    fn display(self) -> &'static str {
        match self {
            LongOpt::Help => "-h/--help",
            LongOpt::Text => "-t/--text",
            LongOpt::List => "-l/--list",
            LongOpt::Paste => "-p/--paste",
            LongOpt::Install => "--install",
            LongOpt::Uninstall => "--uninstall",
            LongOpt::Info => "-i/--info",
            LongOpt::Force => "-f/--force",
            LongOpt::Version => "-V/--version",
            LongOpt::Null => "-0/--null",
            LongOpt::Json => "--json",
            LongOpt::Completions => "--completions",
            LongOpt::Man => "--man",
            LongOpt::Primary => "--primary",
            LongOpt::Cut => "--cut/--move",
            LongOpt::Append => "--append",
            LongOpt::Remove => "--remove",
            LongOpt::Clear => "--clear",
            LongOpt::OnConflict => "--on-conflict",
            LongOpt::BackupSuffix => "--backup-suffix",
            LongOpt::DryRun => "--dry-run",
            LongOpt::Name => "--name",
            LongOpt::Flatten => "--flatten",
            LongOpt::KeepPaths => "--keep-paths",
            LongOpt::Progress => "--progress",
            LongOpt::Stdin => "--stdin",
        }
    }

    fn takes_value(self) -> bool {
        matches!(
            self,
            LongOpt::Paste
                | LongOpt::Completions
                | LongOpt::OnConflict
                | LongOpt::BackupSuffix
                | LongOpt::Name
        )
    }
}

fn set_group(group: &mut Option<Group>, current: Group) -> std::result::Result<(), String> {
    if let Some(previous) = *group {
        if previous != current {
            return Err(format!(
                "argument {}: not allowed with argument {}",
                current.display(),
                previous.display()
            ));
        }
    }
    *group = Some(current);
    Ok(())
}

fn push_positional(args: &mut Args, group: Option<Group>, token: OsString) {
    if group == Some(Group::Paste) && args.paste.is_none() {
        args.paste = Some(token);
    } else {
        args.files.push(token);
    }
}

fn parse_policy(opt: &str, value: &OsStr) -> std::result::Result<ConflictPolicy, String> {
    let text = value.to_string_lossy();
    ConflictPolicy::parse(&text).ok_or_else(|| {
        format!(
            "argument {opt}: invalid choice: '{}' (choose from 'rename', 'skip', 'overwrite', 'backup', 'newer')",
            text
        )
    })
}

fn parse_completions(value: &OsStr) -> std::result::Result<Parsed, String> {
    let shell = value.to_string_lossy().into_owned();
    match shell.as_str() {
        "bash" | "zsh" | "fish" => Ok(Parsed::Completions(shell)),
        _ => Err(format!(
            "argument --completions: invalid choice: '{}' (choose from 'bash', 'zsh', 'fish')",
            shell
        )),
    }
}

fn apply_value_opt(
    args: &mut Args,
    group: &mut Option<Group>,
    opt: LongOpt,
    value: OsString,
) -> std::result::Result<(), String> {
    match opt {
        LongOpt::Paste => {
            set_group(group, Group::Paste)?;
            args.paste = Some(value);
        }
        LongOpt::OnConflict => {
            args.on_conflict = Some(parse_policy(opt.display(), &value)?);
        }
        LongOpt::BackupSuffix => {
            args.backup_suffix = Some(value.to_string_lossy().into_owned());
        }
        LongOpt::Name => {
            args.name = Some(value);
        }
        _ => {}
    }
    Ok(())
}

fn parse_args(raw: Vec<OsString>) -> std::result::Result<Parsed, String> {
    let mut args = Args::default();
    let mut group: Option<Group> = None;
    let mut extras: Vec<OsString> = Vec::new();
    let mut positional_only = false;
    let mut iter = raw.into_iter().peekable();

    while let Some(token) = iter.next() {
        if positional_only {
            push_positional(&mut args, group, token);
            continue;
        }
        let Some(text) = token.to_str() else {
            push_positional(&mut args, group, token);
            continue;
        };
        if text == "--" {
            positional_only = true;
            continue;
        }
        if !text.starts_with('-') || text == "-" {
            push_positional(&mut args, group, token);
            continue;
        }

        if let Some(body) = text.strip_prefix("--") {
            let (name, explicit) = match body.find('=') {
                Some(idx) => (&body[..idx], Some(&body[idx + 1..])),
                None => (body, None),
            };
            let matches: Vec<(&str, LongOpt)> = LONG_OPTS
                .iter()
                .filter(|(opt_name, _)| !name.is_empty() && opt_name.starts_with(name))
                .map(|(opt_name, opt)| (*opt_name, *opt))
                .collect();
            if matches.is_empty() {
                extras.push(token);
                continue;
            }
            if matches.len() > 1 {
                let names = matches
                    .iter()
                    .map(|(opt_name, _)| format!("--{opt_name}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(format!("ambiguous option: {text} could match {names}"));
            }
            let opt = matches[0].1;
            if let Some(value) = explicit {
                if opt == LongOpt::Completions {
                    return parse_completions(OsStr::new(value));
                }
                if !opt.takes_value() {
                    return Err(format!(
                        "argument {}: ignored explicit argument '{}'",
                        opt.display(),
                        value
                    ));
                }
                apply_value_opt(&mut args, &mut group, opt, OsString::from(value))?;
                continue;
            }
            match opt {
                LongOpt::Help => return Ok(Parsed::Help),
                LongOpt::Version => return Ok(Parsed::Version),
                LongOpt::Man => return Ok(Parsed::Man),
                LongOpt::Text => args.text = true,
                LongOpt::Force => args.force = true,
                LongOpt::Null => args.null = true,
                LongOpt::Json => args.json = true,
                LongOpt::Primary => args.primary = true,
                LongOpt::Cut => args.cut = true,
                LongOpt::DryRun => args.dry_run = true,
                LongOpt::Flatten => args.flatten = true,
                LongOpt::KeepPaths => args.keep_paths = true,
                LongOpt::Progress => args.progress = true,
                LongOpt::Stdin => args.stdin = true,
                LongOpt::List => {
                    set_group(&mut group, Group::List)?;
                    args.list = true;
                }
                LongOpt::Install => {
                    set_group(&mut group, Group::Install)?;
                    args.install = true;
                }
                LongOpt::Uninstall => {
                    set_group(&mut group, Group::Uninstall)?;
                    args.uninstall = true;
                }
                LongOpt::Info => {
                    set_group(&mut group, Group::Info)?;
                    args.info = true;
                }
                LongOpt::Append => {
                    set_group(&mut group, Group::Append)?;
                    args.append = true;
                }
                LongOpt::Remove => {
                    set_group(&mut group, Group::Remove)?;
                    args.remove = true;
                }
                LongOpt::Clear => {
                    set_group(&mut group, Group::Clear)?;
                    args.clear = true;
                }
                LongOpt::Paste => {
                    set_group(&mut group, Group::Paste)?;
                    // Optional DEST is taken from the first positional or defaults to ".".
                }
                LongOpt::Completions => {
                    let value = iter.next().ok_or_else(|| {
                        "argument --completions: expected one argument".to_string()
                    })?;
                    return parse_completions(&value);
                }
                LongOpt::OnConflict | LongOpt::BackupSuffix | LongOpt::Name => {
                    let value = iter.next().ok_or_else(|| {
                        format!("argument {}: expected one argument", opt.display())
                    })?;
                    apply_value_opt(&mut args, &mut group, opt, value)?;
                }
            }
            continue;
        }

        // Short options (possibly bundled, e.g. -tf, -0l or -pDEST).
        let chars: Vec<char> = text[1..].chars().collect();
        let mut idx = 0;
        while idx < chars.len() {
            let ch = chars[idx];
            match ch {
                'h' => return Ok(Parsed::Help),
                'V' => return Ok(Parsed::Version),
                't' => args.text = true,
                'f' => args.force = true,
                '0' => args.null = true,
                'l' => {
                    set_group(&mut group, Group::List)?;
                    args.list = true;
                }
                'i' => {
                    set_group(&mut group, Group::Info)?;
                    args.info = true;
                }
                'p' => {
                    set_group(&mut group, Group::Paste)?;
                    let rest: String = chars[idx + 1..].iter().collect();
                    if !rest.is_empty() {
                        args.paste = Some(OsString::from(rest));
                    }
                    break;
                }
                other => {
                    let rest: String = chars[idx + 1..].iter().collect();
                    return Err(format!("unrecognized arguments: -{other}{rest}"));
                }
            }
            idx += 1;
        }
    }

    if !extras.is_empty() {
        let joined = extras
            .iter()
            .map(|value| value.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" ");
        return Err(format!("unrecognized arguments: {joined}"));
    }

    if group == Some(Group::Paste) && args.paste.is_none() {
        args.paste = Some(OsString::from("."));
    }

    Ok(Parsed::Run(args))
}

// ---------------------------------------------------------------------------
// Dispatch
// ---------------------------------------------------------------------------

fn print_help() {
    outln!("{HELP}");
}

fn choose_selection(primary: bool) -> Selection {
    if primary || config::primary_default() {
        Selection::Primary
    } else {
        Selection::Clipboard
    }
}

fn resolve_policy(args: &Args) -> Result<ConflictPolicy> {
    if args.force {
        return Ok(ConflictPolicy::Overwrite);
    }
    if let Some(policy) = args.on_conflict {
        return Ok(policy);
    }
    if let Some(text) = config::on_conflict() {
        return ConflictPolicy::parse(&text).ok_or_else(|| {
            Error::new(format!(
                "invalid on_conflict policy in config: {text} (choose from rename, skip, overwrite, backup, newer)"
            ))
        });
    }
    Ok(ConflictPolicy::Rename)
}

fn reject_paste_only(args: &Args, action: &str) -> Result<()> {
    if args.on_conflict.is_some() {
        return Err(Error::new(format!(
            "--on-conflict only works together with --paste, not {action}"
        )));
    }
    if args.backup_suffix.is_some() {
        return Err(Error::new(format!(
            "--backup-suffix only works together with --paste, not {action}"
        )));
    }
    if args.name.is_some() {
        return Err(Error::new(format!(
            "--name only works together with --paste, not {action}"
        )));
    }
    if args.flatten {
        return Err(Error::new(format!(
            "--flatten only works together with --paste, not {action}"
        )));
    }
    if args.keep_paths {
        return Err(Error::new(format!(
            "--keep-paths only works together with --paste, not {action}"
        )));
    }
    if args.progress {
        return Err(Error::new(format!(
            "--progress only works together with --paste, not {action}"
        )));
    }
    Ok(())
}

fn reject_copy_only(args: &Args, action: &str) -> Result<()> {
    if args.cut {
        return Err(Error::new(format!(
            "--cut only works when copying files, not {action}"
        )));
    }
    if args.append {
        return Err(Error::new(format!(
            "--append only works when copying files, not {action}"
        )));
    }
    if args.stdin {
        return Err(Error::new(format!(
            "--stdin only works when copying files, not {action}"
        )));
    }
    Ok(())
}

fn dispatch(args: Args) -> Result<()> {
    if args.json && !args.info {
        return Err(Error::new("--json only works with --info"));
    }

    if args.install {
        if !args.files.is_empty() {
            return Err(Error::new("--install does not take FILE arguments"));
        }
        return install::cmd_install();
    }
    if args.uninstall {
        if !args.files.is_empty() {
            return Err(Error::new("--uninstall does not take FILE arguments"));
        }
        return install::cmd_uninstall();
    }
    if args.info {
        if !args.files.is_empty()
            || args.text
            || args.force
            || args.paste.is_some()
            || args.null
            || args.cut
            || args.append
            || args.remove
            || args.clear
            || args.on_conflict.is_some()
            || args.backup_suffix.is_some()
            || args.dry_run
            || args.name.is_some()
            || args.flatten
            || args.keep_paths
            || args.progress
            || args.stdin
        {
            return Err(Error::new("--info cannot be combined with other options"));
        }
        return commands::cmd_info(&commands::InfoRequest {
            json: args.json,
            selection: choose_selection(args.primary),
        });
    }
    if args.list {
        if !args.files.is_empty() {
            return Err(Error::new("--list does not take FILE arguments"));
        }
        reject_paste_only(&args, "--list")?;
        reject_copy_only(&args, "--list")?;
        if args.dry_run {
            return Err(Error::new("--dry-run does not apply to --list"));
        }
        return commands::cmd_list(choose_selection(args.primary), args.null);
    }
    if let Some(dest) = args.paste.as_deref() {
        if !args.files.is_empty() {
            return Err(Error::new("--paste does not take FILE arguments"));
        }
        if args.cut || args.append || args.stdin {
            return Err(Error::new(
                "--cut, --append and --stdin cannot be combined with --paste",
            ));
        }
        let policy = resolve_policy(&args)?;
        let backup_suffix = args
            .backup_suffix
            .clone()
            .unwrap_or_else(config::backup_suffix);
        return commands::cmd_paste(&commands::PasteRequest {
            dest: dest.to_os_string(),
            policy,
            backup_suffix,
            dry_run: args.dry_run,
            name: args.name.clone(),
            flatten: args.flatten,
            keep_paths: args.keep_paths,
            progress: args.progress,
            selection: choose_selection(args.primary),
        });
    }

    if args.force {
        return Err(Error::new("--force only works together with --paste"));
    }
    reject_paste_only(&args, "this command")?;

    if args.clear {
        if !args.files.is_empty() {
            return Err(Error::new("--clear does not take FILE arguments"));
        }
        if args.text {
            return Err(Error::new("--clear cannot be combined with --text"));
        }
        reject_copy_only(&args, "--clear")?;
        return commands::cmd_clear(choose_selection(args.primary), args.dry_run, args.null);
    }

    if args.remove {
        if args.text {
            return Err(Error::new("--remove cannot be combined with --text"));
        }
        reject_copy_only(&args, "--remove")?;
        return commands::cmd_remove(
            &args.files,
            choose_selection(args.primary),
            args.dry_run,
            args.null,
        );
    }

    if !args.files.is_empty() || args.text || args.stdin || args.cut || args.append {
        if args.text && args.cut {
            return Err(Error::new("--cut cannot be combined with --text"));
        }
        if args.text && args.append {
            return Err(Error::new("--append cannot be combined with --text"));
        }
        if args.flatten && args.keep_paths {
            return Err(Error::new(
                "--flatten and --keep-paths are mutually exclusive",
            ));
        }
        return commands::cmd_copy(&commands::CopyRequest {
            files: args.files,
            text: args.text,
            cut: args.cut,
            append: args.append,
            null: args.null,
            stdin: args.stdin,
            selection: choose_selection(args.primary),
            dry_run: args.dry_run,
        });
    }

    print_help();
    Ok(())
}

fn main() {
    let code = match parse_args(env::args_os().skip(1).collect()) {
        Ok(Parsed::Help) => {
            print_help();
            0
        }
        Ok(Parsed::Version) => {
            outln!("{APP} {VERSION}");
            0
        }
        Ok(Parsed::Completions(shell)) => {
            if let Some(script) = extras::completions(&shell) {
                util::print_out_raw(script.as_bytes());
            }
            0
        }
        Ok(Parsed::Man) => {
            util::print_out_raw(extras::man_page().as_bytes());
            0
        }
        Ok(Parsed::Run(args)) => match dispatch(args) {
            Ok(()) => 0,
            Err(err) => {
                errln!("{APP}: error: {err}");
                1
            }
        },
        Err(message) => {
            errln!("{USAGE}");
            errln!("{APP}: error: {message}");
            2
        }
    };
    std::process::exit(code);
}
