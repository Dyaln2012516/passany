// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

//! Start at login. Windows: the HKCU Run value the installer writes. macOS: a LaunchAgent.
#[cfg(target_os = "windows")]
use std::process::Command;

#[cfg(target_os = "windows")]
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

#[cfg(target_os = "macos")]
fn plist_path() -> Option<std::path::PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(std::path::PathBuf::from(home).join("Library/LaunchAgents/app.passany.plist"))
}

pub fn is_enabled() -> bool {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        return Command::new("reg")
            .args(["query", RUN_KEY, "/v", "PassAny"])
            .creation_flags(0x0800_0000)
            .output()
            .is_ok_and(|o| o.status.success());
    }
    #[cfg(target_os = "macos")]
    {
        return plist_path().is_some_and(|p| p.exists());
    }
    #[allow(unreachable_code)]
    false
}

pub fn set(on: bool) -> bool {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        let mut cmd = Command::new("reg");
        if on {
            cmd.args(["add", RUN_KEY, "/v", "PassAny", "/t", "REG_SZ", "/d"])
                .arg(format!("\"{}\"", exe.display()))
                .arg("/f");
        } else {
            cmd.args(["delete", RUN_KEY, "/v", "PassAny", "/f"]);
        }
        return cmd
            .creation_flags(0x0800_0000)
            .status()
            .is_ok_and(|s| s.success());
    }
    #[cfg(target_os = "macos")]
    {
        let Some(path) = plist_path() else {
            return false;
        };
        if !on {
            return std::fs::remove_file(&path).is_ok() || !path.exists();
        }
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        let text = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict>\n<key>Label</key><string>app.passany</string>\n<key>ProgramArguments</key><array><string>{}</string></array>\n<key>RunAtLoad</key><true/>\n<key>ProcessType</key><string>Interactive</string>\n</dict></plist>\n",
            exe.display().to_string().replace('&', "&amp;").replace('<', "&lt;")
        );
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        return std::fs::write(&path, text).is_ok();
    }
    #[allow(unreachable_code)]
    {
        let _ = on;
        false
    }
}
