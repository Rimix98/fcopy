// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 rimix

use std::fmt;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::exit;

/// A user-facing error.
#[derive(Debug)]
pub struct Error(pub String);

impl Error {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(err: io::Error) -> Self {
        Self(err.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Add context to an I/O error.
pub fn context<T>(result: io::Result<T>, what: impl fmt::Display) -> Result<T> {
    result.map_err(|err| Error::new(format!("{what}: {err}")))
}

pub fn print_out(args: fmt::Arguments<'_>) {
    let mut out = io::stdout().lock();
    if let Err(err) = out.write_fmt(args).and_then(|_| out.write_all(b"\n")) {
        if err.kind() == io::ErrorKind::BrokenPipe {
            exit(0);
        }
    }
}

/// Write raw bytes to stdout without a trailing newline (for `--null`).
pub fn print_out_raw(bytes: &[u8]) {
    let mut out = io::stdout().lock();
    if let Err(err) = out.write_all(bytes) {
        if err.kind() == io::ErrorKind::BrokenPipe {
            exit(0);
        }
    }
}

pub fn print_err(args: fmt::Arguments<'_>) {
    let mut err = io::stderr().lock();
    let _ = err.write_fmt(args).and_then(|_| err.write_all(b"\n"));
}

#[macro_export]
macro_rules! outln {
    () => { $crate::util::print_out(format_args!("")) };
    ($($arg:tt)*) => { $crate::util::print_out(format_args!($($arg)*)) };
}

#[macro_export]
macro_rules! errln {
    () => { $crate::util::print_err(format_args!("")) };
    ($($arg:tt)*) => { $crate::util::print_err(format_args!($($arg)*)) };
}

/// Read a file, replacing invalid UTF-8 the way Python's `errors="replace"` does.
pub fn read_to_string_lossy(path: &Path) -> io::Result<String> {
    let bytes = std::fs::read(path)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    match std::fs::metadata(path) {
        Ok(meta) => meta.is_file() && meta.permissions().mode() & 0o111 != 0,
        Err(_) => false,
    }
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|meta| meta.is_file())
        .unwrap_or(false)
}

/// Find an executable on PATH, like `shutil.which`.
pub fn which(cmd: &str) -> Option<PathBuf> {
    if cmd.contains('/') || (cfg!(windows) && cmd.contains('\\')) {
        let path = Path::new(cmd);
        return is_executable_file(path).then(|| path.to_path_buf());
    }

    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let dir = if dir.as_os_str().is_empty() {
            PathBuf::from(".")
        } else {
            dir
        };
        let candidate = dir.join(cmd);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

pub fn have(cmd: &str) -> bool {
    which(cmd).is_some()
}

/// Read newline-separated (or NUL-separated with `--null`) paths from stdin.
pub fn read_stdin_paths(null: bool) -> io::Result<Vec<std::ffi::OsString>> {
    use std::io::Read;

    let mut bytes = Vec::new();
    io::stdin().read_to_end(&mut bytes)?;
    let mut out = Vec::new();
    if null {
        for part in bytes.split(|&b| b == 0) {
            if part.is_empty() {
                continue;
            }
            out.push(bytes_to_os_string(part));
        }
    } else {
        for mut line in bytes.split(|&b| b == b'\n') {
            if line.ends_with(b"\r") {
                line = &line[..line.len() - 1];
            }
            if line.is_empty() {
                continue;
            }
            out.push(bytes_to_os_string(line));
        }
    }
    Ok(out)
}

fn bytes_to_os_string(bytes: &[u8]) -> std::ffi::OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        std::ffi::OsString::from_vec(bytes.to_vec())
    }
    #[cfg(not(unix))]
    {
        std::ffi::OsString::from(String::from_utf8_lossy(bytes).into_owned())
    }
}

/// Same underlying file? Both paths must exist and be stat-able.
pub fn same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (std::fs::metadata(a), std::fs::metadata(b)) {
            (Ok(ma), Ok(mb)) => ma.dev() == mb.dev() && ma.ino() == mb.ino(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
            (Ok(pa), Ok(pb)) => pa == pb,
            _ => false,
        }
    }
}
