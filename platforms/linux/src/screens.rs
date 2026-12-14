// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

use std::fs;
use std::path::Path;

use passany_core::ScreenInfo;

/// Connected DRM connectors. Used when XRandR and the portal are unavailable.
pub fn drm_screens() -> Vec<ScreenInfo> {
    let mut out = Vec::new();
    let Ok(dir) = fs::read_dir("/sys/class/drm") else {
        return out;
    };
    for ent in dir.flatten() {
        let path = ent.path();
        let status = fs::read_to_string(path.join("status")).unwrap_or_default();
        if !status.to_ascii_lowercase().contains("connected") {
            continue;
        }
        let modes = fs::read_to_string(path.join("modes")).unwrap_or_default();
        let Some((w, h)) = modes.lines().next().and_then(parse_mode) else {
            continue;
        };
        let index = out.len() as u8;
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("drm")
            .to_string();
        out.push(ScreenInfo {
            index,
            x: out.iter().map(|s| s.width as i32).sum(),
            y: 0,
            width: w,
            height: h,
            dpi: dpi_from_edid(&fs::read(path.join("edid")).unwrap_or_default(), w).unwrap_or(96.0),
            name,
        });
    }
    out
}

/// EDID bytes 21–22 are the maximum image size in centimetres.
pub fn dpi_from_edid(bytes: &[u8], px_w: u32) -> Option<f32> {
    if bytes.len() < 23 || px_w == 0 {
        return None;
    }
    let cm = bytes[21] as f32;
    if cm < 1.0 {
        return None;
    }
    let dpi = px_w as f32 / (cm * 10.0) * 25.4;
    (30.0..=800.0).contains(&dpi).then_some(dpi)
}

fn parse_mode(line: &str) -> Option<(u32, u32)> {
    let (w, h) = line.trim().split_once('x')?;
    Some((w.parse().ok()?, h.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edid_centimetres_become_dpi() {
        let mut bytes = vec![0u8; 128];
        bytes[21] = 53;
        let dpi = dpi_from_edid(&bytes, 1920).unwrap();
        assert!((dpi - 92.0).abs() < 2.0, "{dpi}");
        assert!(dpi_from_edid(&[0, 1], 1920).is_none());
    }
}

pub fn wireless(name: &str) -> bool {
    Path::new("/sys/class/net")
        .join(name)
        .join("wireless")
        .exists()
        || name.starts_with("wl")
        || name.contains("wifi")
}
