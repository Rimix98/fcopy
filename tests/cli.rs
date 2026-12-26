// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 rimix

#![cfg(unix)]

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

const BIN: &str = env!("CARGO_BIN_EXE_fcopy");

const POSIX_BLOCK: &str = "# >>> fcopy >>>\ncase \":$PATH:\" in\n  *\":$HOME/.local/bin:\"*) ;;\n  *) export PATH=\"$HOME/.local/bin:$PATH\" ;;\nesac\n# <<< fcopy <<<\n";
const FISH_BLOCK: &str = "# >>> fcopy >>>\nfish_add_path \"$HOME/.local/bin\"\n# <<< fcopy <<<\n";

const FAKE_WL_COPY: &str = r#"#!/bin/sh
sel="$FCOPY_CLIP"; t="text/plain;charset=utf-8"; mode=write
while [ $# -gt 0 ]; do
  case "$1" in
    --primary) sel="$FCOPY_CLIP.primary" ;;
    --type) shift; t="$1" ;;
    --clear) mode=clear ;;
  esac
  shift
done
if [ "$mode" = clear ]; then rm -f "$sel" "$sel.type"; exit 0; fi
printf '%s' "$t" > "$sel.type"
cat > "$sel"
"#;

const FAKE_WL_PASTE: &str = r#"#!/bin/sh
sel="$FCOPY_CLIP"; list=0; want=""
while [ $# -gt 0 ]; do
  case "$1" in
    --primary) sel="$FCOPY_CLIP.primary" ;;
    --list-types) list=1 ;;
    --no-newline) ;;
    --type) shift; want="$1" ;;
  esac
  shift
done
if [ "$list" = 1 ]; then
  [ -f "$sel.type" ] || exit 1
  cat "$sel.type"; echo
  exit 0
fi
if [ -n "$want" ]; then
  have=$(cat "$sel.type" 2>/dev/null)
  if [ "$want" != "$have" ]; then echo "no such type" >&2; exit 1; fi
  cat "$sel"
  exit 0
fi
[ -f "$sel" ] || exit 1
cat "$sel"
"#;

const FAKE_XCLIP: &str = r#"#!/bin/sh
out=0; t=""; sel="$FCOPY_CLIP"
while [ $# -gt 0 ]; do
  case "$1" in
    -selection) shift; [ "$1" = "primary" ] && sel="$FCOPY_CLIP.primary" ;;
    -o) out=1 ;;
    -t) shift; t="$1" ;;
  esac
  shift
done
if [ "$out" = 1 ]; then
  if [ "$t" = "TARGETS" ]; then
    printf 'TARGETS\n'
    cat "$sel.type" 2>/dev/null
    echo
    exit 0
  fi
  have=$(cat "$sel.type" 2>/dev/null)
  [ "$t" = "$have" ] || exit 1
  cat "$sel"; exit 0
fi
[ -n "$t" ] || t="text/plain"
printf '%s' "$t" > "$sel.type"
cat > "$sel"
"#;

const FAKE_XSEL: &str = r#"#!/bin/sh
sel="$FCOPY_CLIP"; mode=""
while [ $# -gt 0 ]; do
  case "$1" in
    --primary) sel="$FCOPY_CLIP.primary" ;;
    --clipboard) sel="$FCOPY_CLIP" ;;
    --input) mode=input ;;
    --output) mode=output ;;
    --clear) mode=clear ;;
  esac
  shift
done
case "$mode" in
  input) cat > "$sel" ;;
  output) [ -f "$sel" ] || exit 1; cat "$sel" ;;
  clear) rm -f "$sel" ;;
  *) exit 2 ;;
esac
"#;

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let path = env::temp_dir().join(format!(
            "fcopy-it-{}-{}-{}",
            std::process::id(),
            label,
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        // Resolve /var -> /private/var on macOS (and similar symlinked temp
        // directories) so output matches the canonical paths fcopy prints.
        let path = fs::canonicalize(&path).unwrap();
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn write_exe(path: &Path, content: &str) {
    fs::write(path, content).unwrap();
    let mut perms = fs::metadata(path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms).unwrap();
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

struct TestEnv {
    root: TempDir,
    work: PathBuf,
    home: PathBuf,
    bin: PathBuf,
    clip: PathBuf,
}

impl TestEnv {
    fn new(label: &str) -> Self {
        let root = TempDir::new(label);
        let work = root.path.join("work");
        let home = root.path.join("home");
        let bin = root.path.join("bin");
        fs::create_dir_all(&work).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&bin).unwrap();
        write_exe(&bin.join("wl-copy"), FAKE_WL_COPY);
        write_exe(&bin.join("wl-paste"), FAKE_WL_PASTE);
        let clip = root.path.join("clip");
        Self {
            root,
            work,
            home,
            bin,
            clip,
        }
    }

    fn fixture(&self) {
        fs::write(self.work.join("a.txt"), "hello\n").unwrap();
        fs::create_dir_all(self.work.join("dir sp/sub")).unwrap();
        fs::write(self.work.join("dir sp/sub/b.txt"), "nested\n").unwrap();
        symlink("a.txt", self.work.join("link")).unwrap();
        symlink("missing", self.work.join("broken")).unwrap();
    }

    fn path_env(&self) -> String {
        format!("{}:/usr/bin:/bin", self.bin.display())
    }

    fn base_command(&self, program: &OsStr, cwd: &Path) -> Command {
        let mut command = Command::new(program);
        command
            .current_dir(cwd)
            .env("PATH", self.path_env())
            .env("WAYLAND_DISPLAY", "wayland-test")
            .env_remove("DISPLAY")
            .env("FCOPY_CLIP", &self.clip)
            .env("FCOPY_CONFIG", "")
            .env("FCOPY_BACKEND", "wayland")
            .env_remove("FCOPY_ON_CONFLICT")
            .env_remove("FCOPY_BACKUP_SUFFIX")
            .env_remove("FCOPY_PRIMARY")
            .env_remove("FCOPY_INSTALL_DIR")
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_BIN_HOME")
            .env("HOME", &self.home)
            .env("SHELL", "/bin/bash");
        command
    }

    fn run_in(&self, cwd: &Path, args: &[&str]) -> Output {
        self.base_command(OsStr::new(BIN), cwd)
            .args(args)
            .output()
            .unwrap()
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_in(&self.work, args)
    }

    #[cfg(target_os = "linux")]
    fn run_os(&self, args: &[&OsStr]) -> Output {
        let mut command = self.base_command(OsStr::new(BIN), &self.work);
        command.args(args);
        command.output().unwrap()
    }

    fn run_with_stdin(&self, args: &[&str], input: &[u8]) -> Output {
        use std::io::Write;
        let mut child = self
            .base_command(OsStr::new(BIN), &self.work)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input).unwrap();
        child.wait_with_output().unwrap()
    }

    fn set_clipboard(&self, text: &str, mime: &str) {
        fs::write(&self.clip, text).unwrap();
        fs::write(self.clip.with_extension("type"), mime).unwrap();
    }

    fn clipboard(&self) -> String {
        fs::read_to_string(&self.clip).unwrap()
    }
}

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn help_version_and_cli_errors() {
    let env = TestEnv::new("cli");

    let help = env.run(&["--help"]);
    assert!(help.status.success());
    let text = stdout(&help);
    assert!(text.starts_with("usage: fcopy [-h] [-t]"));
    assert!(text.contains("Copy files to the clipboard as real files"));
    assert!(text.contains("examples:\n  fcopy report.pdf photo.png"));
    assert!(text.ends_with("add fcopy to PATH (~/.local/bin + shell rc)\n"));

    // No arguments also prints help.
    let no_args = env.run(&[]);
    assert!(no_args.status.success());
    assert_eq!(stdout(&no_args), text);

    let version = env.run(&["-V"]);
    assert!(version.status.success());
    assert_eq!(stdout(&version), "fcopy 1.0.0\n");

    let bad_list = env.run(&["--list", "foo"]);
    assert_eq!(bad_list.status.code(), Some(1));
    assert_eq!(
        stderr(&bad_list),
        "fcopy: error: --list does not take FILE arguments\n"
    );

    let exclusive = env.run(&["-l", "-p"]);
    assert_eq!(exclusive.status.code(), Some(2));
    assert!(stderr(&exclusive).starts_with("usage: fcopy [-h]"));
    assert!(stderr(&exclusive)
        .contains("fcopy: error: argument -p/--paste: not allowed with argument -l/--list"));

    let ambiguous = env.run(&["--in"]);
    assert_eq!(ambiguous.status.code(), Some(2));
    assert!(stderr(&ambiguous)
        .contains("fcopy: error: ambiguous option: --in could match --install, --info"));

    let explicit = env.run(&["--text=1"]);
    assert_eq!(explicit.status.code(), Some(2));
    assert!(stderr(&explicit)
        .contains("fcopy: error: argument -t/--text: ignored explicit argument '1'"));

    let force = env.run(&["--force"]);
    assert_eq!(force.status.code(), Some(1));
    assert_eq!(
        stderr(&force),
        "fcopy: error: --force only works together with --paste\n"
    );

    let info = env.run(&["-i", "-t"]);
    assert_eq!(info.status.code(), Some(1));
    assert_eq!(
        stderr(&info),
        "fcopy: error: --info cannot be combined with other options\n"
    );

    let install_files = env.run(&["--install", "file"]);
    assert_eq!(install_files.status.code(), Some(1));
    assert_eq!(
        stderr(&install_files),
        "fcopy: error: --install does not take FILE arguments\n"
    );

    let unknown = env.run(&["--bogus"]);
    assert_eq!(unknown.status.code(), Some(2));
    assert!(stderr(&unknown).contains("fcopy: error: unrecognized arguments: --bogus"));

    let missing = env.run(&["does-not-exist"]);
    assert_eq!(missing.status.code(), Some(1));
    assert_eq!(
        stderr(&missing),
        "fcopy: error: no such file or directory: does-not-exist\n"
    );
}

#[test]
fn copy_list_and_paste_roundtrip() {
    let env = TestEnv::new("roundtrip");
    env.fixture();

    // Make permissions non-default so we can verify they are preserved.
    fs::set_permissions(env.work.join("a.txt"), fs::Permissions::from_mode(0o640)).unwrap();
    fs::set_permissions(env.work.join("dir sp"), fs::Permissions::from_mode(0o750)).unwrap();

    let copy = env.run(&["a.txt", "dir sp", "link"]);
    assert!(copy.status.success(), "stderr: {}", stderr(&copy));
    assert_eq!(stdout(&copy), "Copied 3 items to clipboard\n");
    assert_eq!(
        fs::read_to_string(env.clip.with_extension("type")).unwrap(),
        "text/uri-list"
    );
    let work = env.work.display().to_string();
    assert_eq!(
        env.clipboard(),
        format!(
            "file://{}/a.txt\r\nfile://{}/dir%20sp\r\nfile://{}/link\r\n",
            work, work, work
        )
    );

    let list = env.run(&["-l"]);
    assert!(list.status.success(), "stderr: {}", stderr(&list));
    assert_eq!(
        stdout(&list),
        format!("{work}/a.txt\n{work}/dir sp\n{work}/link\n")
    );

    // Single-file copy message.
    let copy_one = env.run(&["a.txt"]);
    assert!(copy_one.status.success());
    assert_eq!(
        stdout(&copy_one),
        format!("Copied to clipboard: {work}/a.txt\n")
    );
    // Restore the three-item clipboard.
    assert!(env.run(&["a.txt", "dir sp", "link"]).status.success());

    let dest = env.root.path.join("dest");
    let dest_str = dest.to_str().unwrap();
    let paste = env.run(&["-p", dest_str]);
    assert!(paste.status.success(), "stderr: {}", stderr(&paste));
    assert_eq!(
        stdout(&paste),
        format!("{0}/a.txt\n{0}/dir sp\n{0}/link\n", dest.display())
    );
    assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), "hello\n");
    assert_eq!(
        fs::read_to_string(dest.join("dir sp/sub/b.txt")).unwrap(),
        "nested\n"
    );
    assert_eq!(mode(&dest.join("a.txt")), 0o640);
    assert_eq!(mode(&dest.join("dir sp")), 0o750);
    let link_meta = fs::symlink_metadata(dest.join("link")).unwrap();
    assert!(link_meta.file_type().is_symlink());
    assert_eq!(
        fs::read_link(dest.join("link")).unwrap(),
        PathBuf::from("a.txt")
    );

    // Paste again without --force: names get " (1)".
    let paste_again = env.run(&["-p", dest_str]);
    assert!(
        paste_again.status.success(),
        "stderr: {}",
        stderr(&paste_again)
    );
    assert_eq!(
        stdout(&paste_again),
        format!(
            "{0}/a (1).txt\n{0}/dir sp (1)\n{0}/link (1)\n",
            dest.display()
        )
    );
    assert_eq!(
        fs::read_to_string(dest.join("a (1).txt")).unwrap(),
        "hello\n"
    );
    assert_eq!(
        fs::read_to_string(dest.join("dir sp (1)/sub/b.txt")).unwrap(),
        "nested\n"
    );

    // --force overwrites the file and merges into the existing folder.
    fs::write(env.work.join("a.txt"), "changed\n").unwrap();
    fs::write(dest.join("dir sp/surplus.txt"), "keep me\n").unwrap();
    let forced = env.run(&["-p", dest_str, "--force"]);
    assert!(forced.status.success(), "stderr: {}", stderr(&forced));
    assert_eq!(
        stdout(&forced),
        format!("{0}/a.txt\n{0}/dir sp\n{0}/link\n", dest.display())
    );
    assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), "changed\n");
    assert_eq!(
        fs::read_to_string(dest.join("dir sp/surplus.txt")).unwrap(),
        "keep me\n"
    );
    assert_eq!(
        fs::read_to_string(dest.join("dir sp/sub/b.txt")).unwrap(),
        "nested\n"
    );
}

#[test]
fn paste_handles_same_files_conflicts_and_subfolders() {
    let env = TestEnv::new("conflicts");
    env.fixture();

    assert!(env.run(&["a.txt", "dir sp"]).status.success());

    // Pasting into the source folder duplicates files by default.
    let same = env.run(&["-p", "."]);
    assert!(same.status.success(), "stderr: {}", stderr(&same));
    assert_eq!(
        stdout(&same),
        format!("{0}/a (1).txt\n{0}/dir sp (1)\n", env.work.display())
    );
    assert!(env.work.join("a (1).txt").exists());
    assert!(env.work.join("dir sp (1)/sub/b.txt").exists());

    // With --force the identical files are skipped, and nothing is pasted.
    let same_forced = env.run(&["-p", ".", "--force"]);
    assert_eq!(same_forced.status.code(), Some(1));
    assert!(stdout(&same_forced).is_empty());
    let err = stderr(&same_forced);
    assert!(err.contains(&format!(
        "fcopy: skipping {}: it is already in {}\n",
        env.work.join("a.txt").display(),
        env.work.display()
    )));
    assert!(err.contains(&format!(
        "fcopy: skipping {}: it is already in {}\n",
        env.work.join("dir sp").display(),
        env.work.display()
    )));
    assert!(err.ends_with("fcopy: error: nothing was pasted\n"));

    // Destination inside the folder being pasted is refused.
    assert!(env.run(&["dir sp"]).status.success());
    let inside = env.run(&["-p", "dir sp/sub2"]);
    assert_eq!(inside.status.code(), Some(1));
    assert!(stderr(&inside).contains("destination is inside that folder"));
    assert!(stderr(&inside).ends_with("fcopy: error: nothing was pasted\n"));
    assert!(env.work.join("dir sp/sub2").is_dir());

    // A file cannot overwrite a real folder, even with --force.
    let dest = env.root.path.join("dest");
    fs::create_dir_all(dest.join("a.txt")).unwrap();
    assert!(env.run(&["a.txt"]).status.success());
    let conflict = env.run(&["-p", dest.to_str().unwrap(), "--force"]);
    assert_eq!(conflict.status.code(), Some(1));
    assert!(stderr(&conflict).contains("cannot overwrite folder"));
    assert!(dest.join("a.txt").is_dir());
    assert_eq!(
        fs::read_dir(&dest).unwrap().count(),
        1,
        "failed paste must not leave a partial copy"
    );
}

#[test]
fn copies_broken_symlinks_and_detects_missing_sources() {
    let env = TestEnv::new("symlinks");
    env.fixture();

    assert!(env.run(&["broken"]).status.success());
    assert_eq!(
        env.clipboard(),
        format!("file://{}/broken\r\n", env.work.display())
    );
    // A broken symlink still exists as a directory entry.
    let list = env.run(&["-l"]);
    assert!(list.status.success(), "stderr: {}", stderr(&list));
    assert_eq!(stdout(&list), format!("{}/broken\n", env.work.display()));

    let dest = env.root.path.join("dest");
    let paste = env.run(&["-p", dest.to_str().unwrap()]);
    assert!(paste.status.success(), "stderr: {}", stderr(&paste));
    let copied = dest.join("broken");
    assert!(fs::symlink_metadata(&copied)
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(fs::read_link(&copied).unwrap(), PathBuf::from("missing"));

    // URI list with one missing and one real file.
    env.set_clipboard(
        &format!(
            "file://{0}/a.txt\r\nfile://{0}/nope.txt\r\n# comment\r\n",
            env.work.display()
        ),
        "text/uri-list",
    );
    let list = env.run(&["-l"]);
    assert!(list.status.success(), "stderr: {}", stderr(&list));
    assert_eq!(
        stdout(&list),
        format!("{0}/a.txt\n{0}/nope.txt  (missing)\n", env.work.display())
    );
    let dest2 = env.root.path.join("dest2");
    let paste = env.run(&["-p", dest2.to_str().unwrap()]);
    assert!(paste.status.success(), "stderr: {}", stderr(&paste));
    assert!(stderr(&paste).contains("skipping missing file"));
    assert!(dest2.join("a.txt").exists());

    // All entries missing -> nothing was pasted.
    env.set_clipboard(
        &format!("file://{}/nope.txt\r\n", env.work.display()),
        "text/uri-list",
    );
    let paste = env.run(&["-p", dest2.to_str().unwrap()]);
    assert_eq!(paste.status.code(), Some(1));
    assert!(stderr(&paste).contains("skipping missing file"));
    assert!(stderr(&paste).ends_with("fcopy: error: nothing was pasted\n"));
}

#[test]
fn plain_text_clipboard_is_listed_and_pasted_by_path() {
    let env = TestEnv::new("plain");
    env.fixture();

    env.set_clipboard("a.txt\nmissing.txt\n", "text/plain;charset=utf-8");
    let list = env.run(&["-l"]);
    assert!(list.status.success(), "stderr: {}", stderr(&list));
    assert_eq!(
        stdout(&list),
        format!(
            "{0}/a.txt\n{0}/missing.txt  (missing)\n",
            env.work.display()
        )
    );

    let dest = env.root.path.join("dest");
    let paste = env.run(&["-p", dest.to_str().unwrap()]);
    assert!(paste.status.success(), "stderr: {}", stderr(&paste));
    assert_eq!(stdout(&paste), format!("{}/a.txt\n", dest.display()));
    assert!(stderr(&paste).contains("skipping missing file: "));
    assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), "hello\n");

    // Text that is not paths is rejected as files.
    env.set_clipboard("just some words\n", "text/plain;charset=utf-8");
    let list = env.run(&["-l"]);
    assert_eq!(list.status.code(), Some(1));
    assert_eq!(
        stderr(&list),
        "fcopy: error: the clipboard does not contain any files (it holds plain text)\n"
    );
    let paste = env.run(&["-p", dest.to_str().unwrap()]);
    assert_eq!(paste.status.code(), Some(1));
    assert!(stderr(&paste).contains("does not contain any files"));

    // Empty clipboard.
    fs::remove_file(&env.clip).unwrap();
    fs::remove_file(env.clip.with_extension("type")).unwrap();
    let list = env.run(&["-l"]);
    assert_eq!(list.status.code(), Some(1));
    assert_eq!(stderr(&list), "fcopy: error: clipboard is empty\n");
}

#[test]
fn text_copy_and_info() {
    let env = TestEnv::new("info");
    env.fixture();

    let text = env.run(&["-t", "a.txt", "dir sp"]);
    assert!(text.status.success(), "stderr: {}", stderr(&text));
    assert_eq!(stdout(&text), "Copied 2 paths as text\n");
    assert_eq!(
        env.clipboard(),
        format!(
            "{}/a.txt\n{}/dir sp",
            env.work.display(),
            env.work.display()
        )
    );
    assert_eq!(
        fs::read_to_string(env.clip.with_extension("type")).unwrap(),
        "text/plain;charset=utf-8"
    );

    let info = env.run(&["-i"]);
    assert!(info.status.success(), "stderr: {}", stderr(&info));
    let out = stdout(&info);
    assert!(out.starts_with("fcopy 1.0.0\n"));
    assert!(out.contains("  clipboard: wayland (wl-copy / wl-paste)\n"));
    assert!(out.contains("  installed: no (run `fcopy --install`)\n"));
    assert!(out.contains("  clipboard holds: 2 file(s): a.txt, dir sp\n"));

    // Single path as text gets a different message.
    let one = env.run(&["-t", "a.txt"]);
    assert!(one.status.success());
    assert_eq!(
        stdout(&one),
        format!("Copied path as text: {}/a.txt\n", env.work.display())
    );

    // No backend available.
    let no_backend = env
        .base_command(OsStr::new(BIN), &env.work)
        .env_remove("FCOPY_BACKEND")
        .env_remove("WAYLAND_DISPLAY")
        .env("PATH", "/nonexistent")
        .args(["-t", "a.txt"])
        .output()
        .unwrap();
    assert_eq!(no_backend.status.code(), Some(1));
    assert_eq!(
        stderr(&no_backend),
        "fcopy: error: no clipboard tool found — install wl-clipboard (Wayland), xclip or xsel (X11)\n"
    );

    let info_no_backend = env
        .base_command(OsStr::new(BIN), &env.work)
        .env_remove("FCOPY_BACKEND")
        .env_remove("WAYLAND_DISPLAY")
        .env("PATH", "/nonexistent")
        .args(["-i"])
        .output()
        .unwrap();
    assert!(info_no_backend.status.success());
    let out = stdout(&info_no_backend);
    assert!(out.contains("  clipboard: none found — install wl-clipboard or xclip\n"));
    assert!(!out.contains("clipboard holds:"));
}

#[test]
fn xclip_backend_roundtrip() {
    let env = TestEnv::new("xclip");
    env.fixture();
    // Remove wl tools and provide only xclip.
    fs::remove_file(env.bin.join("wl-copy")).unwrap();
    fs::remove_file(env.bin.join("wl-paste")).unwrap();
    write_exe(&env.bin.join("xclip"), FAKE_XCLIP);

    let run = |args: &[&str]| -> Output {
        env.base_command(OsStr::new(BIN), &env.work)
            .env("FCOPY_BACKEND", "xclip")
            .env_remove("WAYLAND_DISPLAY")
            .env("DISPLAY", ":0")
            .args(args)
            .output()
            .unwrap()
    };

    let info = run(&["-i"]);
    assert!(info.status.success());
    assert!(stdout(&info).contains("  clipboard: x11 (xclip)\n"));

    let copy = run(&["a.txt", "link"]);
    assert!(copy.status.success(), "stderr: {}", stderr(&copy));
    assert_eq!(
        fs::read_to_string(env.clip.with_extension("type")).unwrap(),
        "text/uri-list"
    );
    assert_eq!(
        env.clipboard(),
        format!(
            "file://{0}/a.txt\r\nfile://{0}/link\r\n",
            env.work.display()
        )
    );

    let list = run(&["-l"]);
    assert!(list.status.success(), "stderr: {}", stderr(&list));
    assert_eq!(
        stdout(&list),
        format!("{0}/a.txt\n{0}/link\n", env.work.display())
    );

    let dest = env.root.path.join("dest");
    let paste = run(&["-p", dest.to_str().unwrap()]);
    assert!(paste.status.success(), "stderr: {}", stderr(&paste));
    assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), "hello\n");
    assert_eq!(
        fs::read_link(dest.join("link")).unwrap(),
        PathBuf::from("a.txt")
    );

    let text = run(&["-t", "a.txt"]);
    assert!(text.status.success(), "stderr: {}", stderr(&text));
    assert_eq!(
        fs::read_to_string(env.clip.with_extension("type")).unwrap(),
        "text/plain"
    );
    assert_eq!(env.clipboard(), format!("{}/a.txt", env.work.display()));
}

#[test]
fn install_and_uninstall_are_idempotent() {
    let env = TestEnv::new("install");
    let src = fs::canonicalize(BIN).unwrap();
    let link = env.home.join(".local/bin/fcopy");
    let bashrc = env.home.join(".bashrc");

    let first = env.run(&["--install"]);
    assert!(first.status.success(), "stderr: {}", stderr(&first));
    let expected_first = format!(
        "linked {0} -> {1}\nadded ~/.local/bin to PATH in {2}\nopen a new terminal (or run `source {2}`), then try: fcopy FILE...\n",
        link.display(),
        src.display(),
        bashrc.display()
    );
    assert_eq!(stdout(&first), expected_first);
    let meta = fs::symlink_metadata(&link).unwrap();
    assert!(meta.file_type().is_symlink());
    assert_eq!(fs::read_link(&link).unwrap(), src);
    assert_eq!(fs::read_to_string(&bashrc).unwrap(), POSIX_BLOCK);

    let second = env.run(&["--install"]);
    assert!(second.status.success(), "stderr: {}", stderr(&second));
    assert_eq!(
        stdout(&second),
        format!(
            "{0} -> {1} (already linked)\nPATH block already present in {2}\n~/.local/bin is not on PATH in this shell yet — open a new terminal.\n",
            link.display(),
            src.display(),
            bashrc.display()
        )
    );
    assert_eq!(fs::read_to_string(&bashrc).unwrap(), POSIX_BLOCK);

    let uninstall = env.run(&["--uninstall"]);
    assert!(uninstall.status.success(), "stderr: {}", stderr(&uninstall));
    assert_eq!(
        stdout(&uninstall),
        format!(
            "removed {0}\nremoved PATH block from {1}\n",
            link.display(),
            bashrc.display()
        )
    );
    assert!(fs::symlink_metadata(&link).is_err());
    assert_eq!(fs::read_to_string(&bashrc).unwrap(), "");

    let again = env.run(&["--uninstall"]);
    assert!(again.status.success());
    assert_eq!(
        stdout(&again),
        format!("{} not found (nothing to remove)\n", link.display())
    );
}

#[test]
fn install_uses_fish_rc_and_respects_existing_files() {
    let env = TestEnv::new("fish");
    let src = fs::canonicalize(BIN).unwrap();
    let link = env.home.join(".local/bin/fcopy");
    let fish_rc = env.home.join(".config/fish/config.fish");

    let run_fish = |args: &[&str]| -> Output {
        env.base_command(OsStr::new(BIN), &env.work)
            .env("SHELL", "/usr/bin/fish")
            .args(args)
            .output()
            .unwrap()
    };

    let first = run_fish(&["--install"]);
    assert!(first.status.success(), "stderr: {}", stderr(&first));
    assert!(stdout(&first).contains(&format!("linked {} -> {}\n", link.display(), src.display())));
    assert_eq!(fs::read_to_string(&fish_rc).unwrap(), FISH_BLOCK);

    // Uninstall removes both the link and the generated block.
    let removed = run_fish(&["--uninstall"]);
    assert!(removed.status.success(), "stderr: {}", stderr(&removed));
    assert!(fs::symlink_metadata(&link).is_err());
    assert_eq!(fs::read_to_string(&fish_rc).unwrap(), "");

    // Existing content without a trailing newline gets separated cleanly.
    fs::write(&fish_rc, "set -x FOO bar").unwrap();
    let appended = run_fish(&["--install"]);
    assert!(appended.status.success(), "stderr: {}", stderr(&appended));
    assert_eq!(
        fs::read_to_string(&fish_rc).unwrap(),
        format!("set -x FOO bar\n\n{FISH_BLOCK}")
    );
    assert!(stdout(&appended).contains(&format!(
        "added ~/.local/bin to PATH in {}\n",
        fish_rc.display()
    )));

    // A regular file at the link location is left alone and rejected.
    fs::remove_file(&link).unwrap();
    fs::write(&link, "not ours").unwrap();
    let rejected = run_fish(&["--install"]);
    assert_eq!(rejected.status.code(), Some(1));
    assert_eq!(
        stderr(&rejected),
        format!(
            "fcopy: error: {} already exists and is not a link to this script; remove it first\n",
            link.display()
        )
    );
    assert_eq!(fs::read_to_string(&link).unwrap(), "not ours");

    let uninstall = run_fish(&["--uninstall"]);
    assert!(uninstall.status.success());
    assert!(stdout(&uninstall).contains(&format!(
        "left {} alone (it is not a link to this script)\n",
        link.display()
    )));
    assert!(
        stdout(&uninstall).contains(&format!("removed PATH block from {}\n", fish_rc.display()))
    );
    assert_eq!(fs::read_to_string(&fish_rc).unwrap(), "set -x FOO bar\n\n");
    assert_eq!(fs::read_to_string(&link).unwrap(), "not ours");
}

#[test]
fn install_leaves_rc_with_local_bin_reference_untouched() {
    let env = TestEnv::new("rc");
    let bashrc = env.home.join(".bashrc");
    let original = "export PATH=\"$HOME/.local/bin:$PATH\"\n";
    fs::write(&bashrc, original).unwrap();

    let install = env.run(&["--install"]);
    assert!(install.status.success(), "stderr: {}", stderr(&install));
    assert!(stdout(&install).contains(&format!(
        "~/.local/bin is already referenced in {}; leaving it untouched\n",
        bashrc.display()
    )));
    assert_eq!(fs::read_to_string(&bashrc).unwrap(), original);

    let uninstall = env.run(&["--uninstall"]);
    assert!(uninstall.status.success());
    assert_eq!(fs::read_to_string(&bashrc).unwrap(), original);
}

#[test]
fn cut_moves_files_on_paste_and_clears_clipboard() {
    let env = TestEnv::new("cut");
    env.fixture();
    let work = env.work.display().to_string();

    let copy = env.run(&["--cut", "a.txt", "dir sp"]);
    assert!(copy.status.success(), "stderr: {}", stderr(&copy));
    assert_eq!(stdout(&copy), "Cut 2 items to clipboard\n");
    assert_eq!(
        fs::read_to_string(env.clip.with_extension("type")).unwrap(),
        "x-special/gnome-copied-files"
    );
    assert_eq!(
        env.clipboard(),
        format!("cut\nfile://{work}/a.txt\nfile://{work}/dir%20sp\n")
    );
    let list = env.run(&["-l"]);
    assert!(list.status.success(), "stderr: {}", stderr(&list));
    assert_eq!(stdout(&list), format!("{work}/a.txt\n{work}/dir sp\n"));

    let dest = env.root.path.join("dest");
    let dest_str = dest.to_str().unwrap();
    let dry = env.run(&["-p", dest_str, "--dry-run"]);
    assert!(dry.status.success(), "stderr: {}", stderr(&dry));
    let text = stdout(&dry);
    assert!(text.contains(&format!("would copy file {work}/a.txt")));
    assert!(text.contains(&format!("would copy folder {work}/dir sp")));
    assert!(text.contains(&format!("would delete source {work}/a.txt")));
    assert!(!dest.exists(), "dry-run must not create the destination");
    assert!(env.work.join("a.txt").exists());

    let paste = env.run(&["-p", dest_str]);
    assert!(paste.status.success(), "stderr: {}", stderr(&paste));
    assert_eq!(
        stdout(&paste),
        format!("{0}/a.txt\n{0}/dir sp\n", dest.display())
    );
    assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), "hello\n");
    assert_eq!(
        fs::read_to_string(dest.join("dir sp/sub/b.txt")).unwrap(),
        "nested\n"
    );
    assert!(!env.work.join("a.txt").exists());
    assert!(!env.work.join("dir sp").exists());
    assert!(!env.clip.exists(), "cut clipboard should be cleared");

    let list = env.run(&["-l"]);
    assert_eq!(list.status.code(), Some(1));
    assert_eq!(stderr(&list), "fcopy: error: clipboard is empty\n");
}

#[test]
fn cut_leaves_unmoved_entries_on_clipboard_as_copy() {
    let env = TestEnv::new("cutremain");
    env.fixture();
    let work = env.work.display().to_string();
    env.set_clipboard(
        &format!("cut\nfile://{work}/a.txt\nfile://{work}/missing.txt\n"),
        "x-special/gnome-copied-files",
    );
    let dest = env.root.path.join("dest");
    let paste = env.run(&["-p", dest.to_str().unwrap()]);
    assert!(paste.status.success(), "stderr: {}", stderr(&paste));
    assert!(dest.join("a.txt").exists());
    assert!(!env.work.join("a.txt").exists());
    assert_eq!(
        fs::read_to_string(env.clip.with_extension("type")).unwrap(),
        "text/uri-list"
    );
    assert_eq!(env.clipboard(), format!("file://{work}/missing.txt\r\n"));
    let list = env.run(&["-l"]);
    assert!(list.status.success(), "stderr: {}", stderr(&list));
    assert_eq!(stdout(&list), format!("{work}/missing.txt  (missing)\n"));
}

#[test]
fn paste_conflict_policies() {
    let env = TestEnv::new("policies");
    let src = env.work.join("a.txt");
    let dest = env.root.path.join("dest");
    fs::create_dir_all(&dest).unwrap();
    let target = dest.join("a.txt");
    fs::write(&src, "new\n").unwrap();
    fs::write(&target, "old\n").unwrap();
    filetime::set_file_mtime(&src, filetime::FileTime::from_unix_time(1000, 0)).unwrap();
    filetime::set_file_mtime(&target, filetime::FileTime::from_unix_time(2000, 0)).unwrap();
    assert!(env.run(&["a.txt"]).status.success());
    let dest_str = dest.to_str().unwrap();

    let skip = env.run(&["-p", dest_str, "--on-conflict", "skip"]);
    assert_eq!(skip.status.code(), Some(1));
    assert!(stderr(&skip).contains(&format!(
        "fcopy: skipping {}/a.txt: {}/a.txt already exists\n",
        env.work.display(),
        dest.display()
    )));
    assert!(stderr(&skip).ends_with("fcopy: error: nothing was pasted\n"));
    assert_eq!(fs::read_to_string(&target).unwrap(), "old\n");

    let newer = env.run(&["-p", dest_str, "--on-conflict", "newer"]);
    assert_eq!(newer.status.code(), Some(1));
    assert!(stderr(&newer).contains("is newer or same age"));
    assert_eq!(fs::read_to_string(&target).unwrap(), "old\n");

    let backup = env.run(&[
        "-p",
        dest_str,
        "--on-conflict",
        "backup",
        "--backup-suffix=.bak",
    ]);
    assert!(backup.status.success(), "stderr: {}", stderr(&backup));
    assert_eq!(stdout(&backup), format!("{}\n", target.display()));
    assert_eq!(fs::read_to_string(&target).unwrap(), "new\n");
    assert_eq!(fs::read_to_string(dest.join("a.txt.bak")).unwrap(), "old\n");

    // Newer overwrites only if the source modification time is greater.
    fs::write(&src, "newer\n").unwrap();
    filetime::set_file_mtime(&src, filetime::FileTime::from_unix_time(3000, 0)).unwrap();
    let overwrite = env.run(&["-p", dest_str, "--on-conflict", "newer"]);
    assert!(overwrite.status.success(), "stderr: {}", stderr(&overwrite));
    assert_eq!(fs::read_to_string(&target).unwrap(), "newer\n");

    // Default backup suffix is `~`.
    fs::write(&src, "newest\n").unwrap();
    filetime::set_file_mtime(&src, filetime::FileTime::from_unix_time(4000, 0)).unwrap();
    let backup = env.run(&["-p", dest_str, "--on-conflict=backup"]);
    assert!(backup.status.success(), "stderr: {}", stderr(&backup));
    assert_eq!(fs::read_to_string(&target).unwrap(), "newest\n");
    assert_eq!(fs::read_to_string(dest.join("a.txt~")).unwrap(), "newer\n");

    fs::write(&src, "forced\n").unwrap();
    let forced = env.run(&["-p", dest_str, "--force"]);
    assert!(forced.status.success(), "stderr: {}", stderr(&forced));
    assert_eq!(fs::read_to_string(&target).unwrap(), "forced\n");

    // Options can also appear after the paste destination.
    fs::write(&src, "final\n").unwrap();
    let reordered = env.run(&["-p", dest_str, "--force"]);
    assert!(reordered.status.success(), "stderr: {}", stderr(&reordered));
    assert_eq!(fs::read_to_string(&target).unwrap(), "final\n");
}

#[test]
fn folder_conflict_policies_merge_skip_and_backup() {
    let env = TestEnv::new("folderpolicy");
    let src = env.work.join("d");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("f.txt"), "src\n").unwrap();
    let dest = env.root.path.join("dest");
    fs::create_dir_all(dest.join("d")).unwrap();
    fs::write(dest.join("d/f.txt"), "old\n").unwrap();
    fs::write(dest.join("d/extra.txt"), "extra\n").unwrap();
    assert!(env.run(&["d"]).status.success());
    let dest_str = dest.to_str().unwrap();

    let skip = env.run(&["-p", dest_str, "--on-conflict", "skip"]);
    assert_eq!(skip.status.code(), Some(1));
    assert_eq!(fs::read_to_string(dest.join("d/f.txt")).unwrap(), "old\n");
    assert!(dest.join("d/extra.txt").exists());

    let backup = env.run(&["-p", dest_str, "--on-conflict", "backup"]);
    assert!(backup.status.success(), "stderr: {}", stderr(&backup));
    assert!(dest.join("d~").is_dir());
    assert_eq!(
        fs::read_to_string(dest.join("d~").join("extra.txt")).unwrap(),
        "extra\n"
    );
    assert_eq!(fs::read_to_string(dest.join("d/f.txt")).unwrap(), "src\n");
    assert!(!dest.join("d/extra.txt").exists());

    // Newer merges: newer source child overwrites, older source child is skipped.
    fs::write(src.join("f.txt"), "fresh\n").unwrap();
    fs::write(src.join("g.txt"), "added\n").unwrap();
    filetime::set_file_mtime(
        src.join("f.txt"),
        filetime::FileTime::from_unix_time(5000, 0),
    )
    .unwrap();
    filetime::set_file_mtime(
        dest.join("d/f.txt"),
        filetime::FileTime::from_unix_time(1000, 0),
    )
    .unwrap();
    let newer = env.run(&["-p", dest_str, "--on-conflict", "newer"]);
    assert!(newer.status.success(), "stderr: {}", stderr(&newer));
    assert_eq!(fs::read_to_string(dest.join("d/f.txt")).unwrap(), "fresh\n");
    assert_eq!(fs::read_to_string(dest.join("d/g.txt")).unwrap(), "added\n");
}

#[test]
fn paste_layouts_name_flatten_and_keep_paths() {
    let env = TestEnv::new("layout");
    fs::create_dir_all(env.work.join("tree/sub")).unwrap();
    fs::write(env.work.join("tree/one.txt"), "one\n").unwrap();
    fs::write(env.work.join("tree/sub/two.txt"), "two\n").unwrap();
    fs::create_dir_all(env.work.join("tree2")).unwrap();
    fs::write(env.work.join("tree2/one.txt"), "second\n").unwrap();

    // --name renames a single pasted item (including folders).
    assert!(env.run(&["tree"]).status.success());
    let named = env.root.path.join("named");
    let out = env.run(&["-p", named.to_str().unwrap(), "--name", "renamed"]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert_eq!(stdout(&out), format!("{}/renamed\n", named.display()));
    assert_eq!(
        fs::read_to_string(named.join("renamed/one.txt")).unwrap(),
        "one\n"
    );
    assert_eq!(
        fs::read_to_string(named.join("renamed/sub/two.txt")).unwrap(),
        "two\n"
    );

    assert!(env.run(&["tree", "tree2"]).status.success());
    let multi = env.root.path.join("multi");
    let bad = env.run(&["-p", multi.to_str().unwrap(), "--name", "x"]);
    assert_eq!(bad.status.code(), Some(1));
    assert!(stderr(&bad).contains("--name requires exactly one"));

    // --flatten drops directory structure and resolves duplicate basenames.
    let flat = env.root.path.join("flat");
    let out = env.run(&["-p", flat.to_str().unwrap(), "--flatten"]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert_eq!(fs::read_to_string(flat.join("one.txt")).unwrap(), "one\n");
    assert_eq!(
        fs::read_to_string(flat.join("one (1).txt")).unwrap(),
        "second\n"
    );
    assert_eq!(fs::read_to_string(flat.join("two.txt")).unwrap(), "two\n");
    assert!(!flat.join("tree").exists());
    assert!(!flat.join("tree2").exists());
    assert!(!flat.join("sub").exists());

    // --keep-paths recreates paths relative to the common parent.
    assert!(env
        .run(&["tree/one.txt", "tree/sub/two.txt"])
        .status
        .success());
    let kept = env.root.path.join("kept");
    let out = env.run(&["-p", kept.to_str().unwrap(), "--keep-paths"]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert_eq!(fs::read_to_string(kept.join("one.txt")).unwrap(), "one\n");
    assert_eq!(
        fs::read_to_string(kept.join("sub/two.txt")).unwrap(),
        "two\n"
    );

    let bad = env.run(&["-p", multi.to_str().unwrap(), "--flatten", "--name", "x"]);
    assert_eq!(bad.status.code(), Some(1));
    assert!(stderr(&bad).contains("cannot be combined"));
    let bad = env.run(&["-p", multi.to_str().unwrap(), "--flatten", "--keep-paths"]);
    assert_eq!(bad.status.code(), Some(1));
    assert!(stderr(&bad).contains("mutually exclusive"));
}

#[test]
fn clipboard_append_remove_clear_and_null_listing() {
    let env = TestEnv::new("edit");
    env.fixture();
    let work = env.work.display().to_string();

    // Append to an empty clipboard.
    let empty_append = env.run(&["--append", "a.txt"]);
    assert!(
        empty_append.status.success(),
        "stderr: {}",
        stderr(&empty_append)
    );
    assert_eq!(
        stdout(&empty_append),
        format!("Copied to clipboard: {work}/a.txt\n")
    );

    let append = env.run(&["--append", "dir sp"]);
    assert!(append.status.success(), "stderr: {}", stderr(&append));
    assert_eq!(stdout(&append), "Copied 2 items to clipboard\n");
    assert_eq!(
        env.clipboard(),
        format!("file://{work}/a.txt\r\nfile://{work}/dir%20sp\r\n")
    );

    // Appending the same file again is a no-op.
    let dup = env.run(&["--append", "a.txt"]);
    assert!(dup.status.success(), "stderr: {}", stderr(&dup));
    assert_eq!(
        env.clipboard(),
        format!("file://{work}/a.txt\r\nfile://{work}/dir%20sp\r\n")
    );

    let dry_remove = env.run(&["--remove", "a.txt", "--dry-run"]);
    assert!(
        dry_remove.status.success(),
        "stderr: {}",
        stderr(&dry_remove)
    );
    assert_eq!(
        stdout(&dry_remove),
        "would remove 1 item(s) from clipboard\n"
    );
    assert!(env.clipboard().contains("a.txt"));

    let remove = env.run(&["--remove", "a.txt"]);
    assert!(remove.status.success(), "stderr: {}", stderr(&remove));
    assert_eq!(
        stdout(&remove),
        "Removed 1 item(s) from clipboard (1 remaining)\n"
    );
    assert_eq!(env.clipboard(), format!("file://{work}/dir%20sp\r\n"));

    let missing = env.run(&["--remove", "a.txt"]);
    assert_eq!(missing.status.code(), Some(1));
    assert!(stderr(&missing).contains("none of the given paths are on the clipboard"));

    let remove_last = env.run(&["--remove", "dir sp"]);
    assert!(
        remove_last.status.success(),
        "stderr: {}",
        stderr(&remove_last)
    );
    assert_eq!(
        stdout(&remove_last),
        "Removed 1 item(s); clipboard cleared\n"
    );
    assert!(!env.clip.exists());

    // Clear and dry-run clear.
    assert!(env.run(&["a.txt"]).status.success());
    let dry_clear = env.run(&["--clear", "--dry-run"]);
    assert!(dry_clear.status.success());
    assert_eq!(stdout(&dry_clear), "would clear clipboard\n");
    assert!(env.clip.exists());
    let clear = env.run(&["--clear", "--null"]);
    assert!(clear.status.success());
    assert_eq!(clear.stdout, b"cleared\0");
    assert!(!env.clip.exists());

    // NUL-delimited list output.
    env.set_clipboard(
        &format!("file://{work}/a.txt\r\nfile://{work}/missing.txt\r\n",),
        "text/uri-list",
    );
    let list = env.run(&["-l", "-0"]);
    assert!(list.status.success(), "stderr: {}", stderr(&list));
    let mut expected = format!("{work}/a.txt").into_bytes();
    expected.push(0);
    expected.extend_from_slice(format!("{work}/missing.txt  (missing)").as_bytes());
    expected.push(0);
    assert_eq!(list.stdout, expected);

    // Appending to plain text that is not paths is rejected.
    env.set_clipboard("hello world\n", "text/plain;charset=utf-8");
    let append_text = env.run(&["--append", "a.txt"]);
    assert_eq!(append_text.status.code(), Some(1));
    assert!(stderr(&append_text).contains("does not contain files to append to"));
}

#[test]
fn stdin_paths_null_delimited_and_progress() {
    let env = TestEnv::new("stdin");
    env.fixture();
    let work = env.work.display().to_string();

    let text = env.run_with_stdin(&["-t", "--stdin"], b"a.txt\ndir sp\n");
    assert!(text.status.success(), "stderr: {}", stderr(&text));
    assert_eq!(stdout(&text), "Copied 2 paths as text\n");
    assert_eq!(env.clipboard(), format!("{work}/a.txt\n{work}/dir sp"));

    let dry = env.run_with_stdin(&["-t", "--stdin", "--dry-run"], b"a.txt\n");
    assert!(dry.status.success(), "stderr: {}", stderr(&dry));
    assert_eq!(
        stdout(&dry),
        format!("would copy path as text: {work}/a.txt\n")
    );
    assert_eq!(env.clipboard(), format!("{work}/a.txt\n{work}/dir sp"));

    let null = env.run_with_stdin(&["-t", "--stdin", "--null"], b"a.txt\0dir sp\0");
    assert!(null.status.success(), "stderr: {}", stderr(&null));
    assert_eq!(stdout(&null), "Copied 2 paths as text\n");
    assert_eq!(env.clipboard(), format!("{work}/a.txt\n{work}/dir sp"));

    let copy = env.run_with_stdin(&["--stdin", "--null"], b"a.txt\0dir sp\0");
    assert!(copy.status.success(), "stderr: {}", stderr(&copy));
    assert_eq!(stdout(&copy), "Copied 2 items to clipboard\n");
    assert_eq!(
        env.clipboard(),
        format!("file://{work}/a.txt\r\nfile://{work}/dir%20sp\r\n")
    );

    let dry_copy = env.run_with_stdin(&["--stdin", "--dry-run"], b"a.txt\n");
    assert!(dry_copy.status.success(), "stderr: {}", stderr(&dry_copy));
    assert_eq!(
        stdout(&dry_copy),
        format!("would copy to clipboard: {work}/a.txt\n")
    );

    let empty = env.run_with_stdin(&["-t"], b"");
    assert_eq!(empty.status.code(), Some(1));
    assert!(stderr(&empty).contains("no input files specified (pass FILE arguments"));

    let no_files = env.run_with_stdin(&["--stdin"], b"");
    assert_eq!(no_files.status.code(), Some(1));
    assert!(stderr(&no_files).contains("no input files specified"));

    let missing = env.run_with_stdin(&["--stdin"], b"a.txt\nmissing.txt\n");
    assert_eq!(missing.status.code(), Some(1));
    assert!(stderr(&missing).contains("no such file or directory: missing.txt"));

    // --progress reports each directory and file on stderr while pasting.
    let dest = env.root.path.join("dest");
    let paste = env.run(&["-p", dest.to_str().unwrap(), "--progress"]);
    assert!(paste.status.success(), "stderr: {}", stderr(&paste));
    let err = stderr(&paste);
    assert!(err.contains(&format!("fcopy: copying {work}/a.txt")));
    assert!(err.contains(&format!("fcopy: copying {work}/dir sp\n")));
    assert!(err.contains(&format!("fcopy: copying {work}/dir sp/sub/b.txt")));
    assert_eq!(
        stdout(&paste),
        format!(
            "{}\n{}\n",
            dest.join("a.txt").display(),
            dest.join("dir sp").display()
        )
    );
}

#[test]
fn primary_selection_and_env_default() {
    let env = TestEnv::new("primary");
    env.fixture();
    let work = env.work.display().to_string();
    let primary = PathBuf::from(format!("{}.primary", env.clip.display()));
    let primary_type = PathBuf::from(format!("{}.primary.type", env.clip.display()));

    let copy = env.run(&["--primary", "a.txt"]);
    assert!(copy.status.success(), "stderr: {}", stderr(&copy));
    assert_eq!(
        stdout(&copy),
        format!("Copied to clipboard: {work}/a.txt\n")
    );
    assert!(!env.clip.exists());
    assert_eq!(
        fs::read_to_string(&primary).unwrap(),
        format!("file://{work}/a.txt\r\n")
    );
    assert_eq!(fs::read_to_string(&primary_type).unwrap(), "text/uri-list");

    let list = env.run(&["-l", "--primary"]);
    assert!(list.status.success(), "stderr: {}", stderr(&list));
    assert_eq!(stdout(&list), format!("{work}/a.txt\n"));

    let normal = env.run(&["-l"]);
    assert_eq!(normal.status.code(), Some(1));
    assert_eq!(stderr(&normal), "fcopy: error: clipboard is empty\n");

    let dest = env.root.path.join("dest");
    let paste = env.run(&["-p", "--primary", dest.to_str().unwrap()]);
    assert!(paste.status.success(), "stderr: {}", stderr(&paste));
    assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), "hello\n");

    fs::remove_file(&primary).unwrap();
    fs::remove_file(&primary_type).unwrap();
    let via_env = env
        .base_command(OsStr::new(BIN), &env.work)
        .env("FCOPY_PRIMARY", "true")
        .args(["a.txt"])
        .output()
        .unwrap();
    assert!(via_env.status.success(), "stderr: {}", stderr(&via_env));
    assert!(primary.exists() && !env.clip.exists());

    let clear = env.run(&["--clear", "--primary", "--null"]);
    assert!(clear.status.success(), "stderr: {}", stderr(&clear));
    assert_eq!(clear.stdout, b"cleared\0");
    assert!(!primary.exists());
}

#[test]
fn config_file_drives_policy_backend_primary_and_install() {
    let env = TestEnv::new("config");
    env.fixture();
    let work = env.work.display().to_string();
    let config_home = env.root.path.join("config-home");
    let config_dir = config_home.join("fcopy");
    fs::create_dir_all(&config_dir).unwrap();
    fs::write(
        config_dir.join("config.toml"),
        r#"
# fcopy test configuration
backend = "wayland"
on_conflict = "backup" # default paste policy
backup_suffix = ".orig"
primary = true

[install]
bin_dir = "~/custom-bin"
"#,
    )
    .unwrap();
    let run_cfg = |args: &[&str]| -> Output {
        env.base_command(OsStr::new(BIN), &env.work)
            .env_remove("FCOPY_CONFIG")
            .env_remove("FCOPY_BACKEND")
            .env("XDG_CONFIG_HOME", &config_home)
            .args(args)
            .output()
            .unwrap()
    };

    // Config selects backend + primary and the primary default.
    let copy = run_cfg(&["a.txt"]);
    assert!(copy.status.success(), "stderr: {}", stderr(&copy));
    assert_eq!(
        stdout(&copy),
        format!("Copied to clipboard: {work}/a.txt\n")
    );
    let primary = PathBuf::from(format!("{}.primary", env.clip.display()));
    assert_eq!(
        fs::read_to_string(&primary).unwrap(),
        format!("file://{work}/a.txt\r\n")
    );
    assert!(!env.clip.exists());

    let list = run_cfg(&["-l"]);
    assert!(list.status.success(), "stderr: {}", stderr(&list));
    assert_eq!(stdout(&list), format!("{work}/a.txt\n"));

    // Config conflict policy and backup suffix.
    let dest = env.root.path.join("dest");
    fs::create_dir_all(&dest).unwrap();
    fs::write(dest.join("a.txt"), "old\n").unwrap();
    let paste = run_cfg(&["-p", dest.to_str().unwrap()]);
    assert!(paste.status.success(), "stderr: {}", stderr(&paste));
    assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), "hello\n");
    assert_eq!(
        fs::read_to_string(dest.join("a.txt.orig")).unwrap(),
        "old\n"
    );

    // Environment variables override config values.
    env.set_clipboard(&format!("file://{work}/a.txt\r\n"), "text/uri-list");
    fs::write(env.work.join("a.txt"), "env-new\n").unwrap();
    let overridden = env
        .base_command(OsStr::new(BIN), &env.work)
        .env_remove("FCOPY_CONFIG")
        .env_remove("FCOPY_BACKEND")
        .env("XDG_CONFIG_HOME", &config_home)
        .env("FCOPY_PRIMARY", "false")
        .env("FCOPY_ON_CONFLICT", "backup")
        .env("FCOPY_BACKUP_SUFFIX", ".env")
        .args(["-p", dest.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        overridden.status.success(),
        "stderr: {}",
        stderr(&overridden)
    );
    assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), "env-new\n");
    assert_eq!(
        fs::read_to_string(dest.join("a.txt.env")).unwrap(),
        "hello\n"
    );

    // `install.bin_dir` from config sets where fcopy is linked.
    let install = run_cfg(&["--install"]);
    assert!(install.status.success(), "stderr: {}", stderr(&install));
    let link = env.home.join("custom-bin").join("fcopy");
    assert!(fs::symlink_metadata(&link)
        .unwrap()
        .file_type()
        .is_symlink());
    let bashrc = fs::read_to_string(env.home.join(".bashrc")).unwrap();
    assert!(bashrc.contains(&env.home.join("custom-bin").display().to_string()));
    let uninstall = run_cfg(&["--uninstall"]);
    assert!(uninstall.status.success(), "stderr: {}", stderr(&uninstall));
    assert!(!link.exists());
    assert!(!fs::read_to_string(env.home.join(".bashrc"))
        .unwrap()
        .contains("fcopy"));
}

#[test]
fn xsel_fallback_backend() {
    let env = TestEnv::new("xsel");
    env.fixture();
    fs::remove_file(env.bin.join("wl-copy")).unwrap();
    fs::remove_file(env.bin.join("wl-paste")).unwrap();
    write_exe(&env.bin.join("xsel"), FAKE_XSEL);
    let run = |args: &[&str]| -> Output {
        env.base_command(OsStr::new(BIN), &env.work)
            .env("FCOPY_BACKEND", "xsel")
            .args(args)
            .output()
            .unwrap()
    };
    let work = env.work.display().to_string();

    let copy = run(&["a.txt"]);
    assert!(copy.status.success(), "stderr: {}", stderr(&copy));
    assert_eq!(env.clipboard(), format!("file://{work}/a.txt\r\n"));
    let list = run(&["-l"]);
    assert!(list.status.success(), "stderr: {}", stderr(&list));
    assert_eq!(stdout(&list), format!("{work}/a.txt\n"));

    let dest = env.root.path.join("dest");
    let paste = run(&["-p", dest.to_str().unwrap()]);
    assert!(paste.status.success(), "stderr: {}", stderr(&paste));
    assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), "hello\n");

    let info = run(&["-i"]);
    assert!(info.status.success(), "stderr: {}", stderr(&info));
    assert!(stdout(&info).contains("  clipboard: x11 (xsel)\n"));
    assert!(stdout(&info).contains("  clipboard holds: 1 file(s): a.txt\n"));

    let cut = run(&["--cut", "a.txt"]);
    assert_eq!(cut.status.code(), Some(1));
    assert!(stderr(&cut).contains("xsel cannot mark a cut selection"));

    let primary = run(&["--primary", "a.txt"]);
    assert_eq!(primary.status.code(), Some(1));
    assert!(stderr(&primary).contains("xsel cannot store a text/uri-list on the primary"));

    let text = run(&["-t", "--primary", "a.txt"]);
    assert!(text.status.success(), "stderr: {}", stderr(&text));
    let primary_clip = PathBuf::from(format!("{}.primary", env.clip.display()));
    assert_eq!(
        fs::read_to_string(&primary_clip).unwrap(),
        format!("{work}/a.txt")
    );
    let list_primary = run(&["-l", "--primary"]);
    assert!(
        list_primary.status.success(),
        "stderr: {}",
        stderr(&list_primary)
    );
    assert_eq!(stdout(&list_primary), format!("{work}/a.txt\n"));

    let clear = run(&["--clear"]);
    assert!(clear.status.success(), "stderr: {}", stderr(&clear));
    assert!(!env.clip.exists());
}

#[test]
fn shell_completions_man_page_and_json_info() {
    let env = TestEnv::new("extras");
    env.fixture();

    let bash = env.run(&["--completions", "bash"]);
    assert!(bash.status.success(), "stderr: {}", stderr(&bash));
    assert!(stdout(&bash).contains("complete -F _fcopy fcopy"));
    assert!(stdout(&bash).contains("--on-conflict"));
    assert!(stdout(&bash).ends_with('\n'));

    let zsh = env.run(&["--completions=zsh"]);
    assert!(zsh.status.success(), "stderr: {}", stderr(&zsh));
    assert!(stdout(&zsh).starts_with("#compdef fcopy"));
    assert!(stdout(&zsh).contains("--keep-paths"));

    let fish = env.run(&["--completions", "fish"]);
    assert!(fish.status.success(), "stderr: {}", stderr(&fish));
    assert!(stdout(&fish).contains("complete -c fcopy -l dry-run"));
    assert!(stdout(&fish).contains("complete -c fcopy -l on-conflict"));

    let bad_shell = env.run(&["--completions", "powershell"]);
    assert_eq!(bad_shell.status.code(), Some(2));
    assert!(stderr(&bad_shell).contains("invalid choice: 'powershell'"));
    assert!(stderr(&bad_shell).contains("choose from 'bash', 'zsh', 'fish'"));

    let missing_shell = env.run(&["--completions"]);
    assert_eq!(missing_shell.status.code(), Some(2));
    assert!(stderr(&missing_shell).contains("expected one argument"));

    let man = env.run(&["--man"]);
    assert!(man.status.success(), "stderr: {}", stderr(&man));
    let page = stdout(&man);
    assert!(page.starts_with(".TH FCOPY 1 "));
    assert!(page.contains(".SH OPTIONS"));
    assert!(page.contains("--on-conflict"));
    assert!(page.contains("FCOPY_BACKEND"));
    assert!(page.contains(".SH EXAMPLES"));

    let bad_policy = env.run(&["-p", "dest", "--on-conflict", "bogus"]);
    assert_eq!(bad_policy.status.code(), Some(2));
    assert!(stderr(&bad_policy).contains("invalid choice: 'bogus'"));

    assert!(env.run(&["a.txt"]).status.success());
    let json = env.run(&["-i", "--json"]);
    assert!(json.status.success(), "stderr: {}", stderr(&json));
    let out = stdout(&json);
    assert!(out.starts_with("{\n  \"name\": \"fcopy\",\n"), "{out}");
    assert!(out.contains(&format!(
        "  \"version\": \"{}\",\n",
        env!("CARGO_PKG_VERSION")
    )));
    assert!(out.contains("\"backend\": {\"name\": \"wayland\", \"tool\": \"wl-copy / wl-paste\"}"));
    assert!(out.contains("\"selection\": \"clipboard\""));
    assert!(out.contains("\"holds\": \"1 file(s): a.txt\""));
    assert!(out.contains("\"cut\": false"));
    assert!(out.contains(&format!("\"path\": \"{}/a.txt\"", env.work.display())));
    assert!(out.trim_end().ends_with('}'));

    let json_bad = env.run(&["--json", "a.txt"]);
    assert_eq!(json_bad.status.code(), Some(1));
    assert!(stderr(&json_bad).contains("--json only works with --info"));
}

#[test]
fn failed_paste_rolls_back_new_files_and_restores_backups() {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let env = TestEnv::new("rollback");
    fs::write(env.work.join("a.txt"), "new\n").unwrap();
    fs::create_dir_all(env.work.join("bad")).unwrap();
    fs::write(env.work.join("bad/first.txt"), "first\n").unwrap();
    let fifo = env.work.join("bad/pipe");
    let cpath = CString::new(fifo.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(cpath.as_ptr(), 0o600) }, 0);

    let dest = env.root.path.join("dest");
    fs::create_dir_all(dest.join("bad")).unwrap();
    fs::write(dest.join("a.txt"), "old a\n").unwrap();
    fs::write(dest.join("bad/old.txt"), "old dir\n").unwrap();

    assert!(env.run(&["a.txt", "bad"]).status.success());
    let paste = env.run(&["-p", dest.to_str().unwrap(), "--on-conflict", "backup"]);
    assert_eq!(paste.status.code(), Some(1));
    assert!(
        stderr(&paste).contains("unsupported file type"),
        "stderr: {}",
        stderr(&paste)
    );

    assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), "old a\n");
    assert!(!dest.join("a.txt~").exists());
    assert_eq!(
        fs::read_to_string(dest.join("bad/old.txt")).unwrap(),
        "old dir\n"
    );
    assert!(!dest.join("bad~").exists());
    assert!(!dest.join("bad/pipe").exists());
    assert!(!dest.join("bad/first.txt").exists());
}

#[test]
fn cut_folder_keeps_source_when_newer_skips_entries() {
    let env = TestEnv::new("cutnewer");
    let src = env.work.join("d");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("f.txt"), "src-new\n").unwrap();
    fs::write(src.join("g.txt"), "src-old\n").unwrap();
    filetime::set_file_mtime(
        src.join("f.txt"),
        filetime::FileTime::from_unix_time(5000, 0),
    )
    .unwrap();
    filetime::set_file_mtime(
        src.join("g.txt"),
        filetime::FileTime::from_unix_time(1000, 0),
    )
    .unwrap();

    let dest = env.root.path.join("dest");
    fs::create_dir_all(dest.join("d")).unwrap();
    fs::write(dest.join("d/f.txt"), "dst-old\n").unwrap();
    fs::write(dest.join("d/g.txt"), "dst-new\n").unwrap();
    filetime::set_file_mtime(
        dest.join("d/f.txt"),
        filetime::FileTime::from_unix_time(1000, 0),
    )
    .unwrap();
    filetime::set_file_mtime(
        dest.join("d/g.txt"),
        filetime::FileTime::from_unix_time(2000, 0),
    )
    .unwrap();

    assert!(env.run(&["--cut", "d"]).status.success());
    let paste = env.run(&["-p", dest.to_str().unwrap(), "--on-conflict", "newer"]);
    assert!(paste.status.success(), "stderr: {}", stderr(&paste));
    assert_eq!(
        fs::read_to_string(dest.join("d/f.txt")).unwrap(),
        "src-new\n"
    );
    assert_eq!(
        fs::read_to_string(dest.join("d/g.txt")).unwrap(),
        "dst-new\n"
    );
    assert_eq!(fs::read_to_string(src.join("f.txt")).unwrap(), "src-new\n");
    assert_eq!(fs::read_to_string(src.join("g.txt")).unwrap(), "src-old\n");

    // The source folder is still on the clipboard because it was not fully moved.
    let list = env.run(&["-l"]);
    assert!(list.status.success(), "stderr: {}", stderr(&list));
    assert_eq!(stdout(&list), format!("{}\n", src.display()));

    // A clean cut paste into a fresh destination does remove the source folder.
    assert!(env.run(&["--cut", "d"]).status.success());
    let dest2 = env.root.path.join("dest2");
    let paste = env.run(&["-p", dest2.to_str().unwrap()]);
    assert!(paste.status.success(), "stderr: {}", stderr(&paste));
    assert!(dest2.join("d/f.txt").exists());
    assert!(!src.exists());
    assert!(!env.clip.exists());
}

#[test]
fn odd_character_names_roundtrip_through_clipboard() {
    use std::os::unix::ffi::OsStringExt;

    let env = TestEnv::new("oddnames");
    let name = "odd %name\nline.txt";
    fs::write(env.work.join(name), "bytes\n").unwrap();

    let copy = env.run(&["--cut", name]);
    assert!(copy.status.success(), "stderr: {}", stderr(&copy));
    let expected_uri = format!(
        "cut\nfile://{}/odd%20%25name%0Aline.txt\n",
        env.work.display()
    );
    assert_eq!(
        String::from_utf8_lossy(&fs::read(&env.clip).unwrap()),
        expected_uri
    );
    assert_eq!(
        fs::read_to_string(env.clip.with_extension("type")).unwrap(),
        "x-special/gnome-copied-files"
    );

    let list = env.run(&["-l", "-0"]);
    assert!(list.status.success(), "stderr: {}", stderr(&list));
    let mut expected = env.work.join(name).into_os_string().into_vec();
    expected.push(0);
    assert_eq!(list.stdout, expected);

    let dest = env.root.path.join("dest");
    let paste = env.run(&["-p", dest.to_str().unwrap()]);
    assert!(paste.status.success(), "stderr: {}", stderr(&paste));
    assert_eq!(fs::read(dest.join(name)).unwrap(), b"bytes\n");
    assert!(
        !env.work.join(name).exists(),
        "cut should remove the source"
    );
    assert!(!env.clip.exists());
}

// APFS (macOS CI) rejects non-UTF-8 file names, so raw-byte behavior is
// tested on Linux where arbitrary byte names are allowed.
#[cfg(target_os = "linux")]
#[test]
fn byte_unsafe_names_roundtrip_through_clipboard() {
    use std::os::unix::ffi::OsStringExt;

    let env = TestEnv::new("bytes");
    let name = std::ffi::OsString::from_vec(b"caf\xe9\nline.txt".to_vec());
    fs::write(env.work.join(&name), "bytes\n").unwrap();

    let copy = env.run_os(&[OsStr::new("--cut"), name.as_os_str()]);
    assert!(copy.status.success(), "stderr: {}", stderr(&copy));
    let expected_uri = format!("cut\nfile://{}/caf%E9%0Aline.txt\n", env.work.display());
    assert_eq!(
        String::from_utf8_lossy(&fs::read(&env.clip).unwrap()),
        expected_uri
    );
    assert_eq!(
        fs::read_to_string(env.clip.with_extension("type")).unwrap(),
        "x-special/gnome-copied-files"
    );

    let list = env.run(&["-l", "-0"]);
    assert!(list.status.success(), "stderr: {}", stderr(&list));
    let mut expected = env.work.join(&name).into_os_string().into_vec();
    expected.push(0);
    assert_eq!(list.stdout, expected);

    let dest = env.root.path.join("dest");
    let paste = env.run(&["-p", dest.to_str().unwrap()]);
    assert!(paste.status.success(), "stderr: {}", stderr(&paste));
    assert_eq!(fs::read(dest.join(&name)).unwrap(), b"bytes\n");
    assert!(
        !env.work.join(&name).exists(),
        "cut should remove the source"
    );
    assert!(!env.clip.exists());
}

#[test]
fn preserves_hardlinks_xattrs_and_sparse_files() {
    use std::io::{Read, Seek, SeekFrom, Write};
    use std::os::unix::fs::MetadataExt;

    let env = TestEnv::new("metadata");
    let tree = env.work.join("tree");
    fs::create_dir_all(&tree).unwrap();
    fs::write(tree.join("orig.txt"), "shared\n").unwrap();
    fs::hard_link(tree.join("orig.txt"), tree.join("link.txt")).unwrap();

    let mut sparse = fs::File::create(tree.join("sparse.bin")).unwrap();
    sparse.write_all(b"head").unwrap();
    sparse.set_len(4 * 1024 * 1024).unwrap();

    #[cfg(target_os = "linux")]
    let xattr_ok = {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let path = CString::new(tree.join("orig.txt").as_os_str().as_bytes()).unwrap();
        let key = CString::new("user.fcopy-test").unwrap();
        let value = b"value-123";
        let rc = unsafe {
            libc::lsetxattr(
                path.as_ptr(),
                key.as_ptr(),
                value.as_ptr() as *const libc::c_void,
                value.len(),
                0,
            )
        };
        rc == 0
    };

    #[cfg(target_os = "linux")]
    let source_blocks = fs::metadata(tree.join("sparse.bin")).unwrap().blocks();
    assert!(env.run(&["tree"]).status.success());
    let dest = env.root.path.join("dest");
    let paste = env.run(&["-p", dest.to_str().unwrap()]);
    assert!(paste.status.success(), "stderr: {}", stderr(&paste));

    let out = dest.join("tree");
    let a = fs::metadata(out.join("orig.txt")).unwrap();
    let b = fs::metadata(out.join("link.txt")).unwrap();
    assert_eq!(a.ino(), b.ino(), "hardlinks should stay linked");
    assert_eq!(a.nlink(), 2);

    let copied = fs::metadata(out.join("sparse.bin")).unwrap();
    assert_eq!(copied.len(), 4 * 1024 * 1024);
    #[cfg(target_os = "linux")]
    if source_blocks < 4096 {
        assert!(
            copied.blocks() <= source_blocks + 16,
            "sparse file became dense: source blocks {source_blocks}, copied blocks {}",
            copied.blocks()
        );
    }
    let mut f = fs::File::open(out.join("sparse.bin")).unwrap();
    let mut head = [0u8; 4];
    f.read_exact(&mut head).unwrap();
    assert_eq!(&head, b"head");
    f.seek(SeekFrom::End(-1)).unwrap();
    let mut tail = [0u8; 1];
    f.read_exact(&mut tail).unwrap();
    assert_eq!(tail, [0]);

    #[cfg(target_os = "linux")]
    if xattr_ok {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let path = CString::new(out.join("orig.txt").as_os_str().as_bytes()).unwrap();
        let key = CString::new("user.fcopy-test").unwrap();
        let mut buf = [0u8; 64];
        let n = unsafe {
            libc::lgetxattr(
                path.as_ptr(),
                key.as_ptr(),
                buf.as_mut_ptr() as *mut libc::c_void,
                buf.len(),
            )
        };
        assert_eq!(n, 9);
        assert_eq!(&buf[..9], b"value-123");
    }
}

#[test]
fn reject_invalid_option_combinations() {
    let env = TestEnv::new("combos");
    env.fixture();

    let cut_text = env.run(&["--cut", "-t", "a.txt"]);
    assert_eq!(cut_text.status.code(), Some(1));
    assert!(stderr(&cut_text).contains("--cut cannot be combined with --text"));

    let force_copy = env.run(&["-f", "a.txt"]);
    assert_eq!(force_copy.status.code(), Some(1));
    assert!(stderr(&force_copy).contains("--force only works together with --paste"));

    let name_copy = env.run(&["--name", "x", "a.txt"]);
    assert_eq!(name_copy.status.code(), Some(1));
    assert!(stderr(&name_copy).contains("--name only works together with --paste"));

    let progress_copy = env.run(&["--progress", "a.txt"]);
    assert_eq!(progress_copy.status.code(), Some(1));
    assert!(stderr(&progress_copy).contains("--progress only works together with --paste"));

    let paste_files = env.run(&["-p", "dest", "a.txt"]);
    assert_eq!(paste_files.status.code(), Some(1));
    assert!(stderr(&paste_files).contains("--paste does not take FILE arguments"));

    let list_paste = env.run(&["-l", "-p"]);
    assert_eq!(list_paste.status.code(), Some(2));
    assert!(stderr(&list_paste).contains("not allowed with argument"));

    let clear_files = env.run(&["--clear", "a.txt"]);
    assert_eq!(clear_files.status.code(), Some(1));
    assert!(stderr(&clear_files).contains("--clear does not take FILE arguments"));

    let remove_none = env.run(&["--remove"]);
    assert_eq!(remove_none.status.code(), Some(1));
    assert!(stderr(&remove_none).contains("--remove requires at least one FILE"));

    env.set_clipboard(
        &format!("file://{}/a.txt\r\n", env.work.display()),
        "text/uri-list",
    );
    let bad_name = env.run(&["-p", "dest", "--name", "a/b"]);
    assert_eq!(bad_name.status.code(), Some(1));
    assert!(stderr(&bad_name).contains("--name must be a plain file name"));

    let bad_dot = env.run(&["-p", "dest", "--name", "."]);
    assert_eq!(bad_dot.status.code(), Some(1));
    assert!(stderr(&bad_dot).contains("--name must be a plain file name"));

    let dry_list = env.run(&["-l", "--dry-run"]);
    assert_eq!(dry_list.status.code(), Some(1));
    assert!(stderr(&dry_list).contains("--dry-run does not apply to --list"));
}
