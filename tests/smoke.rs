// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 rimix

//! Cross-platform smoke tests that do not need a clipboard or a display.

use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_fcopy");

#[test]
fn version_help_completions_and_man_work() {
    let version = Command::new(BIN).arg("--version").output().unwrap();
    assert!(version.status.success());
    let text = String::from_utf8_lossy(&version.stdout);
    assert!(text.starts_with("fcopy "), "unexpected version: {text:?}");

    let help = Command::new(BIN).arg("--help").output().unwrap();
    assert!(help.status.success());
    let text = String::from_utf8_lossy(&help.stdout);
    assert!(text.contains("usage: fcopy"));
    assert!(text.contains("--on-conflict"));
    assert!(text.contains("--completions"));

    for shell in ["bash", "zsh", "fish"] {
        let out = Command::new(BIN)
            .args(["--completions", shell])
            .output()
            .unwrap();
        assert!(out.status.success(), "completions failed for {shell}");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("fcopy"), "no fcopy in {shell} completions");
    }

    let bad = Command::new(BIN)
        .args(["--completions", "not-a-shell"])
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(2));

    let man = Command::new(BIN).arg("--man").output().unwrap();
    assert!(man.status.success());
    let text = String::from_utf8_lossy(&man.stdout);
    assert!(text.starts_with(".TH FCOPY 1 "));
    assert!(text.contains(".SH OPTIONS"));
}
