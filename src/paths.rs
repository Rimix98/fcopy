// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 rimix

use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::util::{Error, Result};

// ---------------------------------------------------------------------------
// Home directory and `~` expansion
// ---------------------------------------------------------------------------

pub fn home_dir() -> Option<PathBuf> {
    if let Some(home) = env::var_os("HOME") {
        if !home.is_empty() {
            return Some(PathBuf::from(home));
        }
    }
    #[cfg(unix)]
    unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if !pw.is_null() {
            let dir = (*pw).pw_dir;
            if !dir.is_null() {
                use std::os::unix::ffi::OsStringExt;
                let bytes = std::ffi::CStr::from_ptr(dir).to_bytes().to_vec();
                return Some(PathBuf::from(OsString::from_vec(bytes)));
            }
        }
    }
    #[cfg(windows)]
    {
        if let Some(profile) = env::var_os("USERPROFILE") {
            if !profile.is_empty() {
                return Some(PathBuf::from(profile));
            }
        }
        if let (Some(drive), Some(path)) = (env::var_os("HOMEDRIVE"), env::var_os("HOMEPATH")) {
            let mut joined = drive;
            joined.push(path);
            if !joined.is_empty() {
                return Some(PathBuf::from(joined));
            }
        }
    }
    None
}

#[cfg(unix)]
fn lookup_user_home(name: &[u8]) -> Option<Vec<u8>> {
    if name.is_empty() {
        return None;
    }
    let cname = std::ffi::CString::new(name).ok()?;
    unsafe {
        let pw = libc::getpwnam(cname.as_ptr());
        if pw.is_null() {
            return None;
        }
        let dir = (*pw).pw_dir;
        if dir.is_null() {
            return None;
        }
        Some(std::ffi::CStr::from_ptr(dir).to_bytes().to_vec())
    }
}

/// Python's `os.path.expanduser`: expand a leading `~` or `~user`.
pub fn expand_user(path: &Path) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};

        let bytes = path.as_os_str().as_bytes();
        if !bytes.starts_with(b"~") {
            return path.to_path_buf();
        }
        let slash = bytes.iter().position(|&b| b == b'/');
        let (prefix, rest) = match slash {
            Some(idx) => (&bytes[..idx], &bytes[idx..]),
            None => (bytes, &bytes[bytes.len()..]),
        };
        let home = if prefix == b"~" {
            home_dir().map(|p| p.as_os_str().as_bytes().to_vec())
        } else {
            lookup_user_home(&prefix[1..])
        };
        match home {
            Some(mut base) => {
                base.extend_from_slice(rest);
                PathBuf::from(OsString::from_vec(base))
            }
            None => path.to_path_buf(),
        }
    }
    #[cfg(not(unix))]
    {
        let text = path.to_string_lossy();
        if text == "~" {
            return home_dir().unwrap_or_else(|| path.to_path_buf());
        }
        if let Some(rest) = text.strip_prefix("~/").or_else(|| text.strip_prefix("~\\")) {
            if let Some(home) = home_dir() {
                return home.join(rest);
            }
        }
        path.to_path_buf()
    }
}

// ---------------------------------------------------------------------------
// Absolute paths and lexical normalization
// ---------------------------------------------------------------------------

/// Lexically normalize a path: remove `.` and resolve `..` without touching disk.
pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::RootDir => out.push(Component::RootDir.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                Some(Component::RootDir) | Some(Component::Prefix(_)) => {}
                _ => out.push(".."),
            },
            Component::Normal(part) => out.push(part),
        }
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

/// Python's `os.path.abspath(os.path.expanduser(path))`: absolute, without
/// resolving symlinks.
pub fn abs_path(input: &Path) -> Result<PathBuf> {
    let expanded = expand_user(input);
    let joined = if expanded.is_absolute() {
        expanded
    } else {
        let cwd = env::current_dir()
            .map_err(|err| Error::new(format!("cannot determine current directory: {err}")))?;
        cwd.join(expanded)
    };
    Ok(normalize(&joined))
}

pub fn exists_lex(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// Is this a directory, following symlinks? (Equivalent to `Path.is_dir`.)
pub fn is_dir(path: &Path) -> bool {
    fs::metadata(path)
        .map(|meta| meta.is_dir())
        .unwrap_or(false)
}

// ---------------------------------------------------------------------------
// file:// URIs
// ---------------------------------------------------------------------------

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn percent_encode(bytes: &[u8], safe_colon: bool) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(bytes.len());
    for &byte in bytes {
        let safe = byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/')
            || (safe_colon && byte == b':');
        if safe {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0f) as usize] as char);
        }
    }
    out
}

fn percent_decode(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_value(bytes[i + 1]), hex_value(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

/// RFC 8089 `file://` URI for an absolute local path (`Path.as_uri`).
pub fn path_to_file_uri(path: &Path) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;

        let bytes = path.as_os_str().as_bytes();
        format!("file://{}", percent_encode(bytes, false))
    }
    #[cfg(windows)]
    {
        let text = path.to_string_lossy().replace('\\', "/");
        if let Some(rest) = text.strip_prefix("//") {
            format!("file://{}", percent_encode(rest.as_bytes(), true))
        } else if text.starts_with('/') {
            format!("file://{}", percent_encode(text.as_bytes(), true))
        } else {
            format!("file:///{}", percent_encode(text.as_bytes(), true))
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let text = path.to_string_lossy();
        format!("file://{}", percent_encode(text.as_bytes(), false))
    }
}

/// Decode one line that starts with `file:` into a local path.
fn file_url_to_path(line: &str) -> Option<PathBuf> {
    let rest = &line[5..]; // the first five bytes are ASCII "file:"
    let authority;
    let raw_path;

    if let Some(after) = rest.strip_prefix("//") {
        let end = after.find(['/', '?', '#']).unwrap_or(after.len());
        authority = &after[..end];
        let remainder = &after[end..];
        if remainder.starts_with('/') {
            let path_end = remainder.find(['?', '#']).unwrap_or(remainder.len());
            raw_path = &remainder[..path_end];
        } else {
            raw_path = "";
        }
    } else {
        authority = "";
        let path_end = rest.find(['?', '#']).unwrap_or(rest.len());
        raw_path = &rest[..path_end];
    }

    if raw_path.is_empty() {
        return None;
    }

    let decoded_bytes = percent_decode(raw_path);
    let remote = !authority.is_empty() && !authority.eq_ignore_ascii_case("localhost");

    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;

        let mut bytes = Vec::new();
        if remote {
            bytes.extend_from_slice(b"//");
            bytes.extend_from_slice(authority.as_bytes());
        }
        bytes.extend_from_slice(&decoded_bytes);
        Some(PathBuf::from(OsString::from_vec(bytes)))
    }
    #[cfg(not(unix))]
    {
        let decoded = String::from_utf8_lossy(&decoded_bytes).into_owned();
        #[cfg(not(windows))]
        {
            if remote {
                Some(PathBuf::from(format!("//{authority}{decoded}")))
            } else {
                Some(PathBuf::from(decoded))
            }
        }
        #[cfg(windows)]
        {
            let mut local = decoded;
            if remote {
                let bytes = authority.as_bytes();
                if bytes.len() >= 2 && bytes[1] == b':' {
                    // file://c:/file -> c:/file
                    local = format!("{authority}{local}");
                } else {
                    local = format!("//{authority}{local}");
                }
            } else {
                let bytes = local.as_bytes();
                if bytes.len() >= 3
                    && bytes[0] == b'/'
                    && bytes[1].is_ascii_alphabetic()
                    && bytes[2] == b':'
                {
                    local = local[1..].to_string();
                }
            }
            Some(PathBuf::from(local.replace('/', "\\")))
        }
    }
}

/// Split text into lines the way Python's `str.splitlines()` does.
pub fn split_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0usize;
    let mut chars = text.char_indices().peekable();
    while let Some((idx, ch)) = chars.next() {
        let is_break = matches!(
            ch,
            '\n' | '\r'
                | '\u{0b}'
                | '\u{0c}'
                | '\u{1c}'
                | '\u{1d}'
                | '\u{1e}'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        );
        if is_break {
            lines.push(&text[start..idx]);
            if ch == '\r' && matches!(chars.peek(), Some(&(_, '\n'))) {
                chars.next();
            }
            start = chars.peek().map(|&(next, _)| next).unwrap_or(text.len());
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// Turn clipboard text into local paths.
///
/// Understands RFC 2483 `text/uri-list` as well as newline-separated plain
/// paths (when `is_uri_list` is false).
pub fn clipboard_paths(text: &str, is_uri_list: bool) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for raw in split_lines(text) {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let bytes = line.as_bytes();
        if bytes.len() >= 5 && bytes[..5].eq_ignore_ascii_case(b"file:") {
            if let Some(path) = file_url_to_path(line) {
                paths.push(path);
            }
        } else if !is_uri_list {
            paths.push(abs_path(Path::new(line))?);
        }
    }
    Ok(paths)
}

// ---------------------------------------------------------------------------
// Collision-free names and file identity
// ---------------------------------------------------------------------------

/// Split a file name into (stem, suffix) following Python 3.14's `Path.stem`
/// and `Path.suffix`.
#[cfg(any(not(unix), test))]
fn split_extension(name: &str) -> (&str, &str) {
    if let Some(idx) = name.rfind('.') {
        if idx > 0 {
            let prefix = &name[..idx];
            if !prefix.bytes().all(|b| b == b'.') {
                return (prefix, &name[idx..]);
            }
        }
    }
    (name, "")
}

/// Like `unique_path`, but also treats names in `reserved` as taken. This is
/// needed when several paste targets are planned before any file is written.
pub fn unique_path_avoiding(path: &Path, reserved: &[PathBuf]) -> Result<PathBuf> {
    let taken =
        |candidate: &Path| exists_lex(candidate) || reserved.iter().any(|known| known == candidate);
    if !taken(path) {
        return Ok(path.to_path_buf());
    }
    let name = path
        .file_name()
        .ok_or_else(|| Error::new(format!("cannot find a free name for {}", path.display())))?;
    let parent = path.parent().unwrap_or_else(|| Path::new(""));

    #[cfg(unix)]
    let candidates = {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};

        let bytes = name.as_bytes();
        let (stem, suffix) = split_extension_bytes(bytes);
        (1..10_000u32)
            .map(|counter| {
                let mut candidate = Vec::with_capacity(bytes.len() + 8);
                candidate.extend_from_slice(stem);
                candidate.extend_from_slice(format!(" ({counter})").as_bytes());
                candidate.extend_from_slice(suffix);
                parent.join(OsString::from_vec(candidate))
            })
            .collect::<Vec<_>>()
    };
    #[cfg(not(unix))]
    let candidates = {
        let name = name.to_string_lossy().into_owned();
        let (stem, suffix) = split_extension(&name);
        (1..10_000u32)
            .map(|counter| parent.join(format!("{stem} ({counter}){suffix}")))
            .collect::<Vec<_>>()
    };

    for candidate in candidates {
        if !taken(&candidate) {
            return Ok(candidate);
        }
    }
    Err(Error::new(format!(
        "cannot find a free name for {}",
        path.display()
    )))
}

#[cfg(unix)]
fn split_extension_bytes(name: &[u8]) -> (&[u8], &[u8]) {
    if let Some(idx) = name.iter().rposition(|&b| b == b'.') {
        if idx > 0 {
            let prefix = &name[..idx];
            if !prefix.iter().all(|&b| b == b'.') {
                return (prefix, &name[idx..]);
            }
        }
    }
    (name, b"")
}

/// Compare file identity, used by `--paste` to detect "already in destination".
pub fn is_same_file(source: &Path, target: &Path) -> bool {
    target.exists() && source.exists() && crate::util::same_file(source, target)
}

// ---------------------------------------------------------------------------
// Real paths, safety checks and shared ancestry
// ---------------------------------------------------------------------------

/// Canonicalize a path even when it (or part of it) does not exist yet.
///
/// Resolves symlinks in the existing prefix and keeps the remaining lexical
/// components. This is used for symlink-safe "destination inside source" checks.
pub fn real_path_allow_missing(path: &Path) -> PathBuf {
    let absolute = match abs_path(path) {
        Ok(value) => value,
        Err(_) => path.to_path_buf(),
    };
    if let Ok(canonical) = fs::canonicalize(&absolute) {
        return canonical;
    }
    let mut tail: Vec<OsString> = Vec::new();
    let mut cursor = absolute.as_path();
    loop {
        if let Some(name) = cursor.file_name() {
            tail.push(name.to_os_string());
        }
        let Some(parent) = cursor.parent() else {
            break;
        };
        if parent.as_os_str().is_empty() || parent == cursor {
            break;
        }
        if let Ok(canonical) = fs::canonicalize(parent) {
            let mut out = canonical;
            for part in tail.into_iter().rev() {
                out.push(part);
            }
            return normalize(&out);
        }
        cursor = parent;
    }
    normalize(&absolute)
}

/// Is `destination` the same as, or nested inside, `source` after resolving
/// symlinks in the existing prefix?
pub fn is_inside_or_same(destination: &Path, source: &Path) -> bool {
    let real_source = real_path_allow_missing(source);
    let real_destination = real_path_allow_missing(destination);
    real_destination.starts_with(&real_source)
}

/// Longest common ancestor directory of a set of paths, based on their parent
/// directories. Used by `--keep-paths`.
pub fn common_parent(paths: &[PathBuf]) -> Option<PathBuf> {
    if paths.is_empty() {
        return None;
    }
    let parents: Vec<Vec<Component<'_>>> = paths
        .iter()
        .map(|path| {
            path.parent()
                .unwrap_or_else(|| Path::new(""))
                .components()
                .collect()
        })
        .collect();
    let mut common = parents[0].clone();
    for parts in &parents[1..] {
        let limit = common.len().min(parts.len());
        let mut same = 0;
        while same < limit {
            if common[same] != parts[same] {
                break;
            }
            same += 1;
        }
        common.truncate(same);
    }
    let mut out = PathBuf::new();
    for component in common {
        out.push(component.as_os_str());
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_lexically() {
        assert_eq!(
            normalize(Path::new("/a/b/../c/./d")),
            PathBuf::from("/a/c/d")
        );
        assert_eq!(normalize(Path::new("/../../a")), PathBuf::from("/a"));
    }

    #[test]
    fn encodes_spaces_and_unicode() {
        let uri = path_to_file_uri(Path::new("/tmp/a b/файл.txt"));
        assert_eq!(uri, "file:///tmp/a%20b/%D1%84%D0%B0%D0%B9%D0%BB.txt");
    }

    #[test]
    fn splits_lines_like_python() {
        assert_eq!(split_lines("a\nb\r\nc\rd"), vec!["a", "b", "c", "d"]);
        assert_eq!(split_lines("a\n"), vec!["a"]);
        assert!(split_lines("").is_empty());
    }

    #[test]
    fn parses_uri_lists() {
        let paths = clipboard_paths(
            "# comment\r\nfile:///tmp/a%20b\r\nfile://localhost/tmp/c\r\nfile://host/tmp/d\r\nfile:relative\r\n",
            true,
        )
        .unwrap();
        assert_eq!(
            paths,
            vec![
                PathBuf::from("/tmp/a b"),
                PathBuf::from("/tmp/c"),
                PathBuf::from("//host/tmp/d"),
                PathBuf::from("relative"),
            ]
        );
    }

    #[test]
    fn extension_rules() {
        assert_eq!(split_extension(".bashrc"), (".bashrc", ""));
        assert_eq!(split_extension("archive.tar.gz"), ("archive.tar", ".gz"));
        assert_eq!(split_extension("foo."), ("foo", "."));
        assert_eq!(split_extension("..foo"), ("..foo", ""));
    }

    #[cfg(unix)]
    #[test]
    fn uri_roundtrips_arbitrary_bytes() {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};

        // Deterministic xorshift generator: property-style coverage of every
        // byte value, including newlines, spaces, `%`, `#`, `?`, NUL and
        // invalid UTF-8, at the beginning/end of a path.
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for len in 0..=48 {
            for _ in 0..16 {
                let bytes: Vec<u8> = (0..len).map(|_| (next() & 0xff) as u8).collect();
                let mut full = b"/tmp/fcopy-".to_vec();
                full.extend_from_slice(&bytes);
                let path = PathBuf::from(OsString::from_vec(full));
                let uri = path_to_file_uri(&path);
                assert!(uri.starts_with("file:///tmp/fcopy-"));
                assert!(!uri.contains(['\n', '\r', ' ']), "raw delimiter in {uri}");
                let parsed = clipboard_paths(&format!("{uri}\r\n"), true).unwrap();
                assert_eq!(parsed.len(), 1);
                assert_eq!(
                    parsed[0].as_os_str().as_bytes(),
                    path.as_os_str().as_bytes()
                );
            }
        }
    }

    #[test]
    fn unique_names_skip_existing_and_reserved() {
        use std::fs;

        let dir = std::env::temp_dir().join(format!("fcopy-paths-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("photo.jpg"), b"").unwrap();
        fs::write(dir.join("photo (1).jpg"), b"").unwrap();
        let first = unique_path_avoiding(&dir.join("photo.jpg"), &[]).unwrap();
        assert_eq!(first, dir.join("photo (2).jpg"));
        let reserved = vec![dir.join("photo (2).jpg"), dir.join("photo (3).jpg")];
        let second = unique_path_avoiding(&dir.join("photo.jpg"), &reserved).unwrap();
        assert_eq!(second, dir.join("photo (4).jpg"));
        // A name that does not exist yet is returned unchanged.
        let unused = dir.join("fresh.tar.gz");
        assert_eq!(
            unique_path_avoiding(&unused, &[dir.join("other")]).unwrap(),
            unused
        );
        #[cfg(unix)]
        {
            // Newlines are legal in Unix names, but not on Windows.
            let weird = dir.join("weird\nname.txt");
            fs::write(&weird, b"").unwrap();
            assert_eq!(
                unique_path_avoiding(&weird, &[]).unwrap(),
                dir.join("weird\nname (1).txt")
            );
        }
        // APFS rejects non-UTF-8 names, so only exercise raw bytes on Linux.
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::ffi::{OsStrExt, OsStringExt};

            let weird = dir.join(OsString::from_vec(b"caf\xe9".to_vec()));
            fs::write(&weird, b"").unwrap();
            let next = unique_path_avoiding(&weird, &[]).unwrap();
            let mut expected = format!("{}/", dir.display()).into_bytes();
            expected.extend_from_slice(b"caf\xe9 (1)");
            assert_eq!(next.as_os_str().as_bytes(), expected);
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
