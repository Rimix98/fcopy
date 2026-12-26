// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 rimix

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::IsTerminal;
use std::path::{Component, Path, PathBuf};

use crate::clipboard::{self, ClipData, Selection};
use crate::fsops::{
    execute_plan, modified_time, remove_any, resolve_target, ConflictPolicy, MergeMode,
    ReservedTarget, SkipReason, TargetPlan,
};
use crate::install;
use crate::paths;
use crate::util::{self, context, Error, Result};

#[derive(Clone, Debug)]
pub struct CopyRequest {
    pub files: Vec<OsString>,
    pub text: bool,
    pub cut: bool,
    pub append: bool,
    pub null: bool,
    pub stdin: bool,
    pub selection: Selection,
    pub dry_run: bool,
}

#[derive(Clone, Debug)]
pub struct PasteRequest {
    pub dest: OsString,
    pub policy: ConflictPolicy,
    pub backup_suffix: String,
    pub dry_run: bool,
    pub name: Option<OsString>,
    pub flatten: bool,
    pub keep_paths: bool,
    pub progress: bool,
    pub selection: Selection,
}

#[derive(Clone, Debug)]
pub struct InfoRequest {
    pub json: bool,
    pub selection: Selection,
}

// ---------------------------------------------------------------------------
// Copy / text / append
// ---------------------------------------------------------------------------

pub fn cmd_copy(req: &CopyRequest) -> Result<()> {
    let read_stdin =
        req.stdin || (req.text && req.files.is_empty() && !std::io::stdin().is_terminal());
    let mut inputs: Vec<OsString> = req.files.clone();
    if read_stdin {
        let piped = util::read_stdin_paths(req.null)
            .map_err(|err| Error::new(format!("cannot read stdin: {err}")))?;
        inputs.extend(piped);
    }

    let mut paths_to_copy = Vec::with_capacity(inputs.len());
    for name in &inputs {
        let path = paths::abs_path(Path::new(name))?;
        if !paths::exists_lex(&path) {
            return Err(Error::new(format!(
                "no such file or directory: {}",
                Path::new(name).display()
            )));
        }
        paths_to_copy.push(path);
    }

    if req.text {
        if paths_to_copy.is_empty() {
            return Err(Error::new(
                "no input files specified (pass FILE arguments or pipe paths on stdin)",
            ));
        }
        let joined = paths_to_copy
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("\n");
        if req.dry_run {
            if paths_to_copy.len() > 1 {
                outln!("would copy {} paths as text", paths_to_copy.len());
            } else {
                outln!("would copy path as text: {}", paths_to_copy[0].display());
            }
            return Ok(());
        }
        clipboard::copy_text(&joined, req.selection)?;
        if paths_to_copy.len() > 1 {
            outln!("Copied {} paths as text", paths_to_copy.len());
        } else {
            outln!("Copied path as text: {}", paths_to_copy[0].display());
        }
        return Ok(());
    }

    if paths_to_copy.is_empty() {
        return Err(Error::new("no input files specified"));
    }

    let mut items = paths_to_copy;
    let mut cut = req.cut;
    if req.append {
        match read_existing_for_edit(req.selection) {
            Ok(Some(existing)) => {
                let (text, is_uri_list, existing_cut) =
                    (existing.text, existing.is_uri_list, existing.cut);
                let existing_paths = paths::clipboard_paths(&text, is_uri_list)?;
                if existing_paths.is_empty()
                    || (!is_uri_list && !existing_paths.iter().any(|path| paths::exists_lex(path)))
                {
                    return Err(Error::new(
                        "the clipboard does not contain files to append to",
                    ));
                }
                if existing_cut {
                    cut = true;
                }
                let mut merged = existing_paths;
                for path in items {
                    if !merged
                        .iter()
                        .any(|known| known == &path || paths::is_same_file(&path, known))
                    {
                        merged.push(path);
                    }
                }
                items = merged;
            }
            Ok(None) => {}
            Err(err) => return Err(err),
        }
    }

    if req.dry_run {
        let verb = if cut { "cut" } else { "copy" };
        if items.len() == 1 {
            outln!("would {} to clipboard: {}", verb, items[0].display());
        } else {
            outln!("would {} {} items to clipboard", verb, items.len());
        }
        return Ok(());
    }

    clipboard::copy_files(&items, cut, req.selection)?;
    if cut {
        if items.len() == 1 {
            outln!("Cut to clipboard: {}", items[0].display());
        } else {
            outln!("Cut {} items to clipboard", items.len());
        }
    } else if items.len() == 1 {
        outln!("Copied to clipboard: {}", items[0].display());
    } else {
        outln!("Copied {} items to clipboard", items.len());
    }
    Ok(())
}

/// Read the clipboard for appending/removing. `Ok(None)` means empty clipboard.
fn read_existing_for_edit(selection: Selection) -> Result<Option<ClipData>> {
    match clipboard::read_clipboard(selection) {
        Ok(data) => {
            if data.text.trim().is_empty() {
                Ok(None)
            } else {
                Ok(Some(data))
            }
        }
        Err(err) => {
            let message = err.0.to_ascii_lowercase();
            if message.contains("clipboard is empty") || message.contains("holds no text") {
                Ok(None)
            } else {
                Err(err)
            }
        }
    }
}

// ---------------------------------------------------------------------------
// List
// ---------------------------------------------------------------------------

pub fn cmd_list(selection: Selection, null: bool) -> Result<()> {
    let data = clipboard::read_clipboard(selection)?;
    if data.text.trim().is_empty() {
        return Err(Error::new("clipboard is empty"));
    }
    let paths = paths::clipboard_paths(&data.text, data.is_uri_list)?;
    if paths.is_empty() || (!data.is_uri_list && !paths.iter().any(|path| paths::exists_lex(path)))
    {
        return Err(Error::new(
            "the clipboard does not contain any files (it holds plain text)",
        ));
    }
    if null {
        for path in &paths {
            let mut bytes = os_bytes(path.as_os_str());
            if !paths::exists_lex(path) {
                bytes.extend_from_slice(b"  (missing)");
            }
            bytes.push(0);
            util::print_out_raw(&bytes);
        }
    } else {
        for path in &paths {
            if paths::exists_lex(path) {
                outln!("{}", path.display());
            } else {
                outln!("{}  (missing)", path.display());
            }
        }
    }
    Ok(())
}

fn os_bytes(value: &OsStr) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        value.as_bytes().to_vec()
    }
    #[cfg(not(unix))]
    {
        value.to_string_lossy().as_bytes().to_vec()
    }
}

// ---------------------------------------------------------------------------
// Remove / clear
// ---------------------------------------------------------------------------

pub fn cmd_remove(
    files: &[OsString],
    selection: Selection,
    dry_run: bool,
    null: bool,
) -> Result<()> {
    if files.is_empty() {
        return Err(Error::new("--remove requires at least one FILE argument"));
    }
    let data = clipboard::read_clipboard(selection)?;
    if data.text.trim().is_empty() {
        return Err(Error::new("clipboard is empty"));
    }
    let current = paths::clipboard_paths(&data.text, data.is_uri_list)?;
    if current.is_empty()
        || (!data.is_uri_list && !current.iter().any(|path| paths::exists_lex(path)))
    {
        return Err(Error::new(
            "the clipboard does not contain any files (it holds plain text)",
        ));
    }

    let mut targets = Vec::with_capacity(files.len());
    for name in files {
        targets.push(paths::abs_path(Path::new(name))?);
    }

    let mut remaining = Vec::new();
    let mut removed = 0usize;
    for path in current {
        let matched = targets.iter().any(|target| {
            *target == path || (paths::exists_lex(&path) && paths::is_same_file(target, &path))
        });
        if matched {
            removed += 1;
        } else {
            remaining.push(path);
        }
    }
    if removed == 0 {
        return Err(Error::new("none of the given paths are on the clipboard"));
    }

    if dry_run {
        if null {
            let mut bytes = format!("would remove {removed}").into_bytes();
            bytes.push(0);
            util::print_out_raw(&bytes);
        } else {
            outln!("would remove {} item(s) from clipboard", removed);
        }
        return Ok(());
    }

    if remaining.is_empty() {
        clipboard::clear(selection)?;
    } else {
        clipboard::copy_files(&remaining, data.cut, selection)?;
    }
    if null {
        let mut bytes = format!("removed {removed}").into_bytes();
        bytes.push(0);
        util::print_out_raw(&bytes);
    } else if remaining.is_empty() {
        outln!("Removed {} item(s); clipboard cleared", removed);
    } else {
        outln!(
            "Removed {} item(s) from clipboard ({} remaining)",
            removed,
            remaining.len()
        );
    }
    Ok(())
}

pub fn cmd_clear(selection: Selection, dry_run: bool, null: bool) -> Result<()> {
    if dry_run {
        if null {
            util::print_out_raw(b"would clear\0");
        } else {
            outln!("would clear {}", selection.name());
        }
        return Ok(());
    }
    clipboard::clear(selection)?;
    if null {
        util::print_out_raw(b"cleared\0");
    } else if selection == Selection::Primary {
        outln!("Primary selection cleared");
    } else {
        outln!("Clipboard cleared");
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Paste
// ---------------------------------------------------------------------------

struct Job {
    source: PathBuf,
    root: PathBuf,
    plan: TargetPlan,
}

fn source_is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_dir())
        .unwrap_or(false)
}

fn flatten_files(root: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    let entries = context(
        fs::read_dir(root),
        format!("cannot read directory {}", root.display()),
    )?;
    let mut entries: Vec<_> = entries
        .collect::<std::io::Result<Vec<_>>>()
        .map_err(|err| Error::new(format!("cannot read directory {}: {err}", root.display())))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let file_type = context(entry.file_type(), format!("cannot stat {}", path.display()))?;
        if file_type.is_dir() {
            flatten_files(&path, out)?;
        } else {
            out.push(path);
        }
    }
    Ok(())
}

fn reserve_plan(reserved: &mut Vec<ReservedTarget>, source: &Path, plan: &TargetPlan) {
    if let TargetPlan::Copy { target, backup, .. } = plan {
        reserved.push(ReservedTarget {
            path: target.clone(),
            is_dir: source_is_real_dir(source),
            mtime: modified_time(source),
            source: source.to_path_buf(),
        });
        if let Some(backup) = backup {
            reserved.push(ReservedTarget {
                path: backup.clone(),
                is_dir: false,
                mtime: None,
                source: PathBuf::new(),
            });
        }
    }
}

fn skip_message(source: &Path, dest: &Path, plan: &TargetPlan) {
    if let TargetPlan::Skip { target, reason } = plan {
        match reason {
            SkipReason::AlreadyInDest => {
                errln!(
                    "fcopy: skipping {}: it is already in {}",
                    source.display(),
                    dest.display()
                );
            }
            SkipReason::Exists => {
                errln!(
                    "fcopy: skipping {}: {} already exists",
                    source.display(),
                    target.display()
                );
            }
            SkipReason::NotNewer => {
                errln!(
                    "fcopy: skipping {}: {} is newer or same age",
                    source.display(),
                    target.display()
                );
            }
        }
    }
}

fn validate_name(name: &OsStr) -> Result<OsString> {
    let path = Path::new(name);
    let mut components = path.components();
    let valid = matches!(components.next(), Some(Component::Normal(_)))
        && components.next().is_none()
        && name != ".";
    if !valid {
        return Err(Error::new(
            "--name must be a plain file name without path separators",
        ));
    }
    Ok(name.to_os_string())
}

fn dry_run_plan(source: &Path, plan: &TargetPlan) {
    let TargetPlan::Copy {
        target,
        mode,
        backup,
    } = plan
    else {
        return;
    };
    if let Some(backup) = backup {
        outln!("would back up {} -> {}", target.display(), backup.display());
    }
    let kind = if source_is_real_dir(source) {
        "folder"
    } else {
        "file"
    };
    match mode {
        MergeMode::Overwrite | MergeMode::Newer if paths::exists_lex(target) => {
            outln!(
                "would merge {} {} -> {} ({})",
                kind,
                source.display(),
                target.display(),
                if *mode == MergeMode::Overwrite {
                    "overwrite"
                } else {
                    "newer only"
                }
            );
        }
        _ if paths::exists_lex(target) && backup.is_none() => {
            outln!(
                "would overwrite {} with {}",
                target.display(),
                source.display()
            );
        }
        _ => {
            outln!(
                "would copy {} {} -> {}",
                kind,
                source.display(),
                target.display()
            );
        }
    }
}

fn cleanup_done(done: &[(PathBuf, bool, Option<PathBuf>)]) {
    for (target, preexisting, backup) in done.iter().rev() {
        if let Some(backup) = backup {
            if paths::exists_lex(backup) {
                let _ = remove_any(target);
                let _ = fs::rename(backup, target);
                continue;
            }
        }
        if !preexisting {
            let _ = remove_any(target);
        }
    }
}

pub fn cmd_paste(req: &PasteRequest) -> Result<()> {
    let data = clipboard::read_clipboard(req.selection)?;
    if data.text.trim().is_empty() {
        return Err(Error::new("clipboard is empty"));
    }
    let sources = paths::clipboard_paths(&data.text, data.is_uri_list)?;
    if sources.is_empty()
        || (!data.is_uri_list && !sources.iter().any(|path| paths::exists_lex(path)))
    {
        return Err(Error::new(
            "the clipboard does not contain any files (it holds plain text)",
        ));
    }

    if req.name.is_some() && (req.flatten || req.keep_paths) {
        return Err(Error::new(
            "--name cannot be combined with --flatten or --keep-paths",
        ));
    }
    if req.flatten && req.keep_paths {
        return Err(Error::new(
            "--flatten and --keep-paths are mutually exclusive",
        ));
    }
    let name = match req.name.as_deref() {
        Some(value) => Some(validate_name(value)?),
        None => None,
    };
    if name.is_some() && sources.len() != 1 {
        return Err(Error::new(
            "--name requires exactly one item on the clipboard",
        ));
    }

    let dest = paths::abs_path(Path::new(&req.dest))?;
    if dest.exists() && !dest.is_dir() {
        return Err(Error::new(format!("not a directory: {}", dest.display())));
    }
    if !req.dry_run {
        context(
            fs::create_dir_all(&dest),
            format!("cannot create directory {}", dest.display()),
        )?;
    }

    let common = if req.keep_paths {
        Some(
            paths::common_parent(&sources)
                .ok_or_else(|| Error::new("cannot determine common source directory"))?,
        )
    } else {
        None
    };

    let mut jobs: Vec<Job> = Vec::new();
    let mut reserved: Vec<ReservedTarget> = Vec::new();
    for src in &sources {
        if !paths::exists_lex(src) {
            errln!("fcopy: skipping missing file: {}", src.display());
            continue;
        }

        let src_is_dir = source_is_real_dir(src);
        if src_is_dir && (dest.starts_with(src) || paths::is_inside_or_same(&dest, src)) {
            errln!(
                "fcopy: skipping {}: destination is inside that folder",
                src.display()
            );
            continue;
        }

        if req.flatten && src_is_dir {
            let mut files = Vec::new();
            flatten_files(src, &mut files)?;
            for file in files {
                let Some(file_name) = file.file_name() else {
                    continue;
                };
                let wanted = dest.join(file_name);
                let plan =
                    resolve_target(&file, &wanted, req.policy, &req.backup_suffix, &reserved)?;
                skip_message(&file, &dest, &plan);
                reserve_plan(&mut reserved, &file, &plan);
                jobs.push(Job {
                    source: file,
                    root: src.clone(),
                    plan,
                });
            }
            continue;
        }

        let wanted = if let Some(name) = &name {
            dest.join(name)
        } else if let Some(common) = &common {
            match src.strip_prefix(common) {
                Ok(relative) if !relative.as_os_str().is_empty() => dest.join(relative),
                _ => {
                    let file_name = src.file_name().unwrap_or_else(|| OsStr::new("item"));
                    dest.join(file_name)
                }
            }
        } else {
            let file_name = match src.file_name() {
                Some(file_name) => file_name.to_os_string(),
                None => {
                    return Err(Error::new(format!(
                        "cannot determine a name for {}",
                        src.display()
                    )))
                }
            };
            dest.join(file_name)
        };
        let plan = resolve_target(src, &wanted, req.policy, &req.backup_suffix, &reserved)?;
        skip_message(src, &dest, &plan);
        reserve_plan(&mut reserved, src, &plan);
        jobs.push(Job {
            source: src.clone(),
            root: src.clone(),
            plan,
        });
    }

    if req.dry_run {
        for job in jobs
            .iter()
            .filter(|job| matches!(job.plan, TargetPlan::Copy { .. }))
        {
            dry_run_plan(&job.source, &job.plan);
        }
        let has_copy = jobs
            .iter()
            .any(|job| matches!(job.plan, TargetPlan::Copy { .. }));
        if data.cut && has_copy {
            let mut roots: Vec<PathBuf> = Vec::new();
            for job in &jobs {
                if matches!(job.plan, TargetPlan::Copy { .. })
                    && !roots.iter().any(|root| root == &job.root)
                {
                    roots.push(job.root.clone());
                }
            }
            for root in roots {
                outln!("would delete source {}", root.display());
            }
        }
        return Ok(());
    }

    let mut copied = 0usize;
    let mut done: Vec<(PathBuf, bool, Option<PathBuf>)> = Vec::new();
    let mut copied_roots: Vec<PathBuf> = Vec::new();
    // For `--cut`: whether every planned job from a source root was copied.
    // A root with skipped entries must never be deleted from the source.
    let mut root_complete: Vec<(PathBuf, bool)> = Vec::new();
    let mut note_root = |root: &Path, complete: bool| {
        if let Some(entry) = root_complete.iter_mut().find(|(path, _)| path == root) {
            entry.1 &= complete;
        } else {
            root_complete.push((root.to_path_buf(), complete));
        }
    };

    for job in jobs {
        let TargetPlan::Copy { target, backup, .. } = &job.plan else {
            if data.cut {
                note_root(&job.root, false);
            }
            continue;
        };
        let target = target.clone();
        let preexisting = paths::exists_lex(&target);
        let backup = backup.clone();
        match execute_plan(&job.source, &job.plan, req.progress, false) {
            Ok(outcome) if outcome.pasted => {
                done.push((target.clone(), preexisting, backup));
                copied += 1;
                copied_roots.push(job.root.clone());
                if data.cut {
                    note_root(&job.root, outcome.complete);
                }
                outln!("{}", target.display());
            }
            Ok(_) => {}
            Err(err) => {
                cleanup_done(&done);
                return Err(err);
            }
        }
    }

    if copied == 0 {
        return Err(Error::new("nothing was pasted"));
    }

    if data.cut {
        let complete_keys: Vec<&PathBuf> = root_complete
            .iter()
            .filter(|(_, complete)| *complete)
            .map(|(root, _)| root)
            .collect();
        let mut roots: Vec<PathBuf> = Vec::new();
        for root in copied_roots {
            if complete_keys.contains(&&root) && !roots.iter().any(|known| known == &root) {
                roots.push(root);
            }
        }
        for root in &roots {
            remove_any(root)?;
        }
        let mut remaining = Vec::new();
        for src in &sources {
            let moved = roots
                .iter()
                .any(|root| src == root || src.starts_with(root));
            if !moved {
                remaining.push(src.clone());
            }
        }
        if remaining.is_empty() {
            let _ = clipboard::clear(req.selection);
        } else {
            let _ = clipboard::copy_files(&remaining, false, req.selection);
        }
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// --info
// ---------------------------------------------------------------------------

fn py_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(text.len() + 2);
    out.push(quote);
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c == '\x7f' => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

fn json_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn describe_clipboard(selection: Selection) -> (String, Option<ClipData>) {
    let data = match clipboard::read_clipboard(selection) {
        Ok(value) => value,
        Err(err) => return (format!("nothing ({err})"), None),
    };
    let paths = paths::clipboard_paths(&data.text, data.is_uri_list).unwrap_or_default();
    if !paths.is_empty() {
        let names = paths
            .iter()
            .take(5)
            .map(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join(", ");
        let more = if paths.len() > 5 { ", …" } else { "" };
        let cut = if data.cut { " [cut]" } else { "" };
        return (
            format!("{} file(s): {}{}{}", paths.len(), names, more, cut),
            Some(data),
        );
    }

    let preview = data.text.split_whitespace().collect::<Vec<_>>().join(" ");
    if preview.is_empty() {
        return ("nothing".to_string(), Some(data));
    }
    let preview = if preview.chars().count() > 50 {
        format!("{}…", preview.chars().take(50).collect::<String>())
    } else {
        preview
    };
    (format!("text {}", py_repr(&preview)), Some(data))
}

pub fn cmd_info(req: &InfoRequest) -> Result<()> {
    let backend = clipboard::backend();
    let exe = install::current_exe().ok();
    let link = install::install_path()?;
    let link_state = match fs::symlink_metadata(&link) {
        Ok(meta) if meta.file_type().is_symlink() => {
            ("symlink", Some(install::resolve_link(&link)))
        }
        Ok(_) => ("regular", None),
        Err(_) => ("missing", None),
    };
    let on_path = util::which("fcopy");
    let (holds, clip_data) = if backend.is_some() {
        describe_clipboard(req.selection)
    } else {
        (String::new(), None)
    };

    if req.json {
        let backend_json = match backend {
            Some(backend) => format!(
                "{{\"name\": {}, \"tool\": {}}}",
                json_escape(backend.name()),
                json_escape(backend.tool_name())
            ),
            None => "null".to_string(),
        };
        let script_json = exe
            .as_ref()
            .map(|path| json_escape(&path.to_string_lossy()))
            .unwrap_or_else(|| "null".to_string());
        let link_target = link_state
            .1
            .as_ref()
            .map(|path| json_escape(&path.to_string_lossy()));
        let installed_json = match link_state.0 {
            "symlink" => format!(
                "{{\"state\": \"symlink\", \"path\": {}, \"target\": {}}}",
                json_escape(&link.to_string_lossy()),
                link_target.unwrap_or_else(|| "null".to_string())
            ),
            "regular" => format!(
                "{{\"state\": \"regular\", \"path\": {}}}",
                json_escape(&link.to_string_lossy())
            ),
            _ => format!(
                "{{\"state\": \"missing\", \"path\": {}}}",
                json_escape(&link.to_string_lossy())
            ),
        };
        let on_path_json = on_path
            .as_ref()
            .map(|path| json_escape(&path.to_string_lossy()))
            .unwrap_or_else(|| "null".to_string());
        let clipboard_json = if backend.is_some() {
            let paths_json = clip_data
                .as_ref()
                .map(|data| {
                    paths::clipboard_paths(&data.text, data.is_uri_list)
                        .unwrap_or_default()
                        .iter()
                        .map(|path| {
                            format!(
                                "{{\"path\": {}, \"exists\": {}}}",
                                json_escape(&path.to_string_lossy()),
                                paths::exists_lex(path)
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default();
            let cut = clip_data.as_ref().map(|data| data.cut).unwrap_or(false);
            format!(
                "{{\"holds\": {}, \"cut\": {}, \"files\": [{}]}}",
                json_escape(&holds),
                cut,
                paths_json
            )
        } else {
            "null".to_string()
        };
        outln!("{{");
        outln!("  \"name\": \"fcopy\",");
        outln!("  \"version\": {},", json_escape(env!("CARGO_PKG_VERSION")));
        outln!("  \"script\": {},", script_json);
        outln!("  \"backend\": {},", backend_json);
        outln!("  \"selection\": {},", json_escape(req.selection.name()));
        outln!("  \"installed\": {},", installed_json);
        outln!("  \"on_path\": {},", on_path_json);
        outln!("  \"clipboard\": {}", clipboard_json);
        outln!("}}");
        return Ok(());
    }

    outln!("fcopy {}", env!("CARGO_PKG_VERSION"));
    match exe {
        Some(exe) => outln!("  script:    {}", exe.display()),
        None => outln!("  script:    fcopy"),
    }
    match backend {
        Some(backend) => outln!("  clipboard: {} ({})", backend.name(), backend.tool_name()),
        None => outln!("  clipboard: none found — install wl-clipboard or xclip"),
    }
    match link_state.0 {
        "symlink" => outln!(
            "  installed: {} -> {}",
            link.display(),
            link_state.1.unwrap_or_default().display()
        ),
        "regular" => outln!("  installed: {} (regular file)", link.display()),
        _ => outln!("  installed: no (run `fcopy --install`)"),
    }
    match on_path {
        Some(path) => outln!("  on PATH:   {}", path.display()),
        None => outln!("  on PATH:   no"),
    }
    if backend.is_some() {
        outln!("  clipboard holds: {}", holds);
    }
    Ok(())
}
