// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 rimix

use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config;
use crate::paths::{path_to_file_uri, split_lines};
use crate::util::{Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)] // not every backend exists on every target
pub enum Backend {
    Wayland,
    X11Clip,
    XSel,
    MacOs,
    Windows,
}

impl Backend {
    pub fn name(self) -> &'static str {
        match self {
            Backend::Wayland => "wayland",
            Backend::X11Clip => "x11",
            Backend::XSel => "x11",
            Backend::MacOs => "macos",
            Backend::Windows => "windows",
        }
    }

    pub fn tool_name(self) -> &'static str {
        match self {
            Backend::Wayland => "wl-copy / wl-paste",
            Backend::X11Clip => "xclip",
            Backend::XSel => "xsel",
            Backend::MacOs => "osascript",
            Backend::Windows => "Win32 API",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selection {
    Clipboard,
    Primary,
}

impl Selection {
    pub fn name(self) -> &'static str {
        match self {
            Selection::Clipboard => "clipboard",
            Selection::Primary => "primary",
        }
    }
}

/// Clipboard contents in a backend-neutral shape.
///
/// `text` is either a newline-separated path list / URI list, or plain text.
/// `cut` means the source files should be moved (deleted) after a successful paste.
#[derive(Clone, Debug)]
pub struct ClipData {
    pub text: String,
    pub is_uri_list: bool,
    pub cut: bool,
}

/// Pick the clipboard backend for this session.
pub fn backend() -> Option<Backend> {
    if let Some(choice) = config::backend_override() {
        match choice.as_str() {
            "wayland" | "wl" | "wl-clipboard" => return Some(Backend::Wayland),
            "xclip" | "x11-clip" => return Some(Backend::X11Clip),
            "xsel" => return Some(Backend::XSel),
            "x11" => {
                if crate::util::have("xclip") {
                    return Some(Backend::X11Clip);
                }
                if crate::util::have("xsel") {
                    return Some(Backend::XSel);
                }
                return Some(Backend::X11Clip);
            }
            "macos" | "osascript" | "mac" => return Some(Backend::MacOs),
            "windows" | "win32" => return Some(Backend::Windows),
            _ => {}
        }
    }

    #[cfg(windows)]
    {
        return Some(Backend::Windows);
    }
    #[cfg(not(windows))]
    {
        #[cfg(target_os = "macos")]
        if crate::util::have("osascript") {
            return Some(Backend::MacOs);
        }
        let wayland_display = env::var_os("WAYLAND_DISPLAY")
            .map(|value| !value.is_empty())
            .unwrap_or(false);
        if wayland_display && crate::util::have("wl-copy") && crate::util::have("wl-paste") {
            return Some(Backend::Wayland);
        }
        let x11_display = env::var_os("DISPLAY")
            .map(|value| !value.is_empty())
            .unwrap_or(false);
        if x11_display && crate::util::have("xclip") {
            return Some(Backend::X11Clip);
        }
        if x11_display && crate::util::have("xsel") {
            return Some(Backend::XSel);
        }
        let _ = Backend::Windows;
        None
    }
}

fn no_backend() -> Error {
    Error::new("no clipboard tool found — install wl-clipboard (Wayland), xclip or xsel (X11)")
}

// ---------------------------------------------------------------------------
// Running clipboard helper processes
// ---------------------------------------------------------------------------

/// A temporary file used for a child's stderr.
///
/// wl-copy/xclip fork a background daemon that inherits open file descriptors.
/// If stderr were a pipe, reading it would block until the clipboard is
/// released; a regular temporary file avoids that.
struct StderrTemp {
    file: File,
    path: Option<PathBuf>,
}

impl StderrTemp {
    fn new() -> io::Result<Self> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        for _ in 0..100 {
            let path = env::temp_dir().join(format!(
                "fcopy-{}-{}-{}.err",
                std::process::id(),
                nanos,
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            match OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(file) => {
                    #[cfg(unix)]
                    {
                        let _ = fs::remove_file(&path);
                        return Ok(Self { file, path: None });
                    }
                    #[cfg(not(unix))]
                    {
                        return Ok(Self {
                            file,
                            path: Some(path),
                        });
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not create temporary file",
        ))
    }

    fn try_clone(&self) -> io::Result<File> {
        self.file.try_clone()
    }

    fn read_text(&mut self) -> io::Result<String> {
        self.file.seek(SeekFrom::Start(0))?;
        let mut bytes = Vec::new();
        self.file.read_to_end(&mut bytes)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
}

impl Drop for StderrTemp {
    fn drop(&mut self) {
        if let Some(path) = &self.path {
            let _ = fs::remove_file(path);
        }
    }
}

fn spawn_error(program: &str, err: io::Error) -> Error {
    if err.kind() == io::ErrorKind::NotFound {
        Error::new(format!("{program} is not installed"))
    } else {
        Error::new(format!("failed to run {program}: {err}"))
    }
}

/// Run a clipboard helper. On failure, surface its stderr (or exit code).
fn run_tool(program: &str, args: &[&str], data: Option<&[u8]>, capture: bool) -> Result<Vec<u8>> {
    let mut stderr_temp = StderrTemp::new()
        .map_err(|err| Error::new(format!("could not create temporary file: {err}")))?;
    let stderr_clone = stderr_temp
        .try_clone()
        .map_err(|err| Error::new(format!("could not create temporary file: {err}")))?;

    let mut command = Command::new(program);
    command.args(args);
    if data.is_some() {
        command.stdin(Stdio::piped());
    }
    if capture {
        command.stdout(Stdio::piped());
    } else {
        command.stdout(Stdio::null());
    }
    command.stderr(Stdio::from(stderr_clone));

    let mut child = command.spawn().map_err(|err| spawn_error(program, err))?;

    if let Some(data) = data {
        if let Some(mut stdin) = child.stdin.take() {
            if let Err(err) = stdin.write_all(data) {
                if err.kind() != io::ErrorKind::BrokenPipe {
                    return Err(Error::new(format!("failed to write to {program}: {err}")));
                }
            }
            // stdin is closed here.
        }
    }

    let (status, stdout) = if capture {
        let output = child
            .wait_with_output()
            .map_err(|err| Error::new(format!("failed to wait for {program}: {err}")))?;
        (output.status, output.stdout)
    } else {
        let status = child
            .wait()
            .map_err(|err| Error::new(format!("failed to wait for {program}: {err}")))?;
        (status, Vec::new())
    };

    let stderr_text = stderr_temp.read_text().unwrap_or_default();
    let stderr_trimmed = stderr_text.trim();

    if !status.success() {
        let detail = if stderr_trimmed.is_empty() {
            let code = status.code().unwrap_or_else(|| {
                #[cfg(unix)]
                {
                    use std::os::unix::process::ExitStatusExt;
                    status.signal().map(|signal| -signal).unwrap_or(-1)
                }
                #[cfg(not(unix))]
                {
                    -1
                }
            });
            format!("exit code {code}")
        } else {
            stderr_trimmed.to_string()
        };
        return Err(Error::new(format!("{program} failed: {detail}")));
    }
    Ok(stdout)
}

/// Run a helper and return its full output without treating a non-zero exit as
/// an error (the clipboard readers inspect it themselves).
fn output_tool(program: &str, args: &[&str]) -> Result<Output> {
    Command::new(program)
        .args(args)
        .output()
        .map_err(|err| spawn_error(program, err))
}

// ---------------------------------------------------------------------------
// Shared URI-list helpers
// ---------------------------------------------------------------------------

fn uri_list_text(paths: &[PathBuf]) -> String {
    let mut uris = paths
        .iter()
        .map(|path| path_to_file_uri(path))
        .collect::<Vec<_>>()
        .join("\r\n");
    uris.push_str("\r\n");
    uris
}

fn gnome_copied_files(paths: &[PathBuf], cut: bool) -> String {
    let mut out = String::from(if cut { "cut\n" } else { "copy\n" });
    for path in paths {
        out.push_str(&path_to_file_uri(path));
        out.push('\n');
    }
    out
}

/// Turn `x-special/gnome-copied-files` into a URI list plus cut flag.
fn parse_gnome_copied_files(text: &str) -> Option<(String, bool)> {
    let mut lines = split_lines(text).into_iter();
    let first = lines.next()?.trim().to_ascii_lowercase();
    let cut = match first.as_str() {
        "cut" => true,
        "copy" => false,
        _ => return None,
    };
    let mut uris = String::new();
    for line in lines {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        uris.push_str(line);
        uris.push_str("\r\n");
    }
    Some((uris, cut))
}

fn is_cut_marker(value: &str) -> bool {
    value.trim() == "1"
}

// ---------------------------------------------------------------------------
// Public clipboard API
// ---------------------------------------------------------------------------

/// Put file/folder references on the clipboard.
///
/// Normal copies use RFC 2483 `text/uri-list`. Cuts use the GNOME
/// `x-special/gnome-copied-files` format (with a `cut` header), which is
/// understood by Nautilus, Dolphin, Thunar, Nemo and others.
pub fn copy_files(paths: &[PathBuf], cut: bool, selection: Selection) -> Result<()> {
    let backend = backend().ok_or_else(no_backend)?;
    match backend {
        Backend::Wayland => {
            let mime = if cut {
                "x-special/gnome-copied-files"
            } else {
                "text/uri-list"
            };
            let payload = if cut {
                gnome_copied_files(paths, true)
            } else {
                uri_list_text(paths)
            };
            let mut args: Vec<&str> = Vec::new();
            if selection == Selection::Primary {
                args.push("--primary");
            }
            args.extend(["--type", mime]);
            run_tool("wl-copy", &args, Some(payload.as_bytes()), false)?;
        }
        Backend::X11Clip => {
            let (mime, payload) = if cut {
                (
                    "x-special/gnome-copied-files",
                    gnome_copied_files(paths, true),
                )
            } else {
                ("text/uri-list", uri_list_text(paths))
            };
            let sel = x_selection(selection);
            run_tool(
                "xclip",
                &["-selection", sel, "-t", mime, "-loops", "0"],
                Some(payload.as_bytes()),
                false,
            )?;
        }
        Backend::XSel => {
            if cut {
                return Err(Error::new(
                    "cut/move needs wl-clipboard or xclip; xsel cannot mark a cut selection",
                ));
            }
            if selection == Selection::Primary {
                return Err(Error::new(
                    "xsel cannot store a text/uri-list on the primary selection",
                ));
            }
            let payload = uri_list_text(paths);
            run_tool(
                "xsel",
                &["--clipboard", "--input"],
                Some(payload.as_bytes()),
                false,
            )?;
        }
        Backend::MacOs => mac_copy_files(paths, cut, selection)?,
        Backend::Windows => win::copy_files(paths, cut, selection)?,
    }
    Ok(())
}

/// Put plain text on the clipboard.
pub fn copy_text(text: &str, selection: Selection) -> Result<()> {
    let backend = backend().ok_or_else(no_backend)?;
    match backend {
        Backend::Wayland => {
            let mut args: Vec<&str> = Vec::new();
            if selection == Selection::Primary {
                args.push("--primary");
            }
            run_tool("wl-copy", &args, Some(text.as_bytes()), false)?;
        }
        Backend::X11Clip => {
            let sel = x_selection(selection);
            run_tool(
                "xclip",
                &["-selection", sel, "-loops", "0"],
                Some(text.as_bytes()),
                false,
            )?;
        }
        Backend::XSel => {
            let sel = if selection == Selection::Primary {
                "--primary"
            } else {
                "--clipboard"
            };
            run_tool("xsel", &[sel, "--input"], Some(text.as_bytes()), false)?;
        }
        Backend::MacOs => {
            mac_clear_cut_marker();
            let script = format!("set the clipboard to {}", as_quote(text));
            run_tool("osascript", &["-e", &script], None, false)?;
        }
        Backend::Windows => win::copy_text(text, selection)?,
    }
    Ok(())
}

/// Empty a clipboard selection.
pub fn clear(selection: Selection) -> Result<()> {
    let backend = backend().ok_or_else(no_backend)?;
    match backend {
        Backend::Wayland => {
            let mut args: Vec<&str> = Vec::new();
            if selection == Selection::Primary {
                args.push("--primary");
            }
            args.push("--clear");
            run_tool("wl-copy", &args, None, false)?;
        }
        Backend::X11Clip => {
            let sel = x_selection(selection);
            run_tool(
                "xclip",
                &["-selection", sel, "-loops", "0"],
                Some(b""),
                false,
            )?;
        }
        Backend::XSel => {
            let sel = if selection == Selection::Primary {
                "--primary"
            } else {
                "--clipboard"
            };
            run_tool("xsel", &[sel, "--clear"], None, false)?;
        }
        Backend::MacOs => {
            if selection == Selection::Primary {
                return Err(Error::new(
                    "the primary selection is not available on macOS",
                ));
            }
            mac_clear_cut_marker();
            run_tool(
                "osascript",
                &["-e", "set the clipboard to \"\""],
                None,
                false,
            )?;
        }
        Backend::Windows => win::clear(selection)?,
    }
    Ok(())
}

/// Read the clipboard.
pub fn read_clipboard(selection: Selection) -> Result<ClipData> {
    let backend = backend().ok_or_else(no_backend)?;
    match backend {
        Backend::Wayland => wl_read(selection),
        Backend::X11Clip => xclip_read(selection),
        Backend::XSel => xsel_read(selection),
        Backend::MacOs => mac_read(selection),
        Backend::Windows => win::read_clip(selection),
    }
}

// ---------------------------------------------------------------------------
// Wayland (wl-clipboard)
// ---------------------------------------------------------------------------

fn wl_read(selection: Selection) -> Result<ClipData> {
    let mut list_args: Vec<&str> = Vec::new();
    if selection == Selection::Primary {
        list_args.push("--primary");
    }
    list_args.push("--list-types");
    let output = output_tool("wl-paste", &list_args)?;
    let types_text = if output.status.success() {
        String::from_utf8_lossy(&output.stdout).into_owned()
    } else {
        String::new()
    };
    let types: Vec<&str> = types_text.split_whitespace().collect();
    if types.is_empty() {
        return Err(Error::new("clipboard is empty"));
    }

    let read_type = |mime: &str| -> Result<Vec<u8>> {
        let mut args: Vec<&str> = Vec::new();
        if selection == Selection::Primary {
            args.push("--primary");
        }
        args.extend(["--no-newline", "--type", mime]);
        run_tool("wl-paste", &args, None, true)
    };

    if types.contains(&"x-special/gnome-copied-files") {
        let bytes = read_type("x-special/gnome-copied-files")?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        if let Some((uris, cut)) = parse_gnome_copied_files(&text) {
            return Ok(ClipData {
                text: uris,
                is_uri_list: true,
                cut,
            });
        }
    }

    let cut = if types.contains(&"application/x-kde-cutselection") {
        read_type("application/x-kde-cutselection")
            .map(|bytes| is_cut_marker(&String::from_utf8_lossy(&bytes)))
            .unwrap_or(false)
    } else {
        false
    };

    if types.contains(&"text/uri-list") {
        let bytes = read_type("text/uri-list")?;
        return Ok(ClipData {
            text: String::from_utf8_lossy(&bytes).into_owned(),
            is_uri_list: true,
            cut,
        });
    }

    for mime in ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING"] {
        if types.contains(&mime) {
            let bytes = read_type(mime)?;
            return Ok(ClipData {
                text: String::from_utf8_lossy(&bytes).into_owned(),
                is_uri_list: false,
                cut: false,
            });
        }
    }
    Err(Error::new("clipboard holds no text or files"))
}

// ---------------------------------------------------------------------------
// X11 (xclip / xsel)
// ---------------------------------------------------------------------------

fn x_selection(selection: Selection) -> &'static str {
    match selection {
        Selection::Clipboard => "clipboard",
        Selection::Primary => "primary",
    }
}

fn xclip_read(selection: Selection) -> Result<ClipData> {
    let sel = x_selection(selection);
    let output = output_tool("xclip", &["-selection", sel, "-o", "-t", "TARGETS"])?;
    let targets_text = if output.status.success() {
        String::from_utf8_lossy(&output.stdout).into_owned()
    } else {
        String::new()
    };
    let targets: Vec<&str> = targets_text.split_whitespace().collect();
    if targets.is_empty() {
        return Err(Error::new("clipboard is empty"));
    }

    let read_type = |mime: &str| -> Option<Vec<u8>> {
        output_tool("xclip", &["-selection", sel, "-o", "-t", mime])
            .ok()
            .filter(|result| result.status.success())
            .map(|result| result.stdout)
    };

    if targets.contains(&"x-special/gnome-copied-files") {
        if let Some(bytes) = read_type("x-special/gnome-copied-files") {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            if let Some((uris, cut)) = parse_gnome_copied_files(&text) {
                return Ok(ClipData {
                    text: uris,
                    is_uri_list: true,
                    cut,
                });
            }
        }
    }

    let cut = if targets.contains(&"application/x-kde-cutselection") {
        read_type("application/x-kde-cutselection")
            .map(|bytes| is_cut_marker(&String::from_utf8_lossy(&bytes)))
            .unwrap_or(false)
    } else {
        false
    };

    if targets.contains(&"text/uri-list") {
        if let Some(bytes) = read_type("text/uri-list") {
            return Ok(ClipData {
                text: String::from_utf8_lossy(&bytes).into_owned(),
                is_uri_list: true,
                cut,
            });
        }
    }

    for mime in [
        "UTF8_STRING",
        "text/plain;charset=utf-8",
        "text/plain",
        "STRING",
    ] {
        if targets.contains(&mime) {
            if let Some(bytes) = read_type(mime) {
                return Ok(ClipData {
                    text: String::from_utf8_lossy(&bytes).into_owned(),
                    is_uri_list: false,
                    cut: false,
                });
            }
        }
    }
    Err(Error::new("clipboard holds no text or files"))
}

fn xsel_read(selection: Selection) -> Result<ClipData> {
    let sel = if selection == Selection::Primary {
        "--primary"
    } else {
        "--clipboard"
    };
    let output = output_tool("xsel", &[sel, "--output"])?;
    if !output.status.success() {
        return Err(Error::new("clipboard is empty"));
    }
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    if text.is_empty() {
        return Err(Error::new("clipboard is empty"));
    }
    // xsel only has a single text target, so infer URI lists by content.
    let is_uri_list = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .all(|line| line.len() >= 5 && line[..5].eq_ignore_ascii_case("file:"));
    Ok(ClipData {
        text,
        is_uri_list,
        cut: false,
    })
}

// ---------------------------------------------------------------------------
// macOS (osascript)
// ---------------------------------------------------------------------------

/// Make an AppleScript string literal.
fn as_quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\" & linefeed & \""),
            '\r' => out.push_str("\" & return & \""),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

#[cfg(target_os = "macos")]
fn mac_cut_marker() -> PathBuf {
    let uid = unsafe { libc::getuid() };
    env::temp_dir().join(format!("fcopy-cut-{uid}.txt"))
}

#[cfg(target_os = "macos")]
fn mac_clear_cut_marker() {
    let _ = fs::remove_file(mac_cut_marker());
}

#[cfg(not(target_os = "macos"))]
fn mac_clear_cut_marker() {}

fn mac_copy_files(paths: &[PathBuf], cut: bool, selection: Selection) -> Result<()> {
    if selection == Selection::Primary {
        return Err(Error::new(
            "the primary selection is not available on macOS",
        ));
    }
    let items = if paths.len() == 1 {
        format!("(POSIX file {})", as_quote(&paths[0].to_string_lossy()))
    } else {
        let list = paths
            .iter()
            .map(|path| format!("(POSIX file {})", as_quote(&path.to_string_lossy())))
            .collect::<Vec<_>>()
            .join(", ");
        format!("{{{list}}}")
    };
    let script = format!("set the clipboard to {items}");
    run_tool("osascript", &["-e", &script], None, false)?;
    #[cfg(target_os = "macos")]
    {
        if cut {
            let _ = fs::write(mac_cut_marker(), uri_list_text(paths));
        } else {
            mac_clear_cut_marker();
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = cut;
    }
    Ok(())
}

fn mac_read(selection: Selection) -> Result<ClipData> {
    if selection == Selection::Primary {
        return Err(Error::new(
            "the primary selection is not available on macOS",
        ));
    }
    #[cfg(target_os = "macos")]
    if let Ok(marker) = fs::read_to_string(mac_cut_marker()) {
        if !marker.is_empty() {
            return Ok(ClipData {
                text: marker,
                is_uri_list: true,
                cut: true,
            });
        }
    }
    let output = output_tool("osascript", &["-e", "the clipboard as text"])?;
    if output.status.success() {
        let text = String::from_utf8_lossy(&output.stdout)
            .trim_end_matches('\n')
            .to_string();
        if text.is_empty() {
            return Err(Error::new("clipboard is empty"));
        }
        return Ok(ClipData {
            text,
            is_uri_list: false,
            cut: false,
        });
    }
    Err(Error::new("clipboard is empty or holds no text"))
}

// ---------------------------------------------------------------------------
// Windows (Win32 clipboard API)
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod win {
    use std::ffi::{c_void, OsStr, OsString};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};
    use std::ptr;
    use std::thread;
    use std::time::Duration;

    use super::{Error, Result, Selection};
    use crate::paths::path_to_file_uri;

    type Handle = *mut c_void;
    type Bool = i32;

    const CF_UNICODETEXT: u32 = 13;
    const CF_HDROP: u32 = 15;
    const GMEM_MOVEABLE: u32 = 0x0002;
    const DROPEFFECT_COPY: u32 = 1;
    const DROPEFFECT_MOVE: u32 = 2;

    #[link(name = "user32")]
    extern "system" {
        fn OpenClipboard(hwnd: Handle) -> Bool;
        fn CloseClipboard() -> Bool;
        fn EmptyClipboard() -> Bool;
        fn SetClipboardData(format: u32, mem: Handle) -> Handle;
        fn GetClipboardData(format: u32) -> Handle;
        fn RegisterClipboardFormatW(name: *const u16) -> u32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalAlloc(flags: u32, bytes: usize) -> Handle;
        fn GlobalLock(mem: Handle) -> *mut c_void;
        fn GlobalUnlock(mem: Handle) -> Bool;
        fn GlobalFree(mem: Handle) -> Handle;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn DragQueryFileW(drop: Handle, index: u32, buffer: *mut u16, size: u32) -> u32;
    }

    fn utf16_bytes(text: &str) -> Vec<u8> {
        let mut bytes = Vec::new();
        for unit in text.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes
    }

    fn wide_null(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn preferred_drop_effect_format() -> u32 {
        unsafe { RegisterClipboardFormatW(wide_null("Preferred DropEffect").as_ptr()) }
    }

    /// Allocate and hand a block to the clipboard. The clipboard owns it on success.
    unsafe fn set_block(format: u32, data: &[u8]) -> Result<()> {
        let handle = GlobalAlloc(GMEM_MOVEABLE, data.len().max(1));
        if handle.is_null() {
            return Err(Error::new("GlobalAlloc failed"));
        }
        let ptr = GlobalLock(handle) as *mut u8;
        if ptr.is_null() {
            GlobalFree(handle);
            return Err(Error::new("GlobalLock failed"));
        }
        if !data.is_empty() {
            ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len());
        }
        GlobalUnlock(handle);
        if SetClipboardData(format, handle).is_null() {
            GlobalFree(handle);
            return Err(Error::new("SetClipboardData failed"));
        }
        Ok(())
    }

    fn with_clipboard(f: impl FnOnce() -> Result<()>) -> Result<()> {
        unsafe {
            let mut opened = false;
            for _ in 0..10 {
                if OpenClipboard(ptr::null_mut()) != 0 {
                    opened = true;
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
            if !opened {
                return Err(Error::new("could not open the Windows clipboard"));
            }
            let result = f();
            CloseClipboard();
            result
        }
    }

    fn hdrop_payload(paths: &[PathBuf]) -> Vec<u8> {
        // DROPFILES header: pFiles=20, pt=(0,0), fNC=0, fWide=1, then a
        // double-NUL-terminated UTF-16LE list of paths.
        let mut names = String::new();
        for path in paths {
            names.push_str(&path.to_string_lossy());
            names.push('\0');
        }
        names.push('\0');
        let mut data = Vec::with_capacity(20 + names.len() * 2);
        data.extend_from_slice(&20u32.to_le_bytes());
        data.extend_from_slice(&0i32.to_le_bytes());
        data.extend_from_slice(&0i32.to_le_bytes());
        data.extend_from_slice(&0u32.to_le_bytes());
        data.extend_from_slice(&1u32.to_le_bytes());
        data.extend_from_slice(&utf16_bytes(&names));
        data
    }

    pub fn copy_files(paths: &[PathBuf], cut: bool, selection: Selection) -> Result<()> {
        if selection == Selection::Primary {
            return Err(Error::new(
                "the primary selection is not available on Windows",
            ));
        }
        let drop = hdrop_payload(paths);
        let effect = if cut {
            DROPEFFECT_MOVE
        } else {
            DROPEFFECT_COPY
        };
        with_clipboard(|| unsafe {
            EmptyClipboard();
            set_block(CF_HDROP, &drop)?;
            let format = preferred_drop_effect_format();
            if format != 0 {
                let _ = set_block(format, &effect.to_le_bytes());
            }
            Ok(())
        })
    }

    pub fn copy_text(text: &str, selection: Selection) -> Result<()> {
        if selection == Selection::Primary {
            return Err(Error::new(
                "the primary selection is not available on Windows",
            ));
        }
        let mut data = utf16_bytes(text);
        data.extend_from_slice(&[0, 0]);
        with_clipboard(|| unsafe {
            EmptyClipboard();
            set_block(CF_UNICODETEXT, &data)
        })
    }

    pub fn clear(selection: Selection) -> Result<()> {
        if selection == Selection::Primary {
            return Err(Error::new(
                "the primary selection is not available on Windows",
            ));
        }
        with_clipboard(|| unsafe {
            EmptyClipboard();
            Ok(())
        })
    }

    pub fn read_clip(selection: Selection) -> Result<super::ClipData> {
        if selection == Selection::Primary {
            return Err(Error::new(
                "the primary selection is not available on Windows",
            ));
        }
        unsafe {
            if OpenClipboard(ptr::null_mut()) == 0 {
                return Err(Error::new("could not open the Windows clipboard"));
            }
            let result = (|| -> Result<super::ClipData> {
                let drop = GetClipboardData(CF_HDROP);
                if !drop.is_null() {
                    let mut uris = Vec::new();
                    let mut index = 0u32;
                    loop {
                        let len = DragQueryFileW(drop, index, ptr::null_mut(), 0);
                        if len == 0 {
                            break;
                        }
                        let mut buf = vec![0u16; (len + 1) as usize];
                        DragQueryFileW(drop, index, buf.as_mut_ptr(), len + 1);
                        let path = PathBuf::from(OsString::from_wide(&buf[..len as usize]));
                        uris.push(path_to_file_uri(Path::new(&path)));
                        index += 1;
                    }
                    if !uris.is_empty() {
                        let mut text = uris.join("\r\n");
                        text.push_str("\r\n");
                        let mut cut = false;
                        let format = preferred_drop_effect_format();
                        if format != 0 {
                            let effect = GetClipboardData(format);
                            if !effect.is_null() {
                                let ptr = GlobalLock(effect) as *const u32;
                                if !ptr.is_null() {
                                    cut = ptr::read_unaligned(ptr) == DROPEFFECT_MOVE;
                                    GlobalUnlock(effect);
                                }
                            }
                        }
                        return Ok(super::ClipData {
                            text,
                            is_uri_list: true,
                            cut,
                        });
                    }
                }

                let text_handle = GetClipboardData(CF_UNICODETEXT);
                if !text_handle.is_null() {
                    let ptr = GlobalLock(text_handle) as *const u16;
                    if !ptr.is_null() {
                        let mut len = 0usize;
                        while *ptr.add(len) != 0 {
                            len += 1;
                        }
                        let slice = std::slice::from_raw_parts(ptr, len);
                        let text = OsString::from_wide(slice).to_string_lossy().into_owned();
                        GlobalUnlock(text_handle);
                        if text.is_empty() {
                            return Err(Error::new("clipboard is empty"));
                        }
                        return Ok(super::ClipData {
                            text,
                            is_uri_list: false,
                            cut: false,
                        });
                    }
                }
                Err(Error::new("clipboard is empty"))
            })();
            CloseClipboard();
            result
        }
    }

    #[allow(dead_code)]
    fn _os_str_wide_len(text: &OsStr) -> usize {
        text.encode_wide().count()
    }
}

#[cfg(not(windows))]
mod win {
    use std::path::PathBuf;

    use super::{Error, Result, Selection};

    fn unavailable() -> Error {
        Error::new("the Windows clipboard is only available on Windows")
    }

    fn no_primary(selection: Selection) -> Result<()> {
        if selection == Selection::Primary {
            Err(Error::new(
                "the primary selection is not available on Windows",
            ))
        } else {
            Ok(())
        }
    }

    pub fn copy_files(_paths: &[PathBuf], _cut: bool, selection: Selection) -> Result<()> {
        no_primary(selection)?;
        Err(unavailable())
    }

    pub fn copy_text(_text: &str, selection: Selection) -> Result<()> {
        no_primary(selection)?;
        Err(unavailable())
    }

    pub fn clear(selection: Selection) -> Result<()> {
        no_primary(selection)?;
        Err(unavailable())
    }

    pub fn read_clip(selection: Selection) -> Result<super::ClipData> {
        no_primary(selection)?;
        Err(unavailable())
    }
}
