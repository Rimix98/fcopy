// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 rimix

use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::config;
use crate::paths;
use crate::util::{context, read_to_string_lossy, Error, Result};

pub const MARK_BEGIN: &str = "# >>> fcopy >>>";
pub const MARK_END: &str = "# <<< fcopy <<<";

const POSIX_BLOCK: &str = "\
# >>> fcopy >>>
case \":$PATH:\" in
  *\":$HOME/.local/bin:\"*) ;;
  *) export PATH=\"$HOME/.local/bin:$PATH\" ;;
esac
# <<< fcopy <<<
";

const FISH_BLOCK: &str = "\
# >>> fcopy >>>
fish_add_path \"$HOME/.local/bin\"
# <<< fcopy <<<
";

/// Absolute path of the running executable, with symlinks resolved.
pub fn current_exe() -> Result<PathBuf> {
    let exe = env::current_exe()
        .map_err(|err| Error::new(format!("cannot determine executable path: {err}")))?;
    Ok(fs::canonicalize(&exe).unwrap_or(exe))
}

/// Resolve a symlink to an absolute path, tolerating a dangling target.
pub fn resolve_link(link: &Path) -> PathBuf {
    if let Ok(resolved) = fs::canonicalize(link) {
        return resolved;
    }
    match fs::read_link(link) {
        Ok(target) => {
            let joined = if target.is_absolute() {
                target
            } else {
                link.parent().unwrap_or_else(|| Path::new("")).join(target)
            };
            paths::normalize(&joined)
        }
        Err(_) => paths::normalize(link),
    }
}

#[cfg(unix)]
fn create_symlink(original: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(original, link)
}

#[cfg(windows)]
fn create_symlink(original: &Path, link: &Path) -> std::io::Result<()> {
    std::os::windows::fs::symlink_file(original, link)
}

#[cfg(not(any(unix, windows)))]
fn create_symlink(_original: &Path, _link: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "symbolic links are not supported on this platform",
    ))
}

/// Create the installed command. On Windows, fall back to copying the
/// executable when symlink creation requires privileges we do not have.
fn install_command(src: &Path, link: &Path) -> Result<bool> {
    match create_symlink(src, link) {
        Ok(()) => Ok(true),
        Err(_) => {
            #[cfg(windows)]
            {
                context(
                    fs::copy(src, link).map(|_| ()),
                    format!("cannot copy {} to {}", src.display(), link.display()),
                )?;
                Ok(false)
            }
            #[cfg(not(windows))]
            {
                Err(Error::new(format!(
                    "cannot link {} -> {}",
                    link.display(),
                    src.display()
                )))
            }
        }
    }
}

#[cfg(unix)]
fn make_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let meta = context(
        fs::metadata(path),
        format!("cannot stat {}", path.display()),
    )?;
    let mut permissions = meta.permissions();
    permissions.set_mode(meta.permissions().mode() | 0o111);
    context(
        fs::set_permissions(path, permissions),
        format!("cannot make {} executable", path.display()),
    )
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) -> Result<()> {
    Ok(())
}

/// Where `fcopy` gets installed: config `install.bin_dir`, then
/// `$XDG_BIN_HOME`, then `~/.local/bin`.
pub fn install_dir() -> Result<PathBuf> {
    if let Some(custom) = config::install_dir() {
        return Ok(custom);
    }
    if let Some(xdg_bin) = env::var_os("XDG_BIN_HOME") {
        if !xdg_bin.is_empty() {
            return Ok(paths::expand_user(Path::new(&xdg_bin)));
        }
    }
    let home = paths::home_dir().ok_or_else(|| Error::new("could not determine home directory"))?;
    Ok(home.join(".local").join("bin"))
}

pub fn install_path() -> Result<PathBuf> {
    Ok(install_dir()?.join("fcopy"))
}

fn config_home(home: &Path) -> PathBuf {
    match env::var_os("XDG_CONFIG_HOME") {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => home.join(".config"),
    }
}

fn fish_rc(home: &Path) -> PathBuf {
    config_home(home).join("fish").join("config.fish")
}

fn default_bin(home: &Path) -> PathBuf {
    home.join(".local").join("bin")
}

fn shell_double_quote(path: &Path) -> String {
    let text = path.to_string_lossy();
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, '"' | '\\' | '$' | '`') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

/// PATH block for a given install directory. The default `~/.local/bin`
/// blocks use `$HOME` so they stay portable across machines.
fn path_block(is_fish: bool, dir: &Path, home: &Path) -> String {
    if dir == default_bin(home) {
        return if is_fish { FISH_BLOCK } else { POSIX_BLOCK }.to_string();
    }
    let quoted = shell_double_quote(dir);
    if is_fish {
        format!("{MARK_BEGIN}\nfish_add_path \"{}\"\n{MARK_END}\n", quoted)
    } else {
        format!(
            "{MARK_BEGIN}\ncase \":$PATH:\" in\n  *\":{}\"*) ;;\n  *) export PATH=\"{quoted}:$PATH\" ;;\nesac\n{MARK_END}\n",
            quoted
        )
    }
}

/// Return (rc file, PATH block) for the user's login shell.
fn rc_target(home: &Path, dir: &Path) -> (PathBuf, String) {
    let shell = env::var_os("SHELL")
        .and_then(|value| {
            Path::new(&value)
                .file_name()
                .map(|name| name.to_string_lossy().to_ascii_lowercase())
        })
        .unwrap_or_default();
    match shell.as_str() {
        "fish" => (fish_rc(home), path_block(true, dir, home)),
        "zsh" => (home.join(".zshrc"), path_block(false, dir, home)),
        "bash" => (home.join(".bashrc"), path_block(false, dir, home)),
        _ => (home.join(".profile"), path_block(false, dir, home)),
    }
}

fn rc_candidates(home: &Path) -> [PathBuf; 4] {
    [
        fish_rc(home),
        home.join(".bashrc"),
        home.join(".zshrc"),
        home.join(".profile"),
    ]
}

/// Remove every `# >>> fcopy >>>` ... `# <<< fcopy <<<` block, keeping all
/// other bytes untouched.
pub fn remove_block(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut skipping = false;
    for line in text.split_inclusive('\n') {
        let stripped = line.trim();
        if stripped == MARK_BEGIN {
            skipping = true;
            continue;
        }
        if skipping && stripped == MARK_END {
            skipping = false;
            continue;
        }
        if !skipping {
            kept.push_str(line);
        }
    }
    kept
}

pub fn cmd_install() -> Result<()> {
    let src = current_exe()?;
    make_executable(&src)?;

    let home = paths::home_dir().ok_or_else(|| Error::new("could not determine home directory"))?;
    let dir = install_dir()?;
    context(
        fs::create_dir_all(&dir),
        format!("cannot create directory {}", dir.display()),
    )?;
    let link = dir.join("fcopy");
    let default_dir = dir == default_bin(&home);
    let label = if default_dir {
        "~/.local/bin".to_string()
    } else {
        dir.display().to_string()
    };

    match fs::symlink_metadata(&link) {
        Ok(meta) if meta.file_type().is_symlink() => {
            let old = resolve_link(&link);
            if old == src {
                outln!("{} -> {} (already linked)", link.display(), src.display());
            } else {
                context(
                    fs::remove_file(&link),
                    format!("cannot remove {}", link.display()),
                )?;
                let symlink = install_command(&src, &link)?;
                if symlink {
                    outln!(
                        "updated {}: {} -> {}",
                        link.display(),
                        old.display(),
                        src.display()
                    );
                } else {
                    outln!(
                        "updated {}: copied {} (replacing {}; symlinks unavailable)",
                        link.display(),
                        src.display(),
                        old.display()
                    );
                }
            }
        }
        Ok(_) => {
            if crate::util::same_file(&link, &src) {
                outln!("{} is already this script", link.display());
            } else {
                return Err(Error::new(format!(
                    "{} already exists and is not a link to this script; remove it first",
                    link.display()
                )));
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let symlink = install_command(&src, &link)?;
            if symlink {
                outln!("linked {} -> {}", link.display(), src.display());
            } else {
                outln!(
                    "copied {} -> {} (symlinks unavailable)",
                    src.display(),
                    link.display()
                );
            }
        }
        Err(err) => {
            return Err(Error::new(format!(
                "cannot inspect {}: {err}",
                link.display()
            )));
        }
    }

    let (rc, block) = rc_target(&home, &dir);
    let rc_text = if rc.exists() {
        context(
            read_to_string_lossy(&rc),
            format!("cannot read {}", rc.display()),
        )?
    } else {
        String::new()
    };

    let needle = if default_dir {
        ".local/bin".to_string()
    } else {
        dir.display().to_string()
    };
    let mut added = false;
    if rc_text.contains(MARK_BEGIN) && rc_text.contains(&needle) {
        outln!("PATH block already present in {}", rc.display());
    } else if rc_text.contains(&needle) {
        outln!(
            "{} is already referenced in {}; leaving it untouched",
            label,
            rc.display()
        );
    } else {
        if let Some(parent) = rc.parent() {
            context(
                fs::create_dir_all(parent),
                format!("cannot create directory {}", parent.display()),
            )?;
        }
        let mut payload = String::new();
        if !rc_text.is_empty() && !rc_text.ends_with('\n') {
            payload.push('\n');
        }
        if !rc_text.is_empty() {
            payload.push('\n');
        }
        payload.push_str(&block);

        let mut file = context(
            OpenOptions::new().create(true).append(true).open(&rc),
            format!("cannot open {}", rc.display()),
        )?;
        context(
            file.write_all(payload.as_bytes()),
            format!("cannot write {}", rc.display()),
        )?;
        outln!("added {} to PATH in {}", label, rc.display());
        added = true;
    }

    let path_var = env::var_os("PATH").unwrap_or_default();
    let on_path = env::split_paths(&path_var)
        .any(|entry| paths::normalize(&entry) == paths::normalize(&dir) || entry == dir);
    if on_path {
        outln!("{} is on PATH — done. Try: fcopy FILE...", label);
    } else if added {
        outln!(
            "open a new terminal (or run `source {}`), then try: fcopy FILE...",
            rc.display()
        );
    } else {
        outln!(
            "{} is not on PATH in this shell yet — open a new terminal.",
            label
        );
    }
    Ok(())
}

pub fn cmd_uninstall() -> Result<()> {
    let src = current_exe()?;
    let dir = install_dir()?;
    let link = dir.join("fcopy");

    match fs::symlink_metadata(&link) {
        Ok(meta) if meta.file_type().is_symlink() && resolve_link(&link) == src => {
            context(
                fs::remove_file(&link),
                format!("cannot remove {}", link.display()),
            )?;
            outln!("removed {}", link.display());
        }
        Ok(meta) if !meta.file_type().is_symlink() && crate::util::same_file(&link, &src) => {
            context(
                fs::remove_file(&link),
                format!("cannot remove {}", link.display()),
            )?;
            outln!("removed {}", link.display());
        }
        Ok(_) => outln!(
            "left {} alone (it is not a link to this script)",
            link.display()
        ),
        Err(_) => outln!("{} not found (nothing to remove)", link.display()),
    }

    let home = paths::home_dir().ok_or_else(|| Error::new("could not determine home directory"))?;
    for rc in rc_candidates(&home) {
        if !rc.is_file() {
            continue;
        }
        let text = context(
            read_to_string_lossy(&rc),
            format!("cannot read {}", rc.display()),
        )?;
        if !text.contains(MARK_BEGIN) {
            continue;
        }
        let cleaned = remove_block(&text);
        context(
            fs::write(&rc, cleaned.as_bytes()),
            format!("cannot write {}", rc.display()),
        )?;
        outln!("removed PATH block from {}", rc.display());
    }
    Ok(())
}
