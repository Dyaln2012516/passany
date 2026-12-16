// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0
#![allow(unexpected_cfgs)]

use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use objc::declare::ClassDecl;
use objc::runtime::{Object, Sel};
use objc::{class, msg_send, sel, sel_impl};
use passany_core::clipboard::marked_private;
use passany_core::transfer::{file_uri, filenames_plist, uri_list};
use passany_core::Clip;

type PasteWait = Box<dyn Fn() -> Vec<PathBuf> + Send>;

static LAST: Mutex<String> = Mutex::new(String::new());
static PASTE: Mutex<Option<PasteWait>> = Mutex::new(None);
static READY: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static SEEN_FILES: Mutex<String> = Mutex::new(String::new());

pub fn change_count() -> i64 {
    unsafe {
        let pb: *mut Object = msg_send![class!(NSPasteboard), generalPasteboard];
        if pb.is_null() {
            return -1;
        }
        msg_send![pb, changeCount]
    }
}

pub fn read() -> Option<Clip> {
    unsafe {
        let pb: *mut Object = msg_send![class!(NSPasteboard), generalPasteboard];
        if pb.is_null() {
            return None;
        }
        let names = type_names(pb);
        if marked_private(&names) {
            return None;
        }
        let clip = Clip {
            text: string_for(pb, "public.utf8-plain-text"),
            html: string_for(pb, "public.html"),
            rtf: string_for(pb, "public.rtf"),
            png: data_for(pb, "public.png"),
            ..Clip::default()
        };
        let key = clip.text.clone().unwrap_or_default();
        let mut last = LAST.lock().ok()?;
        if key == *last && clip.html.is_none() && clip.png.is_none() {
            return None;
        }
        *last = key;
        if clip.empty() {
            None
        } else {
            Some(clip)
        }
    }
}

pub fn write(clip: &Clip) {
    unsafe {
        let pb: *mut Object = msg_send![class!(NSPasteboard), generalPasteboard];
        if pb.is_null() {
            return;
        }
        let _: isize = msg_send![pb, clearContents];
        if let Some(text) = &clip.text {
            declare_and_set(pb, "public.utf8-plain-text", text.as_bytes());
            if let Ok(mut last) = LAST.lock() {
                *last = text.clone();
            }
        }
        if let Some(html) = &clip.html {
            declare_and_set(pb, "public.html", html.as_bytes());
        }
        if let Some(rtf) = &clip.rtf {
            declare_and_set(pb, "public.rtf", rtf.as_bytes());
        }
        if let Some(png) = &clip.png {
            declare_and_set(pb, "public.png", png);
        }
    }
}

pub fn read_files() -> Option<Vec<PathBuf>> {
    unsafe {
        let pb: *mut Object = msg_send![class!(NSPasteboard), generalPasteboard];
        if pb.is_null() {
            return None;
        }
        let list = property_list(pb, "NSFilenamesPboardType");
        let paths = if !list.is_empty() {
            list
        } else {
            let url = string_for(pb, "public.file-url")?;
            vec![PathBuf::from(url.trim_start_matches("file://"))]
        };
        let key = paths
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let mut seen = SEEN_FILES.lock().ok()?;
        if key == *seen {
            return None;
        }
        *seen = key;
        Some(paths)
    }
}

pub fn arm_files(_id: u64, _names: &[String]) {
    if let Ok(mut ready) = READY.lock() {
        ready.clear();
    }
    unsafe {
        let pb: *mut Object = msg_send![class!(NSPasteboard), generalPasteboard];
        if pb.is_null() {
            return;
        }
        let _: isize = msg_send![pb, clearContents];
        let types: *mut Object = msg_send![class!(NSMutableArray), array];
        for name in ["NSFilenamesPboardType", "public.file-url", "text/uri-list"] {
            if let Some(typ) = ns_string(name) {
                let _: () = msg_send![types, addObject: typ];
            }
        }
        let provider: *mut Object = msg_send![provider_class(), new];
        let _: bool = msg_send![pb, declareTypes: types owner: provider];
    }
}

pub fn on_paste(wait: impl Fn() -> Vec<PathBuf> + Send + 'static) {
    if let Ok(mut slot) = PASTE.lock() {
        *slot = Some(Box::new(wait));
    }
}

fn provider_class() -> &'static objc::runtime::Class {
    static CLASS: OnceLock<&'static objc::runtime::Class> = OnceLock::new();
    CLASS.get_or_init(|| {
        let mut decl = ClassDecl::new("PassanyFileProvider", class!(NSObject)).expect("class");
        unsafe {
            decl.add_method(
                sel!(pasteboard:provideDataForType:),
                provide as extern "C" fn(&Object, Sel, *mut Object, *mut Object),
            );
        }
        decl.register()
    })
}

fn delivered_paths() -> Vec<PathBuf> {
    if let Ok(ready) = READY.lock() {
        if !ready.is_empty() {
            return ready.clone();
        }
    }
    let paths = PASTE
        .lock()
        .ok()
        .and_then(|mut slot| slot.take())
        .map(|wait| wait())
        .unwrap_or_default();
    if let Ok(mut ready) = READY.lock() {
        *ready = paths.clone();
    }
    if let Ok(mut seen) = SEEN_FILES.lock() {
        *seen = paths
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join("\n");
    }
    paths
}

extern "C" fn provide(_this: &Object, _: Sel, pb: *mut Object, typ: *mut Object) {
    let paths = delivered_paths();
    if paths.is_empty() || pb.is_null() {
        return;
    }
    let name = unsafe { string_of(typ) };
    let body = if name.contains("file-url") {
        file_uri(&paths[0]).into_bytes()
    } else if name.contains("uri-list") {
        uri_list(&paths).into_bytes()
    } else {
        filenames_plist(&paths).into_bytes()
    };
    unsafe {
        let data: *mut Object =
            msg_send![class!(NSData), dataWithBytes: body.as_ptr() length: body.len()];
        let _: bool = msg_send![pb, setData: data forType: typ];
    }
}

fn property_list(pb: *mut Object, type_name: &str) -> Vec<PathBuf> {
    unsafe {
        let Some(typ) = ns_string(type_name) else {
            return Vec::new();
        };
        let list: *mut Object = msg_send![pb, propertyListForType: typ];
        if list.is_null() {
            return Vec::new();
        }
        let count: usize = msg_send![list, count];
        let mut paths = Vec::new();
        for i in 0..count.min(10_000) {
            let item: *mut Object = msg_send![list, objectAtIndex: i];
            if let Some(text) = string_of_obj(item) {
                paths.push(PathBuf::from(text));
            }
        }
        paths
    }
}

unsafe fn string_of(obj: *mut Object) -> String {
    string_of_obj(obj).unwrap_or_default()
}

unsafe fn string_of_obj(obj: *mut Object) -> Option<String> {
    if obj.is_null() {
        return None;
    }
    let ptr: *const c_char = msg_send![obj, UTF8String];
    if ptr.is_null() {
        None
    } else {
        Some(CStr::from_ptr(ptr).to_string_lossy().into_owned())
    }
}

fn string_for(pb: *mut Object, type_name: &str) -> Option<String> {
    unsafe {
        let typ = ns_string(type_name)?;
        let value: *mut Object = msg_send![pb, stringForType: typ];
        if value.is_null() {
            return None;
        }
        let ptr: *const c_char = msg_send![value, UTF8String];
        if ptr.is_null() {
            None
        } else {
            Some(CStr::from_ptr(ptr).to_string_lossy().into_owned())
        }
    }
}

fn data_for(pb: *mut Object, type_name: &str) -> Option<Vec<u8>> {
    unsafe {
        let typ = ns_string(type_name)?;
        let data: *mut Object = msg_send![pb, dataForType: typ];
        if data.is_null() {
            return None;
        }
        let bytes: *const u8 = msg_send![data, bytes];
        let len: usize = msg_send![data, length];
        if bytes.is_null() || len == 0 {
            None
        } else {
            Some(std::slice::from_raw_parts(bytes, len).to_vec())
        }
    }
}

fn declare_and_set(pb: *mut Object, type_name: &str, bytes: &[u8]) {
    unsafe {
        let Some(typ) = ns_string(type_name) else {
            return;
        };
        let data: *mut Object =
            msg_send![class!(NSData), dataWithBytes: bytes.as_ptr() length: bytes.len()];
        let _: bool = msg_send![pb, setData: data forType: typ];
    }
}

fn type_names(pb: *mut Object) -> Vec<String> {
    unsafe {
        let types: *mut Object = msg_send![pb, types];
        if types.is_null() {
            return Vec::new();
        }
        let count: usize = msg_send![types, count];
        let mut names = Vec::new();
        for i in 0..count {
            let item: *mut Object = msg_send![types, objectAtIndex: i];
            if item.is_null() {
                continue;
            }
            let ptr: *const c_char = msg_send![item, UTF8String];
            if !ptr.is_null() {
                names.push(CStr::from_ptr(ptr).to_string_lossy().into_owned());
            }
        }
        names
    }
}

fn ns_string(text: &str) -> Option<*mut Object> {
    let c = CString::new(text).ok()?;
    unsafe {
        let s: *mut Object = msg_send![class!(NSString), stringWithUTF8String: c.as_ptr()];
        if s.is_null() {
            None
        } else {
            Some(s)
        }
    }
}

fn drag_board() -> *mut Object {
    // Cache the drag pasteboard. Recreating the name NSString on every mouse-move
    // while the button is held floods autoreleased objects on the tap thread.
    static DRAG_PB: OnceLock<usize> = OnceLock::new();
    if let Some(&p) = DRAG_PB.get() {
        return p as *mut Object;
    }
    unsafe {
        let Some(name) = ns_string("Apple CFPasteboard drag") else {
            return std::ptr::null_mut();
        };
        let pb: *mut Object = msg_send![class!(NSPasteboard), pasteboardWithName: name];
        if !pb.is_null() {
            let _: *mut Object = msg_send![pb, retain];
            let _ = DRAG_PB.set(pb as usize);
        }
        pb
    }
}

/// Change count of the system drag pasteboard. Finder bumps it when a drag starts.
pub fn drag_count() -> i64 {
    let pb = drag_board();
    if pb.is_null() {
        return 0;
    }
    unsafe { msg_send![pb, changeCount] }
}

/// File paths on the drag pasteboard, every item of a multi-selection.
pub fn drag_files() -> Vec<PathBuf> {
    let pb = drag_board();
    if pb.is_null() {
        return Vec::new();
    }
    // Prefer NSFilenamesPboardType: Finder file-reference URLs (file:///.file/id=...)
    // must not block this fallback with non-existent path strings.
    let mut paths = property_list(pb, "NSFilenamesPboardType");
    if paths.is_empty() {
        unsafe {
            let items: *mut Object = msg_send![pb, pasteboardItems];
            if !items.is_null() {
                let count: usize = msg_send![items, count];
                if let Some(typ) = ns_string("public.file-url") {
                    for i in 0..count.min(10_000) {
                        let item: *mut Object = msg_send![items, objectAtIndex: i];
                        let value: *mut Object = msg_send![item, stringForType: typ];
                        if value.is_null() {
                            continue;
                        }
                        let ptr: *const c_char = msg_send![value, UTF8String];
                        if ptr.is_null() {
                            continue;
                        }
                        let url = CStr::from_ptr(ptr).to_string_lossy().into_owned();
                        if let Some(path) = resolve_file_url(value).or_else(|| {
                            // Skip file-reference URLs; only accept real filesystem paths.
                            if url.contains("/.file/id=") {
                                None
                            } else {
                                path_from_file_url(&url).filter(|p| p.exists())
                            }
                        }) {
                            paths.push(path);
                        }
                    }
                }
            }
        }
    }
    if paths.is_empty() {
        paths = drag_data_files(pb);
    }
    paths
}

/// Finder offers file reference URLs (file:///.file/id=...); NSURL turns them into real paths.
fn resolve_file_url(text: *mut Object) -> Option<PathBuf> {
    unsafe {
        let url: *mut Object = msg_send![class!(NSURL), URLWithString: text];
        if url.is_null() {
            return None;
        }
        let url: *mut Object = msg_send![url, filePathURL];
        if url.is_null() {
            return None;
        }
        let path: *mut Object = msg_send![url, path];
        if path.is_null() {
            return None;
        }
        let ptr: *const c_char = msg_send![path, UTF8String];
        if ptr.is_null() {
            return None;
        }
        let path = PathBuf::from(CStr::from_ptr(ptr).to_string_lossy().into_owned());
        path.exists().then_some(path)
    }
}

/// file:///Users/a/My%20File -> /Users/a/My File
pub fn path_from_file_url(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    let text = String::from_utf8(out).ok()?;
    let text = text.trim_end_matches('/');
    if text.is_empty() {
        None
    } else {
        Some(PathBuf::from(text))
    }
}

// ---- Drags that carry image data instead of file URLs ----

static DRAG_EXTRA: Mutex<(i64, Vec<PathBuf>)> = Mutex::new((-1, Vec::new()));

/// Raw image data on the drag board (browsers, Photos previews), saved once per drag.
fn drag_data_files(pb: *mut Object) -> Vec<PathBuf> {
    let count: i64 = unsafe { msg_send![pb, changeCount] };
    if let Ok(cache) = DRAG_EXTRA.lock() {
        if cache.0 == count {
            return cache.1.clone();
        }
    }
    let dir = std::env::temp_dir()
        .join("passany-drag")
        .join(count.to_string());
    let _ = std::fs::remove_dir_all(&dir);
    let mut out = Vec::new();
    if std::fs::create_dir_all(&dir).is_ok() {
        // File promises (NSFilePromiseProvider) are only fulfilled for a real drop
        // destination, so a drag that only promises a file is not offered.
        out = image_file(pb, &dir).into_iter().collect();
    }
    if let Ok(mut cache) = DRAG_EXTRA.lock() {
        *cache = (count, out.clone());
    }
    out
}

/// Image bytes (png/jpeg/heic/gif/tiff) as a file named after the source URL when there is one.
fn image_file(pb: *mut Object, dir: &std::path::Path) -> Option<PathBuf> {
    let kinds = [
        ("public.png", "png"),
        ("public.jpeg", "jpg"),
        ("public.heic", "heic"),
        ("com.compuserve.gif", "gif"),
        ("public.tiff", "png"),
    ];
    let (kind, ext, data) = kinds
        .iter()
        .find_map(|(kind, ext)| data_for(pb, kind).map(|d| (*kind, *ext, d)))?;
    let data = if kind == "public.tiff" {
        tiff_to_png(&data)?
    } else {
        data
    };
    let stem = string_for(pb, "public.url")
        .and_then(|u| {
            let last = u.split(['?', '#']).next()?.rsplit('/').next()?.to_string();
            let last = String::from_utf8(percent_decode(&last)).ok()?;
            let stem = passany_core::transfer::split_name(&last).0.to_string();
            (!stem.is_empty() && stem.len() < 120).then_some(stem)
        })
        .unwrap_or_else(|| "Image".to_string());
    let stem: String = stem
        .chars()
        .map(|c| if "/\\:*?\"<>|".contains(c) { '_' } else { c })
        .collect();
    let path = dir.join(format!("{stem}.{ext}"));
    std::fs::write(&path, data).ok()?;
    Some(path)
}

fn percent_decode(text: &str) -> Vec<u8> {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

fn tiff_to_png(tiff: &[u8]) -> Option<Vec<u8>> {
    unsafe {
        let data: *mut Object =
            msg_send![class!(NSData), dataWithBytes: tiff.as_ptr() length: tiff.len()];
        let rep: *mut Object = msg_send![class!(NSBitmapImageRep), imageRepWithData: data];
        if rep.is_null() {
            return None;
        }
        let props: *mut Object = msg_send![class!(NSDictionary), dictionary];
        let png: *mut Object = msg_send![rep, representationUsingType: 4usize properties: props];
        if png.is_null() {
            return None;
        }
        let bytes: *const u8 = msg_send![png, bytes];
        let len: usize = msg_send![png, length];
        (!bytes.is_null() && len > 0).then(|| std::slice::from_raw_parts(bytes, len).to_vec())
    }
}

#[cfg(test)]
mod drag_tests {
    use super::path_from_file_url;
    use std::path::PathBuf;

    #[test]
    fn file_urls_decode_to_paths() {
        assert_eq!(
            path_from_file_url("file:///Users/a/My%20File.txt"),
            Some(PathBuf::from("/Users/a/My File.txt"))
        );
        assert_eq!(
            path_from_file_url("file:///Users/a/Folder/"),
            Some(PathBuf::from("/Users/a/Folder"))
        );
        assert_eq!(
            path_from_file_url("file:///tmp/%E4%B8%AD.txt"),
            Some(PathBuf::from("/tmp/中.txt"))
        );
        assert_eq!(path_from_file_url("https://x"), None);
    }
}
