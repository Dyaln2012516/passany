// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

//! Best-effort inbound allow for this exe. Needs elevation; no-ops otherwise.
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn ensure_inbound() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    // Portable copy (passany-data next to the exe): leave no system state.
    if exe
        .parent()
        .is_some_and(|d| d.join("passany-data").is_dir())
    {
        return;
    }
    let exe = exe.to_string_lossy().replace('\u{27}', "''");
    let script = format!(
        "$n='passany'; $p='{exe}'; if (-not (Get-NetFirewallRule -DisplayName $n -ErrorAction SilentlyContinue)) {{ New-NetFirewallRule -DisplayName $n -Direction Inbound -Program $p -Action Allow -Profile Any | Out-Null }}"
    );
    let _ = Command::new("powershell")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &script,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// True when the inbound rule exists (netsh exits 0 only if it finds one).
pub fn rule_present() -> bool {
    Command::new("netsh")
        .args(["advfirewall", "firewall", "show", "rule", "name=passany"])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_or(false, |s| s.success())
}

pub fn permission_status() -> (bool, String) {
    let ok = rule_present();
    (ok, if ok { String::new() } else { "Firewall".into() })
}

pub fn open_permission_settings() {
    let _ = Command::new("control.exe")
        .arg("firewall.cpl")
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}
