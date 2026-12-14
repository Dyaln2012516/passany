// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

fn main() {
    slint_build::compile("ui/main.slint").unwrap();
    println!("cargo:rerun-if-changed=assets/icon.ico");
    match std::env::var("CARGO_CFG_TARGET_OS").ok().as_deref() {
        Some("windows") => embed_windows_icon(),
        // App-menu name for the bundle-less binary.
        Some("macos") => {
            println!("cargo:rerun-if-changed=assets/Info.plist");
            let plist = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap())
                .join("assets/Info.plist");
            println!(
                "cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,__info_plist,{}",
                plist.display()
            );
        }
        _ => {}
    }
}

#[cfg(target_os = "windows")]
fn embed_windows_icon() {
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/icon.ico");
    for key in ["ProductName", "FileDescription"] {
        res.set(key, "PassAny");
    }
    res.compile().unwrap();
}

#[cfg(not(target_os = "windows"))]
fn embed_windows_icon() {}
