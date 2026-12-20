// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

//! PassAny Setup: per-user install, shortcuts, sign-in startup, firewall rule and
//! an uninstaller (this same exe, copied as uninstall.exe, run with --uninstall).
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::process::Command;

slint::include_modules!();

static PAYLOAD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/payload.z"));
const EXE: &str = "PassAny.exe";
const UNINSTALL_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\PassAny";
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

fn main() {
    let uninstall = std::env::args().any(|a| a == "--uninstall")
        || std::env::current_exe()
            .ok()
            .map(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().eq_ignore_ascii_case("uninstall.exe"))
                    .unwrap_or(false)
            })
            .unwrap_or(false);
    let ui = Setup::new().expect("window");
    ui.set_zh(sys::zh());
    ui.set_version(env!("CARGO_PKG_VERSION").into());
    ui.set_install_dir(default_dir().display().to_string().into());
    if uninstall {
        ui.set_page(10);
    }
    let weak = ui.as_weak();
    ui.on_drag(move || {
        use slint::winit_030::WinitWindowAccessor;
        if let Some(ui) = weak.upgrade() {
            ui.window().with_winit_window(|w| {
                let _ = w.drag_window();
            });
        }
    });
    let weak = ui.as_weak();
    ui.on_browse(move || {
        if let (Some(ui), Some(dir)) = (weak.upgrade(), sys::pick_folder()) {
            let dir = PathBuf::from(dir);
            let dir = if dir.ends_with("PassAny") {
                dir
            } else {
                dir.join("PassAny")
            };
            ui.set_install_dir(dir.display().to_string().into());
        }
    });
    ui.on_cancel(|| {
        let _ = slint::quit_event_loop();
    });
    let weak = ui.as_weak();
    ui.on_finish(move || {
        let mut close = true;
        if let Some(ui) = weak.upgrade() {
            if ui.get_page() == 4 && ui.get_launch() && ui.get_error().is_empty() {
                let exe = PathBuf::from(ui.get_install_dir().as_str()).join(EXE);
                let result = exe
                    .parent()
                    .map(|dir| Command::new(&exe).current_dir(dir).spawn())
                    .unwrap_or_else(|| Command::new(&exe).spawn());
                if let Err(error) = result {
                    let message = if ui.get_zh() {
                        format!("启动失败：{error}")
                    } else {
                        format!("Launch failed: {error}")
                    };
                    ui.set_error(message.into());
                    close = false;
                }
            }
        }
        if close {
            let _ = slint::quit_event_loop();
        }
    });
    let weak = ui.as_weak();
    ui.on_install(move || {
        let Some(ui) = weak.upgrade() else { return };
        ui.set_page(3);
        let opts = (ui.get_autostart(), ui.get_desktop());
        let dir = PathBuf::from(ui.get_install_dir().as_str());
        let zh = ui.get_zh();
        let weak = weak.clone();
        std::thread::spawn(move || {
            let report = |p: f32, zh_text: &'static str, en: &'static str| {
                let w = weak.clone();
                let _ = w.upgrade_in_event_loop(move |ui| {
                    ui.set_progress(p);
                    ui.set_status(if zh { zh_text } else { en }.into());
                });
            };
            let result = install(&dir, opts.0, opts.1, &report);
            std::thread::sleep(std::time::Duration::from_millis(400));
            let _ = weak.upgrade_in_event_loop(move |ui| {
                ui.set_error(result.err().unwrap_or_default().into());
                ui.set_page(4);
            });
        });
    });
    let weak = ui.as_weak();
    ui.on_uninstall(move || {
        let Some(ui) = weak.upgrade() else { return };
        ui.set_page(11);
        let zh = ui.get_zh();
        let weak = weak.clone();
        std::thread::spawn(move || {
            let report = |p: f32, zh_text: &'static str, en: &'static str| {
                let w = weak.clone();
                let _ = w.upgrade_in_event_loop(move |ui| {
                    ui.set_progress(p);
                    ui.set_status(if zh { zh_text } else { en }.into());
                });
            };
            let dir = std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(Path::to_path_buf))
                .unwrap_or_else(default_dir);
            let result = uninstall_from(&dir, &report);
            std::thread::sleep(std::time::Duration::from_millis(400));
            let _ = weak.upgrade_in_event_loop(move |ui| {
                ui.set_error(result.err().unwrap_or_default().into());
                ui.set_page(12);
            });
        });
    });
    ui.run().expect("run");
    if uninstall {
        sys::remove_dir_later(
            &std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(Path::to_path_buf))
                .unwrap_or_default(),
        );
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn uninstall_copy_is_detected_by_filename() {
        let name = std::path::Path::new(r"D:\PassAny\uninstall.exe")
            .file_name()
            .unwrap()
            .to_string_lossy();
        assert!(name.eq_ignore_ascii_case("uninstall.exe"));
    }
}

fn default_dir() -> PathBuf {
    std::env::var("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir())
        .join("Programs")
        .join("PassAny")
}

type Report<'a> = &'a dyn Fn(f32, &'static str, &'static str);

fn install(dir: &Path, autostart: bool, desktop: bool, report: Report) -> Result<(), String> {
    let exe = dir.join(EXE);
    report(0.1, "正在关闭旧版本…", "Closing the running copy…");
    sys::stop(&exe);
    report(0.25, "正在解压文件…", "Extracting files…");
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let bytes =
        miniz_oxide::inflate::decompress_to_vec_zlib(PAYLOAD).map_err(|e| format!("{e:?}"))?;
    if bytes.is_empty() {
        return Err("empty payload".into());
    }
    std::fs::write(&exe, &bytes).map_err(|e| format!("{}: {e}", exe.display()))?;
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let un = dir.join("uninstall.exe");
    if me != un {
        std::fs::copy(&me, &un).map_err(|e| e.to_string())?;
    }
    report(0.5, "正在创建快捷方式…", "Creating shortcuts…");
    sys::shortcuts(&exe, desktop)?;
    report(0.7, "正在写入设置…", "Saving settings…");
    let quoted = format!("\"{}\"", exe.display());
    if autostart {
        sys::reg_set(RUN_KEY, "PassAny", &quoted);
    } else {
        sys::reg_delete_value(RUN_KEY, "PassAny");
    }
    let size_kb = ((bytes.len() as u64 + PAYLOAD.len() as u64) / 1024).to_string();
    for (name, value) in [
        ("DisplayName", "PassAny"),
        ("DisplayVersion", env!("CARGO_PKG_VERSION")),
        ("Publisher", "PassAny"),
        ("DisplayIcon", &exe.display().to_string()),
        ("InstallLocation", &dir.display().to_string()),
        (
            "UninstallString",
            &format!("\"{}\" --uninstall", un.display()),
        ),
    ] {
        sys::reg_set(UNINSTALL_KEY, name, value);
    }
    sys::reg_set_dword(UNINSTALL_KEY, "EstimatedSize", &size_kb);
    sys::reg_set_dword(UNINSTALL_KEY, "NoModify", "1");
    sys::reg_set_dword(UNINSTALL_KEY, "NoRepair", "1");
    report(0.85, "正在添加防火墙规则…", "Adding the firewall rule…");
    // --no-firewall: managed installs that set the rule themselves (no UAC prompt).
    if !std::env::args().any(|a| a == "--no-firewall") {
        sys::firewall(&exe, true);
    }
    report(1.0, "完成", "Done");
    Ok(())
}

fn uninstall_from(dir: &Path, report: Report) -> Result<(), String> {
    let exe = dir.join(EXE);
    report(0.15, "正在关闭 PassAny…", "Closing PassAny…");
    sys::stop(&exe);
    report(0.35, "正在删除快捷方式…", "Removing shortcuts…");
    sys::remove_shortcuts();
    report(0.55, "正在清理设置…", "Cleaning up settings…");
    sys::reg_delete_value(RUN_KEY, "PassAny");
    sys::reg_delete_key(UNINSTALL_KEY);
    report(0.75, "正在移除防火墙规则…", "Removing the firewall rule…");
    sys::firewall(&exe, false);
    report(0.9, "正在删除文件…", "Removing files…");
    let _ = std::fs::remove_file(&exe);
    report(1.0, "完成", "Done");
    Ok(())
}

#[cfg(windows)]
mod sys {
    use std::os::windows::process::CommandExt;
    use std::path::Path;
    use std::process::{Command, Stdio};

    const NO_WINDOW: u32 = 0x0800_0000;

    fn run(cmd: &str, args: &[&str]) -> bool {
        Command::new(cmd)
            .args(args)
            .creation_flags(NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    fn ps(script: &str, env: &[(&str, &str)]) -> bool {
        let mut c = Command::new("powershell");
        c.args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ]);
        for (k, v) in env {
            c.env(k, v);
        }
        c.creation_flags(NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    pub fn zh() -> bool {
        let lang = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
        lang & 0x3ff == 0x04
    }

    /// Stop every running copy before install or uninstall. PassAny uses a
    /// process-wide single-instance mutex, so an older copy in another folder
    /// would otherwise make the freshly installed copy exit immediately.
    pub fn stop(_: &Path) {
        let script =
            "Get-Process PassAny -EA SilentlyContinue | Stop-Process -Force; Start-Sleep -Milliseconds 300";
        ps(script, &[]);
    }

    pub fn shortcuts(exe: &Path, desktop: bool) -> Result<(), String> {
        let script = "$s=New-Object -ComObject WScript.Shell; function L($p){ $l=$s.CreateShortcut($p); $l.TargetPath=$env:PA_EXE; $l.WorkingDirectory=(Split-Path $env:PA_EXE); $l.IconLocation=$env:PA_EXE; $l.Save() }; L ([Environment]::GetFolderPath('Programs')+'\\PassAny.lnk'); if($env:PA_DESK -eq '1'){ L ([Environment]::GetFolderPath('Desktop')+'\\PassAny.lnk') } else { Remove-Item ([Environment]::GetFolderPath('Desktop')+'\\PassAny.lnk') -EA SilentlyContinue }";
        let ok = ps(
            script,
            &[
                ("PA_EXE", &exe.display().to_string()),
                ("PA_DESK", if desktop { "1" } else { "0" }),
            ],
        );
        ok.then_some(()).ok_or_else(|| "shortcut".to_string())
    }

    pub fn remove_shortcuts() {
        ps("foreach($f in 'Programs','Desktop'){ Remove-Item ([Environment]::GetFolderPath($f)+'\\PassAny.lnk') -EA SilentlyContinue }", &[]);
    }

    pub fn reg_set(key: &str, name: &str, value: &str) {
        run(
            "reg",
            &["add", key, "/v", name, "/t", "REG_SZ", "/d", value, "/f"],
        );
    }

    pub fn reg_set_dword(key: &str, name: &str, value: &str) {
        run(
            "reg",
            &["add", key, "/v", name, "/t", "REG_DWORD", "/d", value, "/f"],
        );
    }

    pub fn reg_delete_value(key: &str, name: &str) {
        run("reg", &["delete", key, "/v", name, "/f"]);
    }

    pub fn reg_delete_key(key: &str) {
        run("reg", &["delete", key, "/f"]);
    }

    /// Rule named "passany" for this exe only. Elevates (one UAC prompt) when needed.
    pub fn firewall(exe: &Path, add: bool) {
        let program = format!("program={}", exe.display());
        let args: Vec<&str> = if add {
            vec![
                "advfirewall",
                "firewall",
                "add",
                "rule",
                "name=passany",
                "dir=in",
                "action=allow",
                "profile=any",
                &program,
            ]
        } else {
            vec![
                "advfirewall",
                "firewall",
                "delete",
                "rule",
                "name=passany",
                &program,
            ]
        };
        // Only touch (and only ask for elevation) when the rule is missing / present.
        let listed = Command::new("netsh")
            .args([
                "advfirewall",
                "firewall",
                "show",
                "rule",
                "name=passany",
                "verbose",
            ])
            .creation_flags(NO_WINDOW)
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_lowercase())
            .unwrap_or_default();
        if listed.contains(&exe.display().to_string().to_lowercase()) == add {
            return;
        }
        if run("netsh", &args) {
            return;
        }
        let list = args
            .iter()
            .map(|a| format!("'{}'", a.replace('\'', "''")))
            .collect::<Vec<_>>()
            .join(",");
        ps(
            &format!(
                "Start-Process netsh -Verb RunAs -WindowStyle Hidden -Wait -ArgumentList {list}"
            ),
            &[],
        );
    }

    pub fn pick_folder() -> Option<String> {
        use windows::Win32::System::Com::*;
        use windows::Win32::UI::Shell::*;
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            dialog
                .SetOptions(dialog.GetOptions().ok()? | FOS_PICKFOLDERS)
                .ok()?;
            dialog.Show(None).ok()?;
            let path = dialog
                .GetResult()
                .ok()?
                .GetDisplayName(SIGDN_FILESYSPATH)
                .ok()?;
            let text = path.to_string().ok();
            CoTaskMemFree(Some(path.0 as _));
            text
        }
    }

    /// The uninstaller can't delete itself while running; cmd does it after we exit.
    pub fn remove_dir_later(dir: &Path) {
        if dir.as_os_str().is_empty() {
            return;
        }
        let _ = Command::new("cmd")
            .raw_arg(format!(
                "/c ping 127.0.0.1 -n 3 >nul & rmdir /s /q \"{}\"",
                dir.display()
            ))
            .creation_flags(NO_WINDOW)
            .spawn();
    }
}

#[cfg(not(windows))]
mod sys {
    use std::path::Path;
    pub fn zh() -> bool {
        true
    }
    pub fn stop(_: &Path) {}
    pub fn shortcuts(_: &Path, _: bool) -> Result<(), String> {
        Ok(())
    }
    pub fn remove_shortcuts() {}
    pub fn reg_set(_: &str, _: &str, _: &str) {}
    pub fn reg_set_dword(_: &str, _: &str, _: &str) {}
    pub fn reg_delete_value(_: &str, _: &str) {}
    pub fn reg_delete_key(_: &str) {}
    pub fn firewall(_: &Path, _: bool) {}
    pub fn pick_folder() -> Option<String> {
        None
    }
    pub fn remove_dir_later(_: &Path) {}
}
