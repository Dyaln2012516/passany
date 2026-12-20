// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use passany_core::{parse_fp, topology::Edge, Identity};

#[derive(Clone, Debug)]
pub struct Config {
    pub name: String,
    pub map_modifiers: bool,
    pub reverse_ring: bool,
    pub code: String,
    /// Optional secret a peer must prove when it pairs with our code.
    ///
    /// The UI restores this value after a restart. `secret_key` is still the
    /// value used by the pairing protocol, so the plaintext never leaves this
    /// process during a pairing attempt.
    pub secret: String,
    /// Argon2id key of the secret (hex), salted with our certificate
    /// fingerprint. This is the value used on the wire-facing side of the
    /// pairing implementation.
    pub secret_key: String,
    pub manual: Vec<String>,
    pub trusted: Vec<([u8; 32], String)>,
    /// Last address each paired peer was reached at, dialed at startup so a
    /// restart reconnects without waiting for LAN discovery.
    pub last_addr: Vec<([u8; 32], SocketAddr)>,
    pub ring: Vec<String>,
    pub edges: Vec<(String, Edge, String)>,
    /// `(device name, screen index, custom label)`.
    pub screen_names: Vec<(String, u8, String)>,
    pub lang: String,
    /// Device arrangement '(device, x, y)' in card units; empty = ring.
    pub layout: Vec<(String, f32, f32)>,
    pub layout_stamp: u64,
}

impl Config {
    pub fn load(dir: &Path) -> Self {
        let mut cfg = Self {
            name: hostname(),
            map_modifiers: true,
            reverse_ring: false,
            code: String::new(),
            secret: String::new(),
            secret_key: String::new(),
            manual: Vec::new(),
            trusted: Vec::new(),
            last_addr: Vec::new(),
            ring: Vec::new(),
            edges: Vec::new(),
            screen_names: Vec::new(),
            lang: "zh-CN".into(),
            layout: Vec::new(),
            layout_stamp: 0,
        };
        let Ok(text) = fs::read_to_string(dir.join("passany.conf")) else {
            return cfg;
        };
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            match key.trim() {
                "name" => cfg.name = value.trim().to_string(),
                "map_modifiers" => cfg.map_modifiers = value.trim() != "false",
                "reverse_ring" => cfg.reverse_ring = value.trim() == "true",
                "code" => cfg.code = value.trim().to_string(),
                "secret" => cfg.secret = value.trim().to_string(),
                "secret_key" => cfg.secret_key = value.trim().to_string(),
                "manual" => cfg.manual.push(value.trim().to_string()),
                "trust" => {
                    let mut parts = value.split_whitespace();
                    if let (Some(fp), Some(name)) = (parts.next(), parts.next()) {
                        if let Some(fp) = parse_fp(fp) {
                            cfg.trusted.push((fp, name.to_string()));
                        }
                    }
                }
                "addr" => {
                    let mut parts = value.split_whitespace();
                    if let (Some(fp), Some(addr)) = (parts.next(), parts.next()) {
                        if let (Some(fp), Ok(addr)) = (parse_fp(fp), addr.parse()) {
                            cfg.last_addr.push((fp, addr));
                        }
                    }
                }
                "ring" => {
                    cfg.ring = value
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect()
                }
                "edge" => {
                    let mut parts = value.split_whitespace();
                    if let (Some(from), Some(edge), Some(to)) =
                        (parts.next(), parts.next(), parts.next())
                    {
                        if let Some(edge) = parse_edge(edge) {
                            cfg.edges.push((from.to_string(), edge, to.to_string()));
                        }
                    }
                }
                "lang" => cfg.lang = crate::i18n::normalize(value).to_string(),
                "layout" => {
                    let mut parts = value.trim().splitn(3, ' ');
                    if let (Some(Ok(x)), Some(Ok(y)), Some(name)) = (
                        parts.next().map(str::parse),
                        parts.next().map(str::parse),
                        parts.next(),
                    ) {
                        cfg.layout.push((name.to_string(), x, y));
                    }
                }
                "layout_stamp" => cfg.layout_stamp = value.trim().parse().unwrap_or(0),
                "screen" => {
                    if let Some((key, name)) = value.trim().split_once('=') {
                        if let Some((device, index)) = key.split_once('/') {
                            if let Ok(index) = index.trim().parse() {
                                cfg.set_screen_name(device.trim(), index, name);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        cfg.screen_names
            .retain(|(device, _, _)| *device == cfg.name);
        cfg
    }

    pub fn save(&self, dir: &Path) {
        let _ = fs::create_dir_all(dir);
        let mut text = format!(
            "name={}\nmap_modifiers={}\nreverse_ring={}\ncode={}\nlang={}\n",
            self.name,
            self.map_modifiers,
            self.reverse_ring,
            self.code,
            crate::i18n::normalize(&self.lang)
        );
        if !self.secret.is_empty() {
            // A LineEdit is single-line, but sanitize here as config can also
            // be edited by callers outside the UI.
            let secret = self.secret.replace(['\n', '\r'], " ");
            text.push_str(&format!("secret={secret}\n"));
        }
        if !self.secret_key.is_empty() {
            text.push_str(&format!("secret_key={}\n", self.secret_key));
        }
        for manual in &self.manual {
            text.push_str(&format!("manual={manual}\n"));
        }
        for (fp, name) in &self.trusted {
            text.push_str(&format!("trust={} {name}\n", passany_core::hex_fp(fp)));
        }
        for (fp, addr) in &self.last_addr {
            if self.trusted.iter().any(|(t, _)| t == fp) {
                text.push_str(&format!("addr={} {addr}\n", passany_core::hex_fp(fp)));
            }
        }
        if !self.ring.is_empty() {
            text.push_str(&format!("ring={}\n", self.ring.join(",")));
        }
        for (from, edge, to) in &self.edges {
            text.push_str(&format!("edge={from} {} {to}\n", edge_name(*edge)));
        }
        for (name, x, y) in &self.layout {
            text.push_str(&format!(
                "layout={x} {y} {}\n",
                name.replace(['\n', '\r'], " ")
            ));
        }
        if !self.layout.is_empty() {
            text.push_str(&format!("layout_stamp={}\n", self.layout_stamp));
        }
        for (device, index, name) in &self.screen_names {
            let name = name.replace(['\n', '\r'], " ");
            text.push_str(&format!("screen={device}/{index}={name}\n"));
        }
        let _ = fs::write(dir.join("passany.conf"), text);
    }

    /// Replaces a missing or old-style (6-digit) code with an 8-character one.
    /// Returns true when the code changed. Trusted peers are kept.
    pub fn migrate_code(&mut self) -> bool {
        if passany_core::pairing::valid_code(&self.code) {
            return false;
        }
        self.code = passany_core::pairing::generate_code();
        true
    }

    pub fn screen_name(&self, device: &str, index: u8) -> Option<&str> {
        self.screen_names
            .iter()
            .find(|(name, screen, _)| name == device && *screen == index)
            .map(|(_, _, label)| label.as_str())
    }

    pub fn set_screen_name(&mut self, device: &str, index: u8, name: &str) {
        self.screen_names
            .retain(|(known, screen, _)| known != device || *screen != index);
        let name = name.trim().replace(['\n', '\r'], " ");
        if !device.is_empty() && !name.is_empty() {
            self.screen_names.push((device.to_string(), index, name));
        }
    }

    pub fn manuals(&self) -> Vec<SocketAddr> {
        self.manual
            .iter()
            .filter_map(|s| passany_core::parse_manual(s))
            .collect()
    }
}

#[allow(clippy::needless_return)]
pub fn config_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("PASSANY_CONFIG") {
        return PathBuf::from(dir);
    }
    // Portable mode: a passany-data folder next to the exe holds the config.
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|e| Some(e.parent()?.join("passany-data")))
    {
        if dir.is_dir() {
            return dir;
        }
    }
    #[cfg(target_os = "macos")]
    {
        return home().join("Library/Application Support/passany");
    }
    #[cfg(target_os = "windows")]
    {
        return std::env::var("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("passany");
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let base = std::env::var("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| home().join(".config"));
        base.join("passany")
    }
}

pub fn load_identity(dir: &Path) -> Result<Identity, String> {
    let cert = fs::read(dir.join("cert.der")).map_err(|e| e.to_string())?;
    let key = fs::read(dir.join("key.der")).map_err(|e| e.to_string())?;
    Ok(Identity::from_parts(cert, key))
}

pub fn save_identity(dir: &Path, id: &Identity) {
    let _ = fs::create_dir_all(dir);
    let _ = fs::write(dir.join("cert.der"), &id.cert_der);
    let _ = fs::write(dir.join("key.der"), &id.key_der);
}

#[cfg(not(target_os = "windows"))]
fn home() -> PathBuf {
    std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."))
}

fn hostname() -> String {
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| "passany".into())
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

fn parse_edge(text: &str) -> Option<Edge> {
    Some(match text.to_ascii_lowercase().as_str() {
        "left" => Edge::Left,
        "right" => Edge::Right,
        "top" => Edge::Top,
        "bottom" => Edge::Bottom,
        _ => return None,
    })
}

fn edge_name(edge: Edge) -> &'static str {
    match edge {
        Edge::Left => "left",
        Edge::Right => "right",
        Edge::Top => "top",
        Edge::Bottom => "bottom",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_names_persist_clear_and_stay_ours() {
        let dir = std::env::temp_dir().join(format!("passany-cfg-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut cfg = Config::load(&dir);
        cfg.name = "DESKTOP-V5N9FSI".into();
        cfg.set_screen_name("DESKTOP-V5N9FSI", 0, "Office");
        cfg.set_screen_name("laptop", 1, "Left");
        cfg.save(&dir);

        // Labels of other machines' screens are not ours to keep.
        let loaded = Config::load(&dir);
        assert_eq!(loaded.screen_name("DESKTOP-V5N9FSI", 0), Some("Office"));
        assert_eq!(loaded.screen_name("laptop", 1), None);
        assert_eq!(loaded.screen_name("DESKTOP-V5N9FSI", 1), None);

        let mut cfg = loaded;
        cfg.set_screen_name("DESKTOP-V5N9FSI", 0, "  ");
        cfg.save(&dir);
        assert_eq!(Config::load(&dir).screen_name("DESKTOP-V5N9FSI", 0), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn language_defaults_to_zh_cn_switches_and_persists() {
        let dir = std::env::temp_dir().join(format!("passany-lang-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let cfg = Config::load(&dir);
        assert_eq!(cfg.lang, "zh-CN");
        assert_eq!(crate::i18n::tr(&cfg.lang, "screens"), "屏幕");
        assert_eq!(crate::i18n::tr(&cfg.lang, "local"), "本机");

        let mut cfg = cfg;
        cfg.lang = "en".into();
        cfg.save(&dir);
        let loaded = Config::load(&dir);
        assert_eq!(loaded.lang, "en");
        assert_eq!(crate::i18n::tr(&loaded.lang, "screens"), "Screens");
        assert_eq!(crate::i18n::tr(&loaded.lang, "save"), "Save");

        let mut cfg = loaded;
        cfg.lang = "ja".into();
        cfg.save(&dir);
        let loaded = Config::load(&dir);
        assert_eq!(loaded.lang, "ja");
        assert_eq!(crate::i18n::tr(&loaded.lang, "pair"), "ペア");

        fs::write(dir.join("passany.conf"), "lang=not-a-language\n").unwrap();
        let loaded = Config::load(&dir);
        assert_eq!(loaded.lang, "zh-CN");
        assert_eq!(crate::i18n::tr(&loaded.lang, "connect"), "连接");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_numeric_code_migrates_and_trust_survives() {
        let dir = std::env::temp_dir().join(format!("passany-mig-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let fp = "ab".repeat(32);
        fs::write(
            dir.join("passany.conf"),
            format!("code=508845\nmanual=192.0.2.10:24800\ntrust={fp} win\n"),
        )
        .unwrap();
        let mut cfg = Config::load(&dir);
        assert!(cfg.migrate_code());
        assert!(passany_core::pairing::valid_code(&cfg.code));
        cfg.secret = "pair secret".into();
        cfg.secret_key = "ab".repeat(32);
        cfg.save(&dir);
        let mut loaded = Config::load(&dir);
        assert!(!loaded.migrate_code(), "a valid code is kept");
        assert_eq!(loaded.code, cfg.code);
        assert_eq!(loaded.secret, "pair secret");
        assert_eq!(loaded.secret_key, "ab".repeat(32));
        assert!(std::fs::read_to_string(dir.join("passany.conf"))
            .unwrap()
            .contains("secret_key="));
        assert_eq!(loaded.trusted.len(), 1);
        assert_eq!(loaded.manual, vec!["192.0.2.10:24800".to_string()]);
        let _ = fs::remove_dir_all(&dir);
    }
}
