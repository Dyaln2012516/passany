// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod autostart;
mod config;
mod i18n;
mod net;
mod single_instance;
mod transfers;

use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use passany_core::{Apply, Backend, Control, Identity, LocalEv, Node, PORT};
use slint::{
    ComponentHandle, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, Timer, TimerMode, VecModel,
};

use crate::config::Config;
use crate::net::{UiCmd, UiModel};

slint::include_modules!();

fn main() {
    let dir = config::config_dir();
    if let Err(error) = std::fs::create_dir_all(&dir) {
        eprintln!(
            "cannot create PassAny config directory {}: {error}",
            dir.display()
        );
        return;
    }
    #[cfg(target_os = "windows")]
    if passany_windows::activate_existing_window() {
        return;
    }
    let _instance_lock = match single_instance::InstanceLock::acquire(&dir) {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            let _ = single_instance::request_show(&dir);
            #[cfg(target_os = "windows")]
            passany_windows::activate_existing_window();
            return;
        }
        Err(error) => {
            eprintln!("cannot acquire the PassAny single-instance lock: {error}");
            return;
        }
    };
    let mut cfg = Config::load(&dir);
    if cfg.migrate_code() {
        cfg.save(&dir);
    }
    let identity = config::load_identity(&dir).unwrap_or_else(|_| {
        let id = Identity::generate().expect("identity");
        config::save_identity(&dir, &id);
        id
    });
    let host = platform_open();
    let nics = platform_nics();
    let permissions = host.note.clone();
    let mut backend = host.backend;
    let screens = backend.screens();
    let fingerprint = passany_core::hex_fp(&identity.fingerprint);
    let mut control = Control::new(&cfg.name, net::local_os());
    control.map_mods = cfg.map_modifiers;
    control.reverse = cfg.reverse_ring;

    let model = Arc::new(Mutex::new(UiModel {
        status: format!("{}  {}", cfg.name, i18n::tr(&cfg.lang, "local")),
        tiles: Vec::new(),
        layout_w: 1.0,
        layout_h: 1.0,
        fingerprint: fingerprint.clone(),
        code: cfg.code.clone(),
        permissions: permissions.clone(),
        permissions_ok: host.permissions_ok,
        device_count: 1,
        peer_count: 0,
        pair_msg: String::new(),
        pair_kind: 0,
    }));
    let (local_tx, local_rx) = tokio::sync::mpsc::unbounded_channel::<LocalEv>();
    let (apply_tx, apply_rx) = std::sync::mpsc::channel::<Apply>();
    let (ui_tx, ui_rx) = tokio::sync::mpsc::unbounded_channel::<UiCmd>();
    let paste_rx = host.paste_rx;
    let paste_slot = host.paste_slot;

    let sink = local_tx.clone();
    passany_core::set_sink(Box::new(move |ev| sink.send(ev).map_err(|e| e.0)));
    std::thread::Builder::new()
        .name("passany-input".into())
        .stack_size(512 * 1024)
        .spawn(move || input_loop(backend, local_tx, apply_rx))
        .ok();

    let model_net = model.clone();
    let cfg_net = cfg.clone();
    let dir_net = dir.clone();
    std::thread::Builder::new()
        .name("passany-net".into())
        .stack_size(512 * 1024)
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_stack_size(512 * 1024)
                .enable_all()
                .build()
                .expect("runtime");
            let node = {
                let _guard = rt.enter();
                Node::bind(format!("0.0.0.0:{PORT}").parse().unwrap(), identity).expect("bind")
            };
            rt.block_on(net::run(
                node,
                control,
                cfg_net,
                dir_net,
                nics,
                screens,
                local_rx,
                apply_tx,
                ui_rx,
                paste_rx,
                paste_slot,
                model_net,
                permissions,
            ));
        })
        .ok();

    #[cfg(target_os = "macos")]
    passany_macos::become_accessory();

    let ui = MainWindow::new().expect("window");
    // Windows: 31px title bar + 1px bottom border, 1px side borders (visible frame).
    #[cfg(target_os = "windows")]
    {
        ui.set_chrome_h(32.0);
        ui.set_chrome_w(2.0);
    }
    let tray = AppTray::new().expect("tray");
    tray.set_tray_image(tray_icon(cfg!(target_os = "macos")));
    tray.set_autostart(autostart::is_enabled());
    tray.set_txt_version(format!("PassAny {}", env!("CARGO_PKG_VERSION")).into());
    ui.set_pair_code(cfg.code.clone().into());
    ui.set_pair_code_masked(passany_core::pairing::mask_code(&cfg.code).into());
    ui.set_secret(cfg.secret.clone().into());
    ui.set_map_mods(cfg.map_modifiers);
    ui.set_reverse_ring(cfg.reverse_ring);
    ui.set_permissions(model.lock().unwrap().permissions.clone().into());
    ui.set_permissions_ok(model.lock().unwrap().permissions_ok);

    let tiles: Rc<VecModel<Tile>> = Rc::new(VecModel::from(Vec::<Tile>::new()));
    ui.set_tiles(ModelRc::from(tiles.clone()));

    let ui_tx_copy = ui_tx.clone();
    ui.on_copy_code(move || {
        let _ = ui_tx_copy.send(UiCmd::CopyCode);
    });
    let ui_tx_secret = ui_tx.clone();
    ui.on_secret_changed(move |value| {
        let _ = ui_tx_secret.send(UiCmd::Secret(value.to_string()));
    });
    let ui_weak = ui.as_weak();
    let ui_tx_pair = ui_tx.clone();
    ui.on_arm_pair(move || {
        let (code, secret) = ui_weak
            .upgrade()
            .map(|ui| {
                (
                    ui.get_enter_code().to_string(),
                    ui.get_enter_secret().to_string(),
                )
            })
            .unwrap_or_default();
        let _ = ui_tx_pair.send(UiCmd::Pair { code, secret });
    });
    let ui_tx_place = ui_tx.clone();
    ui.on_place(move |name, dx, dy| {
        let _ = ui_tx_place.send(UiCmd::Place(name.to_string(), dx, dy));
    });
    let ui_tx_jump = ui_tx.clone();
    ui.on_jump(move |device, screen| {
        let device = device.to_string();
        let _ = ui_tx_jump.send(UiCmd::Jump(device, screen));
    });
    let ui_tx_map = ui_tx.clone();
    ui.on_map_changed(move |on| {
        let _ = ui_tx_map.send(UiCmd::Map(on));
    });
    let ui_tx_rev = ui_tx.clone();
    ui.on_reverse_changed(move |on| {
        let _ = ui_tx_rev.send(UiCmd::Reverse(on));
    });
    let ui_tx_rename = ui_tx.clone();

    ui.on_open_permissions(|| {
        platform_open_permissions();
    });
    let model_perm = model.clone();
    let ui_perm = ui.as_weak();
    ui.on_refresh_permissions(move || refresh_permissions(ui_perm.clone(), model_perm.clone()));
    ui.on_rename(move |device, screen, name| {
        let _ = ui_tx_rename.send(UiCmd::Rename(device.to_string(), screen, name.to_string()));
    });
    let ui_lang = ui.as_weak();
    let tray_lang = tray.as_weak();
    let ui_tx_lang = ui_tx.clone();
    ui.on_language_changed(move |index| {
        let code = i18n::code_at(index);
        if let (Some(ui), Some(tray)) = (ui_lang.upgrade(), tray_lang.upgrade()) {
            apply_strings(&ui, &tray, code);
        }
        let _ = ui_tx_lang.send(UiCmd::Lang(code.to_string()));
    });
    ui.set_sel_name(cfg.name.clone().into());
    ui.set_lang_index(i18n::index(&cfg.lang));
    apply_strings(&ui, &tray, &cfg.lang);

    let win = ui.as_weak();
    let model_show = model.clone();
    tray.on_show_window(move || {
        if let Some(w) = win.upgrade() {
            refresh_permissions(win.clone(), model_show.clone());
            show_window(&w);
        }
    });
    let tray_pause = tray.as_weak();
    let ui_tx_pause = ui_tx.clone();
    tray.on_toggle_pause(move || {
        if let Some(tray) = tray_pause.upgrade() {
            let on = !tray.get_paused();
            tray.set_paused(on);
            let _ = ui_tx_pause.send(UiCmd::Pause(on));
            REFRESH.with(|r| r.borrow().as_ref().map(|f| f()));
        }
    });
    let tray_auto = tray.as_weak();
    tray.on_set_autostart(move |on| {
        let ok = autostart::set(on);
        if let Some(tray) = tray_auto.upgrade() {
            tray.set_autostart(if ok { on } else { !on });
        }
    });
    tray.on_quit_app(|| {
        let _ = slint::quit_event_loop();
    });
    ui.window().on_close_requested(|| {
        #[cfg(target_os = "macos")]
        unsafe {
            extern "C" {
                fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
            }
            let _ = malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
        }
        slint::CloseRequestResponse::HideWindow
    });

    let ui_timer = ui.as_weak();
    let tiles_timer = tiles.clone();
    let model_timer = model.clone();
    // The net thread kicks a refresh when the model changes; no UI polling timer.
    let tray_refresh = tray.as_weak();
    let refresh = move || {
        let Some(ui) = ui_timer.upgrade() else { return };
        if let Some(tray) = tray_refresh.upgrade() {
            let lang = LANG.with(|l| l.borrow().clone());
            let peers = model_timer.lock().map(|m| m.peer_count).unwrap_or(0);
            let mut text = if peers > 0 {
                i18n::peers(&lang, peers as usize)
            } else {
                i18n::tr(&lang, "not-connected").to_string()
            };
            if tray.get_paused() {
                text.push_str(" · ⏸");
            }
            tray.set_txt_status(text.into());
        }
        let Ok(model) = model_timer.lock() else {
            return;
        };
        ui.set_status(model.status.clone().into());
        ui.set_layout_w(model.layout_w);
        ui.set_layout_h(model.layout_h);
        if ui.get_pair_code().as_str() != model.code {
            ui.set_pair_code(model.code.clone().into());
            ui.set_pair_code_masked(passany_core::pairing::mask_code(&model.code).into());
        }
        ui.set_pair_msg(model.pair_msg.clone().into());
        ui.set_pair_kind(model.pair_kind);
        ui.set_permissions(model.permissions.clone().into());
        ui.set_permissions_ok(model.permissions_ok);
        ui.set_device_count(model.device_count);
        ui.set_peer_count(model.peer_count);
        let rows: Vec<Tile> = model
            .tiles
            .iter()
            .map(|tile| Tile {
                label: tile.label.clone().into(),
                detail: tile.detail.clone().into(),
                edit: tile.edit.clone().into(),
                os: tile.os,
                x: tile.x,
                y: tile.y,
                w: tile.w,
                h: tile.h,
                device: tile.device,
                name: tile.name.clone().into(),
                screen: tile.screen,
                hot: tile.hot,
            })
            .collect();
        // Replacing the whole model every tick rebuilt each tile, so a press
        // and its release landed on different TouchAreas and clicks (select,
        // rename, jump) never fired. Only touch rows that changed.
        if tiles_timer.row_count() != rows.len() {
            tiles_timer.set_vec(rows);
        } else {
            for (i, row) in rows.into_iter().enumerate() {
                let old = tiles_timer.row_data(i);
                if old.as_ref() != Some(&row) {
                    // A rename from the other side refreshes an untouched edit box.
                    if let Some(old) = old {
                        if row.name == ui.get_sel_name()
                            && row.screen == ui.get_sel_screen()
                            && ui.get_screen_name() == old.edit
                        {
                            ui.set_screen_name(row.edit.clone());
                        }
                    }
                    tiles_timer.set_row_data(i, row);
                }
            }
        }
    };
    REFRESH.with(|r| *r.borrow_mut() = Some(Box::new(refresh)));
    let _ = net::UI_KICK.set(Box::new(|| {
        if !KICKED.swap(true, Ordering::SeqCst) {
            let _ = slint::invoke_from_event_loop(|| {
                KICKED.store(false, Ordering::SeqCst);
                REFRESH.with(|r| r.borrow().as_ref().map(|f| f()));
            });
        }
    }));
    REFRESH.with(|r| r.borrow().as_ref().map(|f| f()));

    refresh_permissions(ui.as_weak(), model.clone());
    ui.show().expect("show");

    let show_timer = Timer::default();
    {
        let ui_show = ui.as_weak();
        let dir_show = dir.clone();
        show_timer.start(TimerMode::Repeated, Duration::from_millis(100), move || {
            if single_instance::take_show_request(&dir_show) {
                if let Some(ui) = ui_show.upgrade() {
                    show_window(&ui);
                }
            }
        });
    }

    #[cfg(target_os = "windows")]
    let mut main_hwnd: isize = 0;
    {
        use slint::winit_030::{winit::dpi::LogicalSize, WinitWindowAccessor};
        let h = 346.0 - ui.get_chrome_h() as f64;
        let chrome_w = ui.get_chrome_w() as f64;
        ui.window().with_winit_window(|w| {
            w.set_min_inner_size(Some(LogicalSize::new(560.0 - chrome_w, h)));
            #[cfg(target_os = "windows")]
            {
                use slint::winit_030::winit::platform::windows::WindowExtWindows;
                use slint::winit_030::winit::raw_window_handle::{
                    HasWindowHandle, RawWindowHandle,
                };
                w.set_skip_taskbar(true);
                if let Ok(handle) = w.window_handle() {
                    if let RawWindowHandle::Win32(win) = handle.as_raw() {
                        main_hwnd = win.hwnd.get();
                        passany_windows::skip_taskbar(main_hwnd);
                    }
                }
                if main_hwnd == 0 {
                    passany_windows::skip_taskbar_this_process();
                }
            }
        });
    }
    #[cfg(target_os = "macos")]
    let pressure_timer = Timer::default();
    #[cfg(target_os = "macos")]
    {
        pressure_timer.start(
            TimerMode::SingleShot,
            Duration::from_millis(800),
            || unsafe {
                extern "C" {
                    fn malloc_zone_pressure_relief(
                        zone: *mut std::ffi::c_void,
                        goal: usize,
                    ) -> usize;
                }
                for _ in 0..3 {
                    let _ = malloc_zone_pressure_relief(std::ptr::null_mut(), usize::MAX);
                }
            },
        );
    }
    #[cfg(target_os = "windows")]
    let taskbar_timer = Timer::default();
    #[cfg(target_os = "windows")]
    {
        // winit can restore APPWINDOW after the first style pass; hit it a few times.
        let hwnd = main_hwnd;
        let ticks = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let ticks_t = ticks.clone();
        taskbar_timer.start(TimerMode::Repeated, Duration::from_millis(150), move || {
            // Stop after ~6s; recreating ITaskbarList forever is pure churn.
            if ticks_t.fetch_add(1, std::sync::atomic::Ordering::Relaxed) > 40 {
                return;
            }
            if hwnd != 0 {
                passany_windows::skip_taskbar(hwnd);
            } else {
                passany_windows::skip_taskbar_this_process();
            }
        });
    }
    // Blink a red dot on the tray icon and refresh the task list while files move.
    let tray_timer = Timer::default();
    {
        let tray = tray.as_weak();
        let mut blink = false;
        let mut shown = 0usize;
        tray_timer.start(TimerMode::Repeated, Duration::from_millis(500), move || {
            let Some(tray) = tray.upgrade() else {
                return;
            };
            let tasks = transfers::lines();
            if !tasks.is_empty() || shown != 0 {
                let items: Vec<slint::SharedString> = tasks.iter().map(|t| t.into()).collect();
                tray.set_tasks(Rc::new(slint::VecModel::from(items)).into());
            }
            let was_on = blink;
            blink = !tasks.is_empty() && !blink;
            let mono = cfg!(target_os = "macos");
            if blink {
                tray.set_tray_image(tray_icon_dot(mono, mono && passany_macos_dark()));
                #[cfg(target_os = "macos")]
                passany_macos::set_tray_template(false);
            } else if was_on {
                tray.set_tray_image(tray_icon(mono));
                #[cfg(target_os = "macos")]
                passany_macos::set_tray_template(true);
            }
            shown = tasks.len();
        });
    }
    #[cfg(target_os = "macos")]
    {
        // The status item exists once the loop runs; mark it a template image then.
        let t = Timer::default();
        t.start(
            TimerMode::SingleShot,
            Duration::from_millis(600),
            passany_macos::mark_tray_template,
        );
        slint::run_event_loop_until_quit().expect("event loop");
        drop(t);
    }
    #[cfg(not(target_os = "macos"))]
    slint::run_event_loop_until_quit().expect("event loop");
    #[cfg(target_os = "macos")]
    drop(pressure_timer);
    #[cfg(target_os = "windows")]
    drop(taskbar_timer);
    drop(show_timer);
    drop(tray_timer);
}

fn show_window(ui: &MainWindow) {
    let _ = ui.show();
    {
        use slint::winit_030::WinitWindowAccessor;
        ui.window().with_winit_window(|native| {
            native.set_minimized(false);
            native.focus_window();
            #[cfg(target_os = "windows")]
            {
                use slint::winit_030::winit::platform::windows::WindowExtWindows;
                native.set_skip_taskbar(true);
            }
        });
    }
    #[cfg(target_os = "windows")]
    passany_windows::skip_taskbar_this_process();
    #[cfg(target_os = "macos")]
    passany_macos::activate_app();
}

fn passany_macos_dark() -> bool {
    #[cfg(target_os = "macos")]
    return passany_macos::menu_bar_dark();
    #[cfg(not(target_os = "macos"))]
    false
}

fn apply_strings(ui: &MainWindow, tray: &AppTray, lang: &str) {
    let t = |key: &str| -> slint::SharedString { i18n::tr(lang, key).into() };
    ui.set_txt_screens(t("screens"));
    ui.set_txt_hint(t("hint"));
    ui.set_txt_screen_ph(t("screen-name"));
    ui.set_txt_secret_ph(t("secret-ph"));
    ui.set_txt_peer_secret_ph(t("peer-secret-ph"));
    ui.set_txt_pair_ph(t("pair-code"));
    ui.set_txt_pair(t("pair"));
    ui.set_txt_map(t("map"));
    ui.set_txt_reverse(t("reverse"));
    ui.set_txt_add_device(t("add-device"));
    ui.set_txt_perm_ok(t("perm-ok"));
    ui.set_txt_perm_missing(t("perm-missing"));
    ui.set_txt_perm_ax(t("perm-ax"));
    ui.set_txt_perm_im(t("perm-im"));
    ui.set_txt_perm_fw(t("perm-fw"));
    tray.set_txt_show(t("show-main"));
    tray.set_txt_pause(t("pause"));
    tray.set_txt_resume(t("resume"));
    tray.set_txt_autostart(t("autostart"));
    tray.set_txt_quit(t("quit"));
    tray.set_txt_tasks(t("tasks"));
    tray.set_txt_no_tasks(t("no-tasks"));
    LANG.with(|l| *l.borrow_mut() = lang.to_string());
    REFRESH.with(|r| r.borrow().as_ref().map(|f| f()));
}

thread_local! {
    static LANG: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    static REFRESH: std::cell::RefCell<Option<Box<dyn Fn()>>> = const { std::cell::RefCell::new(None) };
}
static KICKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Drain the apply queue and collapse consecutive absolute mouse samples (summing
/// wheel). Keys and clipboard stay in order relative to mouse edges.
fn drain_apply(rx: &std::sync::mpsc::Receiver<Apply>, first: Apply) -> Vec<Apply> {
    let mut raw = vec![first];
    while let Ok(cmd) = rx.try_recv() {
        raw.push(cmd);
    }
    let mut out: Vec<Apply> = Vec::with_capacity(raw.len());
    for cmd in raw {
        match cmd {
            Apply::Capture(false) => match out.last() {
                // A repeated release is redundant, but one after a move still
                // has to run: that move may have been injected while driven.
                Some(Apply::Capture(false)) => {}
                _ => out.push(Apply::Capture(false)),
            },
            Apply::Mouse {
                x,
                y,
                buttons,
                wheel,
                wheel_h,
            } => {
                // Only collapse moves whose button state is unchanged. A press
                // or release is carried by the buttons field, so replacing an
                // earlier sample with different buttons would drop that click.
                // Never replace Capture(false): that release still has to run.
                let replace = match out.last() {
                    Some(Apply::Mouse {
                        buttons: prev_buttons,
                        wheel: w1,
                        wheel_h: h1,
                        ..
                    }) if *prev_buttons == buttons => {
                        Some((w1.saturating_add(wheel), h1.saturating_add(wheel_h)))
                    }
                    _ => None,
                };
                if let Some((w, h)) = replace {
                    *out.last_mut().unwrap() = Apply::Mouse {
                        x,
                        y,
                        buttons,
                        wheel: w,
                        wheel_h: h,
                    };
                } else {
                    out.push(Apply::Mouse {
                        x,
                        y,
                        buttons,
                        wheel,
                        wheel_h,
                    });
                }
            }
            other => out.push(other),
        }
    }
    out
}

fn input_loop(
    backend: Box<dyn Backend>,
    local_tx: tokio::sync::mpsc::UnboundedSender<LocalEv>,
    apply_rx: std::sync::mpsc::Receiver<Apply>,
) {
    // Apply on its own thread so remote input never waits behind poll()'s
    // timeout; poll doesn't hold the lock while it waits.
    let backend = Arc::new(Mutex::new(backend));
    let apply_backend = Arc::clone(&backend);
    std::thread::Builder::new()
        .name("passany-apply".into())
        .stack_size(512 * 1024)
        .spawn(move || {
            while let Ok(first) = apply_rx.recv() {
                let batch = drain_apply(&apply_rx, first);
                let mut backend = apply_backend.lock().expect("backend");
                for cmd in batch {
                    backend.apply(cmd);
                }
            }
        })
        .expect("passany-apply");
    // Backends that signal INPUT_WAKE let this thread sleep until an event;
    // the 200ms cap keeps their periodic poll work (pasteboard, cursor hold) going.
    let wakes = backend.lock().expect("backend").wakes();
    loop {
        let events = backend.lock().expect("backend").poll(Duration::ZERO);
        if events.is_empty() {
            if wakes {
                passany_core::INPUT_WAKE.wait(Duration::from_millis(200));
            } else {
                std::thread::sleep(Duration::from_millis(1));
            }
            continue;
        }
        for ev in events {
            if local_tx.send(ev).is_err() {
                return;
            }
        }
    }
}

/// mono: black glyph on transparent (macOS template image); else the colored app icon.
fn tray_icon(mono: bool) -> slint::Image {
    // Cache on the UI thread (slint::Image is not Sync, so no OnceLock).
    thread_local! {
        static MONO: std::cell::RefCell<Option<slint::Image>> = const { std::cell::RefCell::new(None) };
        static COLOR: std::cell::RefCell<Option<slint::Image>> = const { std::cell::RefCell::new(None) };
    }
    let cell = if mono { &MONO } else { &COLOR };
    cell.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.is_none() {
            *slot = Some(slint::Image::from_rgba8(tray_pixels(mono)));
        }
        slot.as_ref().unwrap().clone()
    })
}

fn tray_icon_dot(mono: bool, white: bool) -> slint::Image {
    // Cache on the UI thread (slint::Image is not Sync).
    thread_local! {
        static MONO: std::cell::RefCell<Option<slint::Image>> = const { std::cell::RefCell::new(None) };
        static MONO_WHITE: std::cell::RefCell<Option<slint::Image>> = const { std::cell::RefCell::new(None) };
        static COLOR: std::cell::RefCell<Option<slint::Image>> = const { std::cell::RefCell::new(None) };
    }
    let cell = match (mono, white) {
        (true, true) => &MONO_WHITE,
        (true, false) => &MONO,
        (false, _) => &COLOR,
    };
    cell.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.is_none() {
            let mut pixels = tray_pixels(mono);
            let n = pixels.width() as usize;
            for (i, p) in pixels.make_mut_slice().iter_mut().enumerate() {
                if mono && white {
                    p.r = 255;
                    p.g = 255;
                    p.b = 255;
                }
                let dx = (i % n) as f32 + 0.5 - 25.0;
                let dy = (i / n) as f32 + 0.5 - 25.0;
                let d = (dx * dx + dy * dy).sqrt();
                if d <= 6.0 {
                    let k = (6.0 - d).clamp(0.0, 1.0);
                    let blend = |c: u8, to: u8| (c as f32 * (1.0 - k) + to as f32 * k) as u8;
                    p.r = blend(p.r, 240);
                    p.g = blend(p.g, 50);
                    p.b = blend(p.b, 45);
                    p.a = p.a.max((k * 255.0) as u8);
                } else if d <= 7.5 {
                    // Clear ring so the dot reads against the glyph.
                    p.a = 0;
                }
            }
            *slot = Some(slint::Image::from_rgba8(pixels));
        }
        slot.as_ref().unwrap().clone()
    })
}

fn tray_pixels(mono: bool) -> SharedPixelBuffer<Rgba8Pixel> {
    // Same geometry as assets/icon.svg, rasterized at 32×32.
    const N: u32 = 32;
    const S: u32 = 4;
    let mut pixels = SharedPixelBuffer::<Rgba8Pixel>::new(N, N);
    for (i, pixel) in pixels.make_mut_slice().iter_mut().enumerate() {
        let x = (i as u32) % N;
        let y = (i as u32) / N;
        let mut r = 0u32;
        let mut g = 0u32;
        let mut b = 0u32;
        let mut a = 0u32;
        for sy in 0..S {
            for sx in 0..S {
                let px = (x as f32 + (sx as f32 + 0.5) / S as f32) / N as f32 * 32.0;
                let py = (y as f32 + (sy as f32 + 0.5) / S as f32) / N as f32 * 32.0;
                let (cr, cg, cb, ca) = if mono {
                    mono_sample(px, py)
                } else {
                    icon_sample(px, py)
                };
                r += cr as u32;
                g += cg as u32;
                b += cb as u32;
                a += ca as u32;
            }
        }
        let k = S * S;
        *pixel = Rgba8Pixel {
            r: (r / k) as u8,
            g: (g / k) as u8,
            b: (b / k) as u8,
            a: (a / k) as u8,
        };
    }
    pixels
}

fn mono_sample(px: f32, py: f32) -> (u8, u8, u8, u8) {
    let mark = in_frame(px, py, Frame::new(3.6, 5.4, 11.0, 21.2, 2.0, 3.0))
        || in_frame(px, py, Frame::new(17.4, 5.4, 11.0, 21.2, 2.0, 3.0))
        || in_slash(px, py, 5.0, 26.0, 27.0, 6.0, 3.4);
    if mark {
        (0, 0, 0, 255)
    } else {
        (0, 0, 0, 0)
    }
}

fn icon_sample(px: f32, py: f32) -> (u8, u8, u8, u8) {
    if !in_round_rect(px, py, 0.0, 0.0, 32.0, 32.0, 7.0) {
        return (0, 0, 0, 0);
    }
    let mark = in_frame(px, py, Frame::new(4.6, 6.4, 10.2, 19.2, 1.8, 2.7))
        || in_frame(px, py, Frame::new(17.2, 6.4, 10.2, 19.2, 1.8, 2.7))
        || in_slash(px, py, 6.2, 25.6, 25.8, 6.4, 3.2);
    if mark {
        (255, 255, 255, 255)
    } else {
        (0x0A, 0x0A, 0x0C, 255)
    }
}

fn in_round_rect(px: f32, py: f32, x: f32, y: f32, w: f32, h: f32, rad: f32) -> bool {
    if w <= 0.0 || h <= 0.0 {
        return false;
    }
    let rad = rad.min(w * 0.5).min(h * 0.5);
    let ix = px.clamp(x + rad, x + w - rad);
    let iy = py.clamp(y + rad, y + h - rad);
    let dx = px - ix;
    let dy = py - iy;
    dx * dx + dy * dy <= rad * rad
}

struct Frame {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    rad: f32,
    stroke: f32,
}

impl Frame {
    fn new(x: f32, y: f32, w: f32, h: f32, rad: f32, stroke: f32) -> Self {
        Self {
            x,
            y,
            w,
            h,
            rad,
            stroke,
        }
    }
}

fn in_frame(px: f32, py: f32, frame: Frame) -> bool {
    let half = frame.stroke * 0.5;
    let outer = in_round_rect(
        px,
        py,
        frame.x - half,
        frame.y - half,
        frame.w + frame.stroke,
        frame.h + frame.stroke,
        frame.rad + half,
    );
    let inner = in_round_rect(
        px,
        py,
        frame.x + half,
        frame.y + half,
        frame.w - frame.stroke,
        frame.h - frame.stroke,
        (frame.rad - half).max(0.0),
    );
    outer && !inner
}

fn in_slash(px: f32, py: f32, x0: f32, y0: f32, x1: f32, y1: f32, stroke: f32) -> bool {
    let half = stroke * 0.5;
    let dx = x1 - x0;
    let dy = y1 - y0;
    let len = (dx * dx + dy * dy).sqrt();
    let ux = dx / len;
    let uy = dy / len;
    let vx = px - x0;
    let vy = py - y0;
    let along = vx * ux + vy * uy;
    let perp = vx * -uy + vy * ux;
    (-half..=len + half).contains(&along) && perp.abs() <= half
}

#[allow(unreachable_code)]
fn platform_open() -> PlatformHost {
    #[cfg(target_os = "linux")]
    {
        let host = passany_linux::open();
        return PlatformHost {
            backend: host.backend,
            paste_rx: host.paste_rx,
            paste_slot: host.paste_slot,
            note: host.note,
            permissions_ok: host.permissions_ok,
        };
    }
    #[cfg(target_os = "macos")]
    {
        let host = passany_macos::open();
        return PlatformHost {
            backend: host.backend,
            paste_rx: host.paste_rx,
            paste_slot: host.paste_slot,
            note: host.note,
            permissions_ok: host.permissions_ok,
        };
    }
    #[cfg(target_os = "windows")]
    {
        let host = passany_windows::open();
        return PlatformHost {
            backend: host.backend,
            paste_rx: host.paste_rx,
            paste_slot: host.paste_slot,
            note: host.note,
            permissions_ok: host.permissions_ok,
        };
    }
    unreachable!()
}

fn platform_nics() -> Vec<passany_core::Nic> {
    #[cfg(target_os = "linux")]
    {
        return passany_linux::nics();
    }
    #[cfg(target_os = "macos")]
    {
        return passany_macos::nics();
    }
    #[cfg(target_os = "windows")]
    {
        return passany_windows::nics();
    }
    #[allow(unreachable_code)]
    Vec::new()
}

struct PlatformHost {
    backend: Box<dyn Backend>,
    paste_rx: std::sync::mpsc::Receiver<u64>,
    paste_slot: Arc<passany_core::PasteSlot>,
    note: String,
    permissions_ok: bool,
}

/// Re-check permissions off the UI thread (Windows asks netsh, which is slow).
fn refresh_permissions(ui: slint::Weak<MainWindow>, model: Arc<Mutex<UiModel>>) {
    std::thread::spawn(move || {
        let (ok, text) = platform_permissions();
        if let Ok(mut m) = model.lock() {
            m.permissions_ok = ok;
            m.permissions = text.clone();
        }
        let _ = ui.upgrade_in_event_loop(move |ui| {
            ui.set_permissions_ok(ok);
            ui.set_permissions(text.into());
        });
    });
}

fn platform_permissions() -> (bool, String) {
    #[cfg(target_os = "macos")]
    {
        return passany_macos::permission_status();
    }
    #[cfg(target_os = "windows")]
    {
        return passany_windows::permission_status();
    }
    #[cfg(target_os = "linux")]
    {
        return (true, String::new());
    }
    #[allow(unreachable_code)]
    (true, String::new())
}

fn platform_open_permissions() {
    #[cfg(target_os = "macos")]
    {
        passany_macos::open_permission_settings();
    }
    #[cfg(target_os = "windows")]
    {
        passany_windows::open_permission_settings();
    }
}

#[cfg(test)]
mod drain_apply_tests {
    use super::*;

    fn mouse(x: f32) -> Apply {
        Apply::Mouse {
            x,
            y: 1.0,
            buttons: 0,
            wheel: 0,
            wheel_h: 0,
        }
    }

    #[test]
    fn capture_false_after_a_move_is_kept() {
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(Apply::Capture(false)).unwrap();
        tx.send(Apply::Capture(false)).unwrap();
        let out = drain_apply(&rx, mouse(1.0));
        assert!(
            matches!(out.as_slice(), [Apply::Mouse { .. }, Apply::Capture(false)]),
            "{out:?}"
        );
    }

    #[test]
    fn repeated_capture_false_is_collapsed() {
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(Apply::Capture(false)).unwrap();
        let out = drain_apply(&rx, Apply::Capture(false));
        assert_eq!(out.len(), 1, "{out:?}");
    }
}
