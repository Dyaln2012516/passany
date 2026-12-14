// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

//! Compiles the UI and packs the app (PASSANY_PAYLOAD, default target/release/passany.exe).
use std::path::PathBuf;

fn main() {
    slint_build::compile("ui/setup.slint").unwrap();
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let payload = std::env::var("PASSANY_PAYLOAD")
        .map(PathBuf::from)
        .unwrap_or_else(|_| root.join("../../target/release/passany.exe"));
    println!("cargo:rerun-if-env-changed=PASSANY_PAYLOAD");
    println!("cargo:rerun-if-changed={}", payload.display());
    let bytes = std::fs::read(&payload).unwrap_or_default();
    let packed = miniz_oxide::deflate::compress_to_vec_zlib(&bytes, 9);
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("payload.z");
    std::fs::write(out, packed).unwrap();
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../passany/assets/icon.ico");
        res.set("ProductName", "PassAny");
        res.set("FileDescription", "PassAny Setup");
        res.compile().unwrap();
    }
}
