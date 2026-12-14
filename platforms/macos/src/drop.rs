// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

//! Finder/desktop folder under the cursor (AX + CGWindowList + AppleScript).
//! CF Create/Copy objects released once via Owned; never release Get/NULL.
use std::ffi::{c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::ptr;

type CFRef = *const c_void;

/// An owned CF object (Create/Copy rule). Released once on drop.
struct Owned(CFRef);

impl Owned {
    fn new(ptr: CFRef) -> Option<Self> {
        (!ptr.is_null()).then_some(Owned(ptr))
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}

fn cfstr(s: &str) -> Option<Owned> {
    let c = CString::new(s).ok()?;
    Owned::new(unsafe { CFStringCreateWithCString(ptr::null(), c.as_ptr(), 0x0800_0100) })
}

fn attr(el: &Owned, name: &str) -> Option<Owned> {
    let name = cfstr(name)?;
    let mut value: CFRef = ptr::null();
    let rc = unsafe { AXUIElementCopyAttributeValue(el.0, name.0, &mut value) };
    if rc != 0 {
        return None;
    }
    Owned::new(value)
}

fn string_of(value: &Owned) -> Option<String> {
    unsafe {
        if CFGetTypeID(value.0) != CFStringGetTypeID() {
            return None;
        }
        let mut buf = vec![0 as std::os::raw::c_char; 4096];
        if CFStringGetCString(value.0, buf.as_mut_ptr(), buf.len() as isize, 0x0800_0100) == 0 {
            return None;
        }
        Some(CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned())
    }
}

fn path_of(value: &Owned) -> Option<PathBuf> {
    unsafe {
        if CFGetTypeID(value.0) == CFURLGetTypeID() {
            let mut buf = vec![0u8; 4096];
            if CFURLGetFileSystemRepresentation(value.0, 1, buf.as_mut_ptr(), buf.len() as isize)
                == 0
            {
                return None;
            }
            let s = CStr::from_ptr(buf.as_ptr() as *const _)
                .to_string_lossy()
                .into_owned();
            return (!s.is_empty()).then(|| PathBuf::from(s));
        }
    }
    let s = string_of(value)?;
    if s.starts_with("file://") {
        crate::pasteboard::path_from_file_url(&s)
    } else if s.starts_with('/') {
        Some(PathBuf::from(s))
    } else {
        None
    }
}

fn element_path(el: &Owned) -> Option<PathBuf> {
    ["AXDocument", "AXURL"]
        .iter()
        .filter_map(|name| attr(el, name))
        .find_map(|v| path_of(&v))
}

/// Folder of first AXURL item under el (bounded BFS).
fn folder_of_items(el: &Owned) -> Option<PathBuf> {
    let mut queue = std::collections::VecDeque::new();
    queue.push_back((Owned::new(unsafe { CFRetain(el.0) })?, 0u8));
    let mut visited = 0;
    while let Some((cur, depth)) = queue.pop_front() {
        visited += 1;
        if visited > 400 {
            break;
        }
        if let Some(path) = attr(&cur, "AXURL").and_then(|v| path_of(&v)) {
            if let Some(parent) = path.parent() {
                return Some(parent.to_path_buf());
            }
        }
        if depth >= 6 {
            continue;
        }
        let Some(kids) = attr(&cur, "AXChildren") else {
            continue;
        };
        unsafe {
            if CFGetTypeID(kids.0) != CFArrayGetTypeID() {
                continue;
            }
            for i in 0..CFArrayGetCount(kids.0) {
                // Get rule: retain to own it past the array's lifetime.
                let child = CFArrayGetValueAtIndex(kids.0, i);
                if let Some(child) = Owned::new(if child.is_null() {
                    child
                } else {
                    CFRetain(child)
                }) {
                    queue.push_back((child, depth + 1));
                }
            }
        }
    }
    None
}

/// Finder folder under a Cocoa point (skips windows whose target is unavailable).
fn finder_folder_at(x: f32, y: f32) -> Option<PathBuf> {
    let list = Owned::new(unsafe {
        CGWindowListCopyWindowInfo(
            CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY | CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS,
            CG_NULL_WINDOW_ID,
        )
    })?;
    let n = unsafe { CFArrayGetCount(list.0) };
    let h = unsafe { CGDisplayBounds(CGMainDisplayID()).size.height };
    let qy = h - y as f64;
    for i in 0..n {
        let info = unsafe { CFArrayGetValueAtIndex(list.0, i) };
        if info.is_null() {
            continue;
        }
        if dict_i64(info, "kCGWindowLayer").unwrap_or(-1) != 0 {
            continue;
        }
        let Some(pid) = dict_i64(info, "kCGWindowOwnerPID") else {
            continue;
        };
        if !pid_is_finder(pid as i32) {
            continue;
        }
        let Some(b) = dict_ref(info, "kCGWindowBounds") else {
            continue;
        };
        let (Some(l), Some(t), Some(w), Some(hh)) = (
            dict_f64(b, "X"),
            dict_f64(b, "Y"),
            dict_f64(b, "Width"),
            dict_f64(b, "Height"),
        ) else {
            continue;
        };
        if !(l..=l + w).contains(&(x as f64)) || !(t..=t + hh).contains(&qy) {
            continue;
        }
        if let Some(path) = dict_i64(info, "kCGWindowNumber").and_then(finder_target_id) {
            return Some(path);
        }
    }
    None
}

fn pid_is_finder(pid: i32) -> bool {
    let mut buf = vec![0u8; 1024];
    let n = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr() as *mut c_void, buf.len() as u32) };
    n > 0
        && String::from_utf8_lossy(&buf[..n as usize])
            .ends_with("/Finder.app/Contents/MacOS/Finder")
}

fn dict_ref(dict: CFRef, key: &str) -> Option<CFRef> {
    let k = cfstr(key)?;
    let v = unsafe { CFDictionaryGetValue(dict, k.0) };
    (!v.is_null()).then_some(v)
}

fn dict_i64(dict: CFRef, key: &str) -> Option<i64> {
    let v = dict_ref(dict, key)?;
    let mut n = 0i64;
    (unsafe { CFNumberGetValue(v, CF_NUMBER_SINT64_TYPE, &mut n as *mut _ as *mut c_void) } != 0)
        .then_some(n)
}

fn dict_f64(dict: CFRef, key: &str) -> Option<f64> {
    let v = dict_ref(dict, key)?;
    let mut n = 0f64;
    (unsafe { CFNumberGetValue(v, CF_NUMBER_FLOAT64_TYPE, &mut n as *mut _ as *mut c_void) } != 0)
        .then_some(n)
}

/// Finder window folder by CG/AppleScript window id.
fn finder_target_id(id: i64) -> Option<PathBuf> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let script = format!(
        "tell application \"Finder\" to POSIX path of (target of (first Finder window whose id is {id}) as alias)"
    );
    let mut child = Command::new("/usr/bin/osascript")
        .args(["-e", &script])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) | Err(_) => return None,
            Ok(None) if std::time::Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(20)),
        }
    }
    let mut out = String::new();
    child.stdout.take()?.read_to_string(&mut out).ok()?;
    let path = PathBuf::from(out.trim());
    path.is_dir().then_some(path)
}

fn is_finder(el: &Owned) -> bool {
    let mut pid = 0i32;
    if unsafe { AXUIElementGetPid(el.0, &mut pid) } != 0 {
        return false;
    }
    pid_is_finder(pid)
}

/// Folder under cursor (empty Finder windows included).
pub fn folder_under(x: f32, y: f32) -> Option<PathBuf> {
    if let Some(path) = finder_folder_at(x, y) {
        return Some(path);
    }
    let sys = Owned::new(unsafe { AXUIElementCreateSystemWide() })?;
    let mut hit: CFRef = ptr::null();
    let rc = unsafe { AXUIElementCopyElementAtPosition(sys.0, x, y, &mut hit) };
    drop(sys);
    if rc != 0 {
        return None;
    }
    let hit = Owned::new(hit)?;
    if !is_finder(&hit) {
        return element_path(&hit).and_then(|p| {
            if p.is_dir() {
                Some(p)
            } else {
                p.parent().map(Path::to_path_buf)
            }
        });
    }
    let mut cur = Owned::new(unsafe { CFRetain(hit.0) })?;
    for _ in 0..16 {
        let role = attr(&cur, "AXRole")
            .and_then(|v| string_of(&v))
            .unwrap_or_default();
        if role == "AXWindow" {
            return folder_of_items(&hit).or_else(|| finder_folder_at(x, y));
        }
        if role == "AXApplication" {
            return finder_folder_at(x, y);
        }
        cur = attr(&cur, "AXParent")?;
    }
    None
}

/// Move drop into folder_under, if any.
pub fn place_drop(paths: &[PathBuf], x: f32, y: f32) {
    // Drops arrive in a per-drag folder inside the downloads folder; with no
    // folder under the cursor they go to the downloads folder itself.
    let stage = paths
        .first()
        .and_then(|p| p.parent())
        .map(Path::to_path_buf);
    let Some(dest) = folder_under(x, y).or_else(|| stage.as_ref()?.parent().map(Path::to_path_buf))
    else {
        return;
    };
    for path in paths {
        if path.parent() == Some(dest.as_path()) {
            continue;
        }
        let name = path.file_name().unwrap_or_default();
        let target = passany_core::transfer::collision_name(&dest, &name.to_string_lossy());
        if std::fs::rename(path, &target).is_err() {
            eprintln!(
                "drop: could not move {} to {}",
                path.display(),
                target.display()
            );
        }
    }
    if let Some(stage) = stage {
        let _ = std::fs::remove_dir(stage);
    }
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXUIElementCreateSystemWide() -> CFRef;
    fn AXUIElementCopyElementAtPosition(app: CFRef, x: f32, y: f32, out: *mut CFRef) -> i32;
    fn AXUIElementCopyAttributeValue(el: CFRef, attr: CFRef, out: *mut CFRef) -> i32;
    fn AXUIElementGetPid(el: CFRef, pid: *mut i32) -> i32;
}

#[repr(C)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}
#[repr(C)]
struct CGPoint {
    x: f64,
    y: f64,
}
#[repr(C)]
struct CGSize {
    width: f64,
    height: f64,
}

const CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY: u32 = 1;
const CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS: u32 = 1 << 4;
const CG_NULL_WINDOW_ID: u32 = 0;
const CF_NUMBER_SINT64_TYPE: i32 = 3;
const CF_NUMBER_FLOAT64_TYPE: i32 = 16;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGWindowListCopyWindowInfo(option: u32, relative: u32) -> CFRef;
    fn CGMainDisplayID() -> u32;
    fn CGDisplayBounds(id: u32) -> CGRect;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(cf: CFRef);
    fn CFRetain(cf: CFRef) -> CFRef;
    fn CFArrayGetTypeID() -> usize;
    fn CFArrayGetCount(a: CFRef) -> isize;
    fn CFArrayGetValueAtIndex(a: CFRef, i: isize) -> CFRef;
    fn CFDictionaryGetValue(dict: CFRef, key: CFRef) -> CFRef;
    fn CFNumberGetValue(n: CFRef, ty: i32, out: *mut c_void) -> u8;
    fn CFGetTypeID(cf: CFRef) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFURLGetTypeID() -> usize;
    fn CFStringCreateWithCString(alloc: CFRef, s: *const std::os::raw::c_char, enc: u32) -> CFRef;
    fn CFStringGetCString(s: CFRef, buf: *mut std::os::raw::c_char, len: isize, enc: u32) -> u8;
    fn CFURLGetFileSystemRepresentation(url: CFRef, resolve: u8, buf: *mut u8, len: isize) -> u8;
}
