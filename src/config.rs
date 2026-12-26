// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 rimix

use std::env;
use std::path::PathBuf;
use std::sync::OnceLock;

use crate::paths::{expand_user, home_dir};

/// User configuration loaded from `$XDG_CONFIG_HOME/fcopy/config.toml`
/// (or `~/.config/fcopy/config.toml`). Unknown keys are ignored, so the file
/// can grow without breaking older versions.
#[derive(Clone, Debug, Default)]
pub struct Config {
    pub backend: Option<String>,
    pub on_conflict: Option<String>,
    pub backup_suffix: Option<String>,
    pub primary: bool,
    pub install_dir: Option<PathBuf>,
}

pub fn config_path() -> Option<PathBuf> {
    if let Some(path) = env::var_os("FCOPY_CONFIG") {
        if path.is_empty() {
            return None;
        }
        return Some(PathBuf::from(path));
    }
    if let Some(config_home) = env::var_os("XDG_CONFIG_HOME") {
        if !config_home.is_empty() {
            return Some(PathBuf::from(config_home).join("fcopy").join("config.toml"));
        }
    }
    home_dir().map(|home| home.join(".config").join("fcopy").join("config.toml"))
}

fn strip_comment(line: &str) -> &str {
    let mut quote: Option<char> = None;
    for (idx, ch) in line.char_indices() {
        match ch {
            '"' | '\'' if quote == Some(ch) => quote = None,
            '"' | '\'' if quote.is_none() => quote = Some(ch),
            '#' if quote.is_none() => return &line[..idx],
            _ => {}
        }
    }
    line
}

fn unquote(value: &str) -> String {
    let value = value.trim();
    if value.len() >= 2 {
        let bytes = value.as_bytes();
        let first = bytes[0];
        let last = bytes[bytes.len() - 1];
        if (first == b'"' && last == b'"') || (first == b'\'' && last == b'\'') {
            return value[1..value.len() - 1].to_string();
        }
    }
    value.to_string()
}

fn parse_bool(value: &str) -> Option<bool> {
    match unquote(value).to_ascii_lowercase().as_str() {
        "true" | "yes" | "1" | "on" => Some(true),
        "false" | "no" | "0" | "off" => Some(false),
        _ => None,
    }
}

pub fn parse_config(text: &str) -> Config {
    let mut config = Config::default();
    let mut section = String::new();
    for raw in text.lines() {
        let line = strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_ascii_lowercase();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        match (section.as_str(), key.as_str()) {
            (_, "backend") => {
                let parsed = unquote(value).to_ascii_lowercase();
                if !parsed.is_empty() {
                    config.backend = Some(parsed);
                }
            }
            (_, "on_conflict") | ("paste", "policy") => {
                let parsed = unquote(value).to_ascii_lowercase();
                if !parsed.is_empty() {
                    config.on_conflict = Some(parsed);
                }
            }
            (_, "backup_suffix") => {
                config.backup_suffix = Some(unquote(value));
            }
            (_, "primary") => {
                if let Some(flag) = parse_bool(value) {
                    config.primary = flag;
                }
            }
            ("install", "bin_dir")
            | ("install", "dir")
            | ("install", "path")
            | (_, "install_dir") => {
                let dir = unquote(value);
                if !dir.is_empty() {
                    config.install_dir = Some(expand_user(&PathBuf::from(dir)));
                }
            }
            _ => {}
        }
    }
    config
}

fn load_once() -> &'static Config {
    static CONFIG: OnceLock<Config> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let Some(path) = config_path() else {
            return Config::default();
        };
        match std::fs::read(&path) {
            Ok(bytes) => parse_config(&String::from_utf8_lossy(&bytes)),
            Err(_) => Config::default(),
        }
    })
}

pub fn load() -> Config {
    load_once().clone()
}

fn env_nonempty(name: &str) -> Option<String> {
    env::var(name).ok().filter(|value| !value.is_empty())
}

/// Backend override from `FCOPY_BACKEND` or the config file. `auto`/`none`
/// return `None` (use automatic detection).
pub fn backend_override() -> Option<String> {
    env_nonempty("FCOPY_BACKEND")
        .or_else(|| load().backend)
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty() && value != "auto" && value != "none")
}

pub fn on_conflict() -> Option<String> {
    env_nonempty("FCOPY_ON_CONFLICT")
        .or_else(|| load().on_conflict)
        .map(|value| value.trim().to_ascii_lowercase())
}

pub fn backup_suffix() -> String {
    env_nonempty("FCOPY_BACKUP_SUFFIX")
        .or_else(|| load().backup_suffix)
        .unwrap_or_else(|| "~".to_string())
}

pub fn primary_default() -> bool {
    if let Some(value) = env_nonempty("FCOPY_PRIMARY") {
        if let Some(flag) = parse_bool(&value) {
            return flag;
        }
    }
    load().primary
}

pub fn install_dir() -> Option<PathBuf> {
    if let Some(dir) = env_nonempty("FCOPY_INSTALL_DIR") {
        return Some(expand_user(&PathBuf::from(dir)));
    }
    load().install_dir
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_flat_and_sectioned_config() {
        let config = parse_config(
            r#"
            # comment
            backend = "wayland" # trailing
            on_conflict = 'skip'
            primary = true
            [install]
            bin_dir = "~/custom bin"
            "#,
        );
        assert_eq!(config.backend.as_deref(), Some("wayland"));
        assert_eq!(config.on_conflict.as_deref(), Some("skip"));
        assert!(config.primary);
        assert_eq!(
            config.install_dir.as_deref(),
            home_dir().map(|h| h.join("custom bin")).as_deref()
        );
    }
}
