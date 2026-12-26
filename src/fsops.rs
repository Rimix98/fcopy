// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 rimix

use std::ffi::OsString;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io;
#[cfg(target_os = "linux")]
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use filetime::FileTime;
#[cfg(unix)]
use std::collections::HashMap;

use crate::paths::{exists_lex, is_dir};
use crate::util::{context, Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictPolicy {
    Rename,
    Skip,
    Overwrite,
    Backup,
    Newer,
}

impl ConflictPolicy {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "rename" | "renumber" => Some(ConflictPolicy::Rename),
            "skip" | "ignore" => Some(ConflictPolicy::Skip),
            "overwrite" | "replace" | "force" => Some(ConflictPolicy::Overwrite),
            "backup" => Some(ConflictPolicy::Backup),
            "newer" | "update" => Some(ConflictPolicy::Newer),
            _ => None,
        }
    }
}

/// How `copy_tree` treats an existing destination directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeMode {
    /// Destination must not exist yet.
    Fresh,
    /// Merge and overwrite conflicting entries.
    Overwrite,
    /// Merge and only replace older entries.
    Newer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipReason {
    AlreadyInDest,
    Exists,
    NotNewer,
}

#[derive(Debug)]
pub enum TargetPlan {
    Skip {
        target: PathBuf,
        reason: SkipReason,
    },
    Copy {
        target: PathBuf,
        mode: MergeMode,
        backup: Option<PathBuf>,
    },
}

pub fn modified_time(path: &Path) -> Option<SystemTime> {
    fs::symlink_metadata(path)
        .ok()
        .and_then(|meta| meta.modified().ok())
}

fn source_is_dir(path: &Path) -> bool {
    // A symlink to a directory is copied as a symlink, not merged as a folder.
    fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_dir())
        .unwrap_or(false)
}

/// A target planned by an earlier job in the same paste, treated as already
/// present while building the rest of the plan.
#[derive(Clone, Debug)]
pub struct ReservedTarget {
    pub path: PathBuf,
    pub is_dir: bool,
    pub mtime: Option<SystemTime>,
    pub source: PathBuf,
}

/// Unique backup name for an existing target (`name~`, `name~1`, ...).
pub fn backup_path(target: &Path, suffix: &str, reserved: &[PathBuf]) -> Result<PathBuf> {
    let name = target
        .file_name()
        .ok_or_else(|| Error::new(format!("cannot back up {}", target.display())))?;
    #[cfg(unix)]
    let raw_base: OsString = {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        let mut base = name.as_bytes().to_vec();
        base.extend_from_slice(suffix.as_bytes());
        OsStringExt::from_vec(base)
    };
    #[cfg(not(unix))]
    let raw_base: OsString = {
        let mut base = OsString::from(name);
        base.push(suffix);
        base
    };
    let parent = target.parent().unwrap_or_else(|| Path::new(""));
    let taken =
        |candidate: &Path| exists_lex(candidate) || reserved.iter().any(|known| known == candidate);
    let first = parent.join(&raw_base);
    if !taken(&first) {
        return Ok(first);
    }
    for counter in 1..10_000u32 {
        let mut candidate = raw_base.clone();
        candidate.push(counter.to_string());
        let candidate = parent.join(candidate);
        if !taken(&candidate) {
            return Ok(candidate);
        }
    }
    Err(Error::new(format!(
        "cannot find a free backup name for {}",
        target.display()
    )))
}

/// Decide what to do with `wanted` for a paste conflict.
pub fn resolve_target(
    source: &Path,
    wanted: &Path,
    policy: ConflictPolicy,
    backup_suffix: &str,
    reserved: &[ReservedTarget],
) -> Result<TargetPlan> {
    let src_dir = source_is_dir(source);
    let disk_exists = exists_lex(wanted);
    let reserved_entry = reserved.iter().find(|entry| entry.path == wanted);
    let target_exists = disk_exists || reserved_entry.is_some();
    let same = target_exists
        && ((reserved_entry
            .map(|entry| entry.source == source)
            .unwrap_or(false))
            || (disk_exists && (wanted == source || crate::paths::is_same_file(source, wanted))));

    if same {
        match policy {
            ConflictPolicy::Rename => {
                let reserved_paths: Vec<PathBuf> =
                    reserved.iter().map(|entry| entry.path.clone()).collect();
                let target = crate::paths::unique_path_avoiding(wanted, &reserved_paths)?;
                return Ok(TargetPlan::Copy {
                    target,
                    mode: MergeMode::Fresh,
                    backup: None,
                });
            }
            _ => {
                return Ok(TargetPlan::Skip {
                    target: wanted.to_path_buf(),
                    reason: SkipReason::AlreadyInDest,
                });
            }
        }
    }

    if !target_exists {
        return Ok(TargetPlan::Copy {
            target: wanted.to_path_buf(),
            mode: MergeMode::Fresh,
            backup: None,
        });
    }

    let target_is_real_dir = if disk_exists {
        match fs::symlink_metadata(wanted) {
            Ok(meta) => meta.file_type().is_dir(),
            Err(_) => false,
        }
    } else {
        reserved_entry.map(|entry| entry.is_dir).unwrap_or(false)
    };
    let reserved_paths: Vec<PathBuf> = reserved.iter().map(|entry| entry.path.clone()).collect();

    match policy {
        ConflictPolicy::Rename => {
            let target = crate::paths::unique_path_avoiding(wanted, &reserved_paths)?;
            Ok(TargetPlan::Copy {
                target,
                mode: MergeMode::Fresh,
                backup: None,
            })
        }
        ConflictPolicy::Skip => Ok(TargetPlan::Skip {
            target: wanted.to_path_buf(),
            reason: SkipReason::Exists,
        }),
        ConflictPolicy::Overwrite => {
            if src_dir {
                if target_is_real_dir {
                    Ok(TargetPlan::Copy {
                        target: wanted.to_path_buf(),
                        mode: MergeMode::Overwrite,
                        backup: None,
                    })
                } else {
                    Err(Error::new(format!(
                        "cannot overwrite non-directory {} with a directory",
                        wanted.display()
                    )))
                }
            } else if target_is_real_dir {
                Err(Error::new(format!(
                    "cannot overwrite folder {} with a file (use --force carefully)",
                    wanted.display()
                )))
            } else {
                Ok(TargetPlan::Copy {
                    target: wanted.to_path_buf(),
                    mode: MergeMode::Fresh,
                    backup: None,
                })
            }
        }
        ConflictPolicy::Backup => {
            let backup = backup_path(wanted, backup_suffix, &reserved_paths)?;
            Ok(TargetPlan::Copy {
                target: wanted.to_path_buf(),
                mode: MergeMode::Fresh,
                backup: Some(backup),
            })
        }
        ConflictPolicy::Newer => {
            if src_dir {
                if target_is_real_dir {
                    Ok(TargetPlan::Copy {
                        target: wanted.to_path_buf(),
                        mode: MergeMode::Newer,
                        backup: None,
                    })
                } else {
                    Err(Error::new(format!(
                        "cannot overwrite non-directory {} with a directory",
                        wanted.display()
                    )))
                }
            } else if target_is_real_dir {
                Err(Error::new(format!(
                    "cannot overwrite folder {} with a file (use --force carefully)",
                    wanted.display()
                )))
            } else {
                let src_time = modified_time(source);
                let dst_time = reserved_entry
                    .and_then(|entry| entry.mtime)
                    .or_else(|| modified_time(wanted));
                let newer = match (src_time, dst_time) {
                    (Some(src), Some(dst)) => src > dst,
                    (Some(_), None) => true,
                    _ => false,
                };
                if newer {
                    Ok(TargetPlan::Copy {
                        target: wanted.to_path_buf(),
                        mode: MergeMode::Fresh,
                        backup: None,
                    })
                } else {
                    Ok(TargetPlan::Skip {
                        target: wanted.to_path_buf(),
                        reason: SkipReason::NotNewer,
                    })
                }
            }
        }
    }
}

/// Remove a file, symlink or directory tree without following symlinks.
pub fn remove_any(path: &Path) -> Result<()> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => {
            return Err(Error::new(format!(
                "cannot inspect {}: {err}",
                path.display()
            )))
        }
    };
    let result = if meta.file_type().is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    };
    context(result, format!("cannot remove {}", path.display()))
}

// ---------------------------------------------------------------------------
// Metadata preservation
// ---------------------------------------------------------------------------

fn copy_times(source: &Metadata, destination: &Path) -> io::Result<()> {
    let accessed = FileTime::from_last_access_time(source);
    let modified = FileTime::from_last_modification_time(source);
    filetime::set_file_times(destination, accessed, modified)
}

#[cfg(unix)]
fn copy_owner(source: &Metadata, destination: &Path, follow: bool) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    let Ok(cpath) = CString::new(destination.as_os_str().as_bytes()) else {
        return;
    };
    unsafe {
        let _ = libc::lchown(cpath.as_ptr(), source.uid(), source.gid());
        let _ = follow;
    }
}

#[cfg(not(unix))]
fn copy_owner(_source: &Metadata, _destination: &Path, _follow: bool) {}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn copy_xattrs(source: &Path, destination: &Path, symlink: bool) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let src = CString::new(source.as_os_str().as_bytes())?;
    let dst = CString::new(destination.as_os_str().as_bytes())?;
    unsafe {
        let size = if symlink {
            libc::llistxattr(src.as_ptr(), std::ptr::null_mut(), 0)
        } else {
            libc::listxattr(src.as_ptr(), std::ptr::null_mut(), 0)
        };
        if size <= 0 {
            return Ok(());
        }
        let mut names = vec![0u8; size as usize];
        let read = if symlink {
            libc::llistxattr(src.as_ptr(), names.as_mut_ptr() as *mut _, names.len())
        } else {
            libc::listxattr(src.as_ptr(), names.as_mut_ptr() as *mut _, names.len())
        };
        if read <= 0 {
            return Ok(());
        }
        names.truncate(read as usize);
        for raw_name in names.split(|&b| b == 0) {
            if raw_name.is_empty() {
                continue;
            }
            let Ok(name) = CString::new(raw_name) else {
                continue;
            };
            let value_size = if symlink {
                libc::lgetxattr(src.as_ptr(), name.as_ptr(), std::ptr::null_mut(), 0)
            } else {
                libc::getxattr(src.as_ptr(), name.as_ptr(), std::ptr::null_mut(), 0)
            };
            if value_size < 0 {
                continue;
            }
            let mut value = vec![0u8; value_size as usize];
            let got = if symlink {
                libc::lgetxattr(
                    src.as_ptr(),
                    name.as_ptr(),
                    value.as_mut_ptr() as *mut _,
                    value.len(),
                )
            } else {
                libc::getxattr(
                    src.as_ptr(),
                    name.as_ptr(),
                    value.as_mut_ptr() as *mut _,
                    value.len(),
                )
            };
            if got < 0 {
                continue;
            }
            // Best effort: unsupported namespaces, read-only security labels and
            // permission errors must not abort a copy.
            if symlink {
                let _ = libc::lsetxattr(
                    dst.as_ptr(),
                    name.as_ptr(),
                    value.as_ptr() as *const _,
                    got as usize,
                    0,
                );
            } else {
                let _ = libc::setxattr(
                    dst.as_ptr(),
                    name.as_ptr(),
                    value.as_ptr() as *const _,
                    got as usize,
                    0,
                );
            }
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn copy_xattrs(source: &Path, destination: &Path, symlink: bool) -> io::Result<()> {
    use std::ffi::{c_char, c_int, c_void, CString};
    use std::os::unix::ffi::OsStrExt;

    extern "C" {
        fn listxattr(path: *const c_char, buf: *mut c_char, size: usize, options: c_int) -> isize;
        fn getxattr(
            path: *const c_char,
            name: *const c_char,
            value: *mut c_void,
            size: usize,
            position: u32,
            options: c_int,
        ) -> isize;
        fn setxattr(
            path: *const c_char,
            name: *const c_char,
            value: *const c_void,
            size: usize,
            position: u32,
            options: c_int,
        ) -> c_int;
    }
    const XATTR_NOFOLLOW: c_int = 0x0001;

    let src = CString::new(source.as_os_str().as_bytes())?;
    let dst = CString::new(destination.as_os_str().as_bytes())?;
    let options = if symlink { XATTR_NOFOLLOW } else { 0 };
    unsafe {
        let size = listxattr(src.as_ptr(), std::ptr::null_mut(), 0, options);
        if size <= 0 {
            return Ok(());
        }
        let mut names = vec![0u8; size as usize];
        let read = listxattr(
            src.as_ptr(),
            names.as_mut_ptr() as *mut c_char,
            names.len(),
            options,
        );
        if read <= 0 {
            return Ok(());
        }
        names.truncate(read as usize);
        for raw_name in names.split(|&b| b == 0) {
            if raw_name.is_empty() {
                continue;
            }
            let Ok(name) = CString::new(raw_name) else {
                continue;
            };
            let value_size = getxattr(
                src.as_ptr(),
                name.as_ptr(),
                std::ptr::null_mut(),
                0,
                0,
                options,
            );
            if value_size < 0 {
                continue;
            }
            let mut value = vec![0u8; value_size as usize];
            let got = getxattr(
                src.as_ptr(),
                name.as_ptr(),
                value.as_mut_ptr() as *mut c_void,
                value.len(),
                0,
                options,
            );
            if got < 0 {
                continue;
            }
            let _ = setxattr(
                dst.as_ptr(),
                name.as_ptr(),
                value.as_ptr() as *const c_void,
                got as usize,
                0,
                0,
            );
        }
    }
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos")))]
fn copy_xattrs(_source: &Path, _destination: &Path, _symlink: bool) -> io::Result<()> {
    Ok(())
}

// ---------------------------------------------------------------------------
// Atomic file and symlink copies
// ---------------------------------------------------------------------------

fn temp_path(destination: &Path) -> Result<PathBuf> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let parent = destination.parent().unwrap_or_else(|| Path::new(""));
    let name = destination
        .file_name()
        .ok_or_else(|| Error::new(format!("invalid destination {}", destination.display())))?;
    #[cfg(unix)]
    {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        let mut bytes = b".fcopy-tmp-".to_vec();
        bytes.extend_from_slice(name.as_bytes());
        bytes.extend_from_slice(
            format!(
                "-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            )
            .as_bytes(),
        );
        Ok(parent.join(std::ffi::OsString::from_vec(bytes)))
    }
    #[cfg(not(unix))]
    {
        use std::ffi::OsString;
        let mut os = OsString::from(".fcopy-tmp-");
        os.push(name);
        os.push(format!(
            "-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        Ok(parent.join(os))
    }
}

#[cfg(target_os = "linux")]
fn try_reflink(source: &File, destination: &File) -> bool {
    use std::os::unix::io::AsRawFd;
    const FICLONE: u64 = 0x4004_9409;
    unsafe { libc::ioctl(destination.as_raw_fd(), FICLONE as _, source.as_raw_fd()) == 0 }
}

#[cfg(target_os = "macos")]
fn try_clonefile(source: &Path, destination: &Path) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    extern "C" {
        fn clonefile(
            src: *const std::ffi::c_char,
            dst: *const std::ffi::c_char,
            flags: u32,
        ) -> std::ffi::c_int;
    }
    let (Ok(src), Ok(dst)) = (
        CString::new(source.as_os_str().as_bytes()),
        CString::new(destination.as_os_str().as_bytes()),
    ) else {
        return false;
    };
    unsafe { clonefile(src.as_ptr(), dst.as_ptr(), 0) == 0 }
}

#[cfg(target_os = "linux")]
fn copy_range(input: &mut File, output: &mut File, offset: u64, length: u64) -> io::Result<()> {
    use std::os::unix::io::AsRawFd;

    let mut remaining = length;
    let mut in_off = offset as libc::off64_t;
    let mut out_off = offset as libc::off64_t;
    while remaining > 0 {
        let chunk = remaining.min(16 * 1024 * 1024) as usize;
        let n = unsafe {
            libc::copy_file_range(
                input.as_raw_fd(),
                &mut in_off,
                output.as_raw_fd(),
                &mut out_off,
                chunk,
                0,
            )
        };
        if n > 0 {
            remaining -= n as u64;
            continue;
        }
        if n == 0 {
            break;
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ENOSYS)
            || err.raw_os_error() == Some(libc::EXDEV)
            || err.raw_os_error() == Some(libc::EINVAL)
        {
            // Fall back to ordinary pread/pwrite for this and the rest.
            input.seek(SeekFrom::Start(in_off as u64))?;
            output.seek(SeekFrom::Start(out_off as u64))?;
            let mut buf = vec![0u8; 1024 * 1024];
            while remaining > 0 {
                let want = remaining.min(buf.len() as u64) as usize;
                let read = input.read(&mut buf[..want])?;
                if read == 0 {
                    break;
                }
                output.write_all(&buf[..read])?;
                remaining -= read as u64;
            }
            return Ok(());
        }
        if err.kind() == io::ErrorKind::Interrupted {
            continue;
        }
        return Err(err);
    }
    Ok(())
}

/// Copy file data, trying reflinks first and preserving holes on Linux.
fn copy_file_data(
    source: &Path,
    source_meta: &Metadata,
    _temp: &Path,
    temp_file: &mut File,
) -> io::Result<()> {
    #[cfg(not(target_os = "linux"))]
    let _ = source_meta;
    #[cfg(target_os = "macos")]
    {
        // clonefile needs the destination path to not exist yet.
        if try_clonefile(source, _temp) {
            return Ok(());
        }
    }
    #[cfg(target_os = "linux")]
    {
        let input = File::open(source)?;
        if try_reflink(&input, temp_file) {
            return Ok(());
        }
        drop(input);
    }

    #[cfg(target_os = "linux")]
    {
        use std::os::unix::io::AsRawFd;
        let mut input = File::open(source)?;
        let size = source_meta.len();
        const SEEK_DATA: libc::c_int = 3;
        const SEEK_HOLE: libc::c_int = 4;
        let mut offset = 0u64;
        let mut sparse_ok = true;
        while offset < size {
            let data =
                unsafe { libc::lseek(input.as_raw_fd(), offset as libc::off64_t, SEEK_DATA) };
            if data < 0 {
                let err = io::Error::last_os_error();
                if err.raw_os_error() == Some(libc::ENXIO) {
                    // Only a trailing hole remains.
                    break;
                }
                sparse_ok = false;
                break;
            }
            let data = data as u64;
            if data >= size {
                break;
            }
            let hole = unsafe { libc::lseek(input.as_raw_fd(), data as libc::off64_t, SEEK_HOLE) };
            if hole < 0 {
                sparse_ok = false;
                break;
            }
            let hole = (hole as u64).min(size);
            if hole > data {
                copy_range(&mut input, temp_file, data, hole - data)?;
            }
            offset = hole.max(data + 1);
        }
        if sparse_ok {
            temp_file.set_len(size)?;
            return Ok(());
        }
        // Retry as a plain copy after the sparse attempt failed.
        let mut input = File::open(source)?;
        temp_file.set_len(0)?;
        temp_file.seek(SeekFrom::Start(0))?;
        io::copy(&mut input, temp_file)?;
        Ok(())
    }

    #[cfg(not(target_os = "linux"))]
    {
        let mut input = File::open(source)?;
        io::copy(&mut input, temp_file)?;
        Ok(())
    }
}

/// Copy one non-directory entry (regular file or symlink), without following
/// symlinks, through a temporary file and atomic rename.
pub fn copy_entry(source: &Path, destination: &Path, progress: bool) -> Result<()> {
    if progress {
        crate::errln!("fcopy: copying {}", source.display());
    }
    let meta = context(
        fs::symlink_metadata(source),
        format!("cannot stat {}", source.display()),
    )?;

    if let Some(parent) = destination.parent() {
        if !parent.as_os_str().is_empty() {
            context(
                fs::create_dir_all(parent),
                format!("cannot create directory {}", parent.display()),
            )?;
        }
    }

    if meta.file_type().is_symlink() {
        let target = context(
            fs::read_link(source),
            format!("cannot read symlink {}", source.display()),
        )?;
        let temp = temp_path(destination)?;
        context(
            create_symlink(&target, &temp),
            format!(
                "cannot create symlink {} -> {}",
                temp.display(),
                target.display()
            ),
        )?;
        let linked = {
            copy_owner(&meta, &temp, false);
            let _ = copy_xattrs(source, &temp, true);
            #[cfg(unix)]
            {
                let atime = FileTime::from_last_access_time(&meta);
                let mtime = FileTime::from_last_modification_time(&meta);
                let _ = filetime::set_symlink_file_times(&temp, atime, mtime);
            }
            context(
                replace_file(&temp, destination),
                format!("cannot replace {}", destination.display()),
            )
        };
        if let Err(err) = linked {
            let _ = fs::remove_file(&temp);
            return Err(err);
        }
        return Ok(());
    }

    if !meta.is_file() {
        return Err(Error::new(format!(
            "unsupported file type: {}",
            source.display()
        )));
    }

    let temp = temp_path(destination)?;
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true);
    let mut temp_file = context(
        options.open(&temp),
        format!("cannot create temporary file {}", temp.display()),
    )?;

    let result = (|| -> Result<()> {
        context(
            copy_file_data(source, &meta, &temp, &mut temp_file),
            format!(
                "cannot copy {} to {}",
                source.display(),
                destination.display()
            ),
        )?;
        drop(temp_file);
        context(
            fs::set_permissions(&temp, meta.permissions()),
            format!("cannot set permissions on {}", destination.display()),
        )?;
        copy_owner(&meta, &temp, true);
        let _ = copy_xattrs(source, &temp, false);
        context(
            copy_times(&meta, &temp),
            format!("cannot set timestamps on {}", destination.display()),
        )?;
        context(
            replace_file(&temp, destination),
            format!("cannot replace {}", destination.display()),
        )
    })();

    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// Atomically rename `temp` over `destination`.
fn replace_file(temp: &Path, destination: &Path) -> io::Result<()> {
    #[cfg(not(unix))]
    {
        if let Ok(meta) = fs::symlink_metadata(destination) {
            if meta.file_type().is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::IsADirectory,
                    "destination is a directory",
                ));
            }
            fs::remove_file(destination)?;
        }
    }
    fs::rename(temp, destination)
}

#[cfg(unix)]
fn create_symlink(original: &Path, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(original, link)
}

#[cfg(windows)]
fn create_symlink(original: &Path, link: &Path) -> io::Result<()> {
    if fs::metadata(original)
        .map(|meta| meta.is_dir())
        .unwrap_or(false)
    {
        std::os::windows::fs::symlink_dir(original, link)
    } else {
        std::os::windows::fs::symlink_file(original, link)
    }
}

#[cfg(not(any(unix, windows)))]
fn create_symlink(_original: &Path, _link: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "symbolic links are not supported on this platform",
    ))
}

// ---------------------------------------------------------------------------
// Recursive directory copies
// ---------------------------------------------------------------------------

struct TreeState {
    progress: bool,
    complete: bool,
    #[cfg(unix)]
    hardlinks: HashMap<(u64, u64), PathBuf>,
}

impl TreeState {
    fn new(progress: bool) -> Self {
        Self {
            progress,
            complete: true,
            #[cfg(unix)]
            hardlinks: HashMap::new(),
        }
    }
}

#[cfg(unix)]
fn hardlink_try(
    state: &mut TreeState,
    _source: &Path,
    destination: &Path,
    meta: &Metadata,
) -> Result<bool> {
    use std::os::unix::fs::MetadataExt;

    if !meta.file_type().is_file() || meta.nlink() <= 1 {
        return Ok(false);
    }
    let key = (meta.dev(), meta.ino());
    if let Some(existing) = state.hardlinks.get(&key) {
        if !existing.exists() {
            state.hardlinks.insert(key, destination.to_path_buf());
            return Ok(false);
        }
        if let Some(parent) = destination.parent() {
            if !parent.as_os_str().is_empty() {
                context(
                    fs::create_dir_all(parent),
                    format!("cannot create directory {}", parent.display()),
                )?;
            }
        }
        if exists_lex(destination) && !is_dir(destination) {
            context(
                fs::remove_file(destination),
                format!("cannot replace {}", destination.display()),
            )?;
        }
        match fs::hard_link(existing, destination) {
            Ok(()) => return Ok(true),
            Err(_) => {
                state.hardlinks.insert(key, destination.to_path_buf());
                return Ok(false);
            }
        }
    }
    state.hardlinks.insert(key, destination.to_path_buf());
    Ok(false)
}

#[cfg(not(unix))]
fn hardlink_try(
    _state: &mut TreeState,
    _source: &Path,
    _destination: &Path,
    _meta: &Metadata,
) -> Result<bool> {
    Ok(false)
}

fn child_time_newer(source: &Path, destination: &Path) -> bool {
    match (modified_time(source), modified_time(destination)) {
        (Some(src), Some(dst)) => src > dst,
        (Some(_), None) => true,
        _ => false,
    }
}

/// Copy a directory tree. Returns whether every source entry was copied
/// (`false` when some entries were skipped by `--on-conflict=newer`).
pub fn copy_tree(
    source: &Path,
    destination: &Path,
    mode: MergeMode,
    progress: bool,
) -> Result<bool> {
    let mut state = TreeState::new(progress);
    copy_tree_inner(source, destination, mode, &mut state)?;
    Ok(state.complete)
}

fn copy_tree_inner(
    source: &Path,
    destination: &Path,
    mode: MergeMode,
    state: &mut TreeState,
) -> Result<()> {
    let source_meta = context(
        fs::metadata(source),
        format!("cannot stat {}", source.display()),
    )?;
    if !source_meta.is_dir() {
        return Err(Error::new(format!("not a directory: {}", source.display())));
    }
    if state.progress {
        crate::errln!("fcopy: copying {}", source.display());
    }

    let mut created = false;
    match fs::symlink_metadata(destination) {
        Ok(meta) if meta.file_type().is_dir() => match mode {
            MergeMode::Fresh => {
                return Err(Error::new(format!(
                    "destination already exists: {}",
                    destination.display()
                )));
            }
            MergeMode::Overwrite | MergeMode::Newer => {}
        },
        Ok(meta) => {
            if mode == MergeMode::Overwrite {
                remove_any(destination)?;
                context(
                    fs::create_dir(destination),
                    format!("cannot create directory {}", destination.display()),
                )?;
                created = true;
            } else if mode == MergeMode::Newer {
                if child_time_newer(source, destination) {
                    remove_any(destination)?;
                    context(
                        fs::create_dir(destination),
                        format!("cannot create directory {}", destination.display()),
                    )?;
                    created = true;
                } else {
                    state.complete = false;
                    return Ok(());
                }
            } else if meta.file_type().is_dir() {
                return Err(Error::new(format!(
                    "destination already exists: {}",
                    destination.display()
                )));
            } else {
                return Err(Error::new(format!(
                    "cannot overwrite non-directory {} with a directory",
                    destination.display()
                )));
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            context(
                fs::create_dir(destination),
                format!("cannot create directory {}", destination.display()),
            )?;
            created = true;
        }
        Err(err) => {
            return Err(Error::new(format!(
                "cannot inspect {}: {err}",
                destination.display()
            )));
        }
    }

    let result = (|| -> Result<()> {
        let entries = context(
            fs::read_dir(source),
            format!("cannot read directory {}", source.display()),
        )?;
        for entry in entries {
            let entry = context(entry, format!("cannot read directory {}", source.display()))?;
            let child_source = entry.path();
            let child_destination = destination.join(entry.file_name());
            let file_type = context(
                entry.file_type(),
                format!("cannot stat {}", child_source.display()),
            )?;
            if file_type.is_dir() {
                let child_mode = match mode {
                    MergeMode::Fresh => MergeMode::Fresh,
                    MergeMode::Overwrite => {
                        if exists_lex(&child_destination) && !is_dir(&child_destination) {
                            remove_any(&child_destination)?;
                        }
                        MergeMode::Overwrite
                    }
                    MergeMode::Newer => {
                        if exists_lex(&child_destination) && !is_dir(&child_destination) {
                            if child_time_newer(&child_source, &child_destination) {
                                remove_any(&child_destination)?;
                                MergeMode::Fresh
                            } else {
                                state.complete = false;
                                continue;
                            }
                        } else {
                            MergeMode::Newer
                        }
                    }
                };
                copy_tree_inner(&child_source, &child_destination, child_mode, state)?;
            } else {
                if match mode {
                    MergeMode::Newer => !child_time_newer(&child_source, &child_destination),
                    _ => false,
                } {
                    if mode == MergeMode::Newer {
                        state.complete = false;
                    }
                    continue;
                }
                if exists_lex(&child_destination)
                    && fs::symlink_metadata(&child_destination)
                        .map(|meta| meta.file_type().is_dir())
                        .unwrap_or(false)
                {
                    return Err(Error::new(format!(
                        "cannot overwrite folder {} with a file (use --force carefully)",
                        child_destination.display()
                    )));
                }
                let child_meta = context(
                    fs::symlink_metadata(&child_source),
                    format!("cannot stat {}", child_source.display()),
                )?;
                if !hardlink_try(state, &child_source, &child_destination, &child_meta)? {
                    copy_entry(&child_source, &child_destination, state.progress)?;
                }
            }
        }
        Ok(())
    })();

    if let Err(err) = result {
        if created {
            let _ = fs::remove_dir_all(destination);
        }
        return Err(err);
    }

    context(
        fs::set_permissions(destination, source_meta.permissions()),
        format!("cannot set permissions on {}", destination.display()),
    )?;
    copy_owner(&source_meta, destination, true);
    let _ = copy_xattrs(source, destination, false);
    context(
        copy_times(&source_meta, destination),
        format!("cannot set timestamps on {}", destination.display()),
    )?;
    Ok(())
}

/// Result of applying a target plan.
#[derive(Clone, Copy, Debug)]
pub struct ExecOutcome {
    /// Something was written to the destination.
    pub pasted: bool,
    /// Every source entry was copied (no entries skipped by `newer`).
    pub complete: bool,
}

/// Apply a resolved target plan, performing backup renames and parent creation.
pub fn execute_plan(
    source: &Path,
    plan: &TargetPlan,
    progress: bool,
    dry_run: bool,
) -> Result<ExecOutcome> {
    let TargetPlan::Copy {
        target,
        mode,
        backup,
    } = plan
    else {
        return Ok(ExecOutcome {
            pasted: false,
            complete: true,
        });
    };
    if dry_run {
        return Ok(ExecOutcome {
            pasted: true,
            complete: true,
        });
    }
    let mut moved_backup: Option<&PathBuf> = None;
    if let Some(backup) = backup {
        if exists_lex(target) {
            context(
                fs::rename(target, backup),
                format!(
                    "cannot back up {} to {}",
                    target.display(),
                    backup.display()
                ),
            )?;
            moved_backup = Some(backup);
        }
    }
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            if let Err(err) = context(
                fs::create_dir_all(parent),
                format!("cannot create directory {}", parent.display()),
            ) {
                if let Some(backup) = moved_backup {
                    let _ = fs::rename(backup, target);
                }
                return Err(err);
            }
        }
    }
    let result = if source_is_dir(source) {
        copy_tree(source, target, *mode, progress)
    } else {
        copy_entry(source, target, progress).map(|()| true)
    };
    match result {
        Ok(complete) => Ok(ExecOutcome {
            pasted: true,
            complete,
        }),
        Err(err) => {
            if let Some(backup) = moved_backup {
                let _ = remove_any(target);
                let _ = fs::rename(backup, target);
            }
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp_dir(label: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let path = env::temp_dir().join(format!(
            "fcopy-fsops-{}-{}-{}",
            std::process::id(),
            label,
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn set_mtime(path: &Path, seconds: i64) {
        filetime::set_file_mtime(path, FileTime::from_unix_time(seconds, 0)).unwrap();
    }

    #[test]
    fn copy_tree_merges_with_overwrite_and_newer() {
        let root = temp_dir("tree");
        let src = root.join("src");
        let dst = root.join("dst");
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::write(src.join("a.txt"), "a1").unwrap();
        fs::write(src.join("sub/b.txt"), "b1").unwrap();

        assert!(copy_tree(&src, &dst, MergeMode::Fresh, false).unwrap());
        assert_eq!(fs::read_to_string(dst.join("a.txt")).unwrap(), "a1");
        assert_eq!(fs::read_to_string(dst.join("sub/b.txt")).unwrap(), "b1");
        assert!(copy_tree(&src, &dst, MergeMode::Fresh, false).is_err());

        // Newer merge keeps a newer destination file and copies an older one.
        fs::write(src.join("a.txt"), "a-src-old").unwrap();
        set_mtime(&src.join("a.txt"), 1_000);
        set_mtime(&dst.join("a.txt"), 2_000);
        fs::write(src.join("sub/b.txt"), "b-src-new").unwrap();
        set_mtime(&src.join("sub/b.txt"), 3_000);
        set_mtime(&dst.join("sub/b.txt"), 2_000);
        assert!(!copy_tree(&src, &dst, MergeMode::Newer, false).unwrap());
        assert_eq!(fs::read_to_string(dst.join("a.txt")).unwrap(), "a1");
        assert_eq!(
            fs::read_to_string(dst.join("sub/b.txt")).unwrap(),
            "b-src-new"
        );

        // Once every source entry is newer, the copy is complete.
        fs::write(src.join("a.txt"), "a-src-new").unwrap();
        set_mtime(&src.join("a.txt"), 4_000);
        set_mtime(&src.join("sub/b.txt"), 5_000);
        assert!(copy_tree(&src, &dst, MergeMode::Newer, false).unwrap());
        assert_eq!(fs::read_to_string(dst.join("a.txt")).unwrap(), "a-src-new");

        // Overwrite merge replaces conflicting files and adds new ones.
        fs::write(src.join("a.txt"), "forced").unwrap();
        fs::write(src.join("extra.txt"), "extra").unwrap();
        assert!(copy_tree(&src, &dst, MergeMode::Overwrite, false).unwrap());
        assert_eq!(fs::read_to_string(dst.join("a.txt")).unwrap(), "forced");
        assert_eq!(fs::read_to_string(dst.join("extra.txt")).unwrap(), "extra");
        assert_eq!(
            fs::read_to_string(dst.join("sub/b.txt")).unwrap(),
            "b-src-new"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn resolve_target_handles_each_conflict_policy() {
        let root = temp_dir("resolve");
        let src = root.join("src.txt");
        let wanted = root.join("dest.txt");
        fs::write(&src, "source").unwrap();
        set_mtime(&src, 2_000);
        fs::write(&wanted, "dest").unwrap();
        set_mtime(&wanted, 1_000);

        let plan = resolve_target(&src, &wanted, ConflictPolicy::Rename, "~", &[]).unwrap();
        match plan {
            TargetPlan::Copy {
                target,
                mode,
                backup,
            } => {
                assert_eq!(target, root.join("dest (1).txt"));
                assert_eq!(mode, MergeMode::Fresh);
                assert!(backup.is_none());
            }
            other => panic!("unexpected plan: {other:?}"),
        }

        let plan = resolve_target(&src, &wanted, ConflictPolicy::Skip, "~", &[]).unwrap();
        assert!(matches!(
            plan,
            TargetPlan::Skip {
                reason: SkipReason::Exists,
                ..
            }
        ));

        let plan = resolve_target(&src, &wanted, ConflictPolicy::Backup, "~", &[]).unwrap();
        match plan {
            TargetPlan::Copy { target, backup, .. } => {
                assert_eq!(target, wanted);
                assert_eq!(backup.as_deref(), Some(root.join("dest.txt~").as_path()));
            }
            other => panic!("unexpected plan: {other:?}"),
        }

        let plan = resolve_target(&src, &wanted, ConflictPolicy::Newer, "~", &[]).unwrap();
        assert!(matches!(plan, TargetPlan::Copy { .. }));
        set_mtime(&wanted, 3_000);
        let plan = resolve_target(&src, &wanted, ConflictPolicy::Newer, "~", &[]).unwrap();
        assert!(matches!(
            plan,
            TargetPlan::Skip {
                reason: SkipReason::NotNewer,
                ..
            }
        ));

        let plan = resolve_target(&src, &wanted, ConflictPolicy::Overwrite, "~", &[]).unwrap();
        match plan {
            TargetPlan::Copy {
                target,
                mode,
                backup,
            } => {
                assert_eq!(target, wanted);
                // A single file is atomically replaced; only folder merges
                // need the Overwrite tree mode.
                assert_eq!(mode, MergeMode::Fresh);
                assert!(backup.is_none());
            }
            other => panic!("unexpected plan: {other:?}"),
        }

        // A source already in the destination is never backed up or treated as
        // newer; only `rename` makes a copy under a new name.
        let plan = resolve_target(&src, &src, ConflictPolicy::Skip, "~", &[]).unwrap();
        assert!(matches!(
            plan,
            TargetPlan::Skip {
                reason: SkipReason::AlreadyInDest,
                ..
            }
        ));
        let plan = resolve_target(&src, &src, ConflictPolicy::Rename, "~", &[]).unwrap();
        match plan {
            TargetPlan::Copy { target, .. } => assert_eq!(target, root.join("src (1).txt")),
            other => panic!("unexpected plan: {other:?}"),
        }
        let _ = fs::remove_dir_all(&root);
    }
}
