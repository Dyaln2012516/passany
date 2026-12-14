// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::proto::{FileChunk, FileEntry, Offer};

pub fn split_name(name: &str) -> (&str, Option<&str>) {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => (stem, Some(ext)),
        _ => (name, None),
    }
}

/// `name.ext` → `name (2).ext` when `name.ext` already exists. Never overwrites.
pub fn collision_name(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = split_name(name);
    for n in 2..100_000u32 {
        let next = match ext {
            Some(ext) => format!("{stem} ({n}).{ext}"),
            None => format!("{stem} ({n})"),
        };
        let path = dir.join(next);
        if !path.exists() {
            return path;
        }
    }
    dir.join(format!("{name}.{}.passany", std::process::id()))
}

pub fn file_uri(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let mut out = String::from("file://");
    if !text.starts_with('/') {
        out.push('/');
    }
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b':' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn uri_list(paths: &[impl AsRef<Path>]) -> String {
    let mut text = String::new();
    for path in paths {
        text.push_str(&file_uri(path.as_ref()));
        text.push('\n');
    }
    text
}

/// Nautilus / Files paste payload: a `copy` line followed by file URIs.
pub fn gnome_copied(paths: &[impl AsRef<Path>]) -> String {
    let mut text = String::from("copy\n");
    text.push_str(&uri_list(paths));
    text
}

pub fn filenames_plist(paths: &[impl AsRef<Path>]) -> String {
    let mut text = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><array>\n",
    );
    for path in paths {
        text.push_str("<string>");
        for c in path.as_ref().to_string_lossy().chars() {
            match c {
                '&' => text.push_str("&amp;"),
                '<' => text.push_str("&lt;"),
                '>' => text.push_str("&gt;"),
                _ => text.push(c),
            }
        }
        text.push_str("</string>\n");
    }
    text.push_str("</array></plist>\n");
    text
}

/// UTF-16 `DROPFILES` blob Explorer pastes as `CF_HDROP`.
pub fn dropfiles_blob(paths: &[impl AsRef<Path>]) -> Vec<u8> {
    let mut wide = Vec::<u16>::new();
    for path in paths {
        wide.extend(path.as_ref().to_string_lossy().encode_utf16());
        wide.push(0);
    }
    wide.push(0);
    let mut out = Vec::with_capacity(20 + wide.len() * 2);
    out.extend_from_slice(&20u32.to_le_bytes());
    out.extend_from_slice(&[0u8; 12]);
    out.extend_from_slice(&1i32.to_le_bytes());
    for unit in wide {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

pub fn safe_rel(rel: &str) -> Option<PathBuf> {
    if rel.is_empty() || rel.starts_with('/') || rel.starts_with('\\') {
        return None;
    }
    let mut out = PathBuf::new();
    for part in rel.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return None;
        }
        out.push(part);
    }
    if out.as_os_str().is_empty() {
        None
    } else {
        Some(out)
    }
}

pub fn offer_paths(paths: &[PathBuf], id: u64) -> io::Result<(Offer, Vec<(String, PathBuf)>)> {
    let mut entries = Vec::new();
    let mut files = Vec::new();
    for path in paths {
        let base = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "file".into());
        if path.is_dir() {
            entries.push(FileEntry {
                rel: base.clone(),
                size: 0,
                dir: true,
            });
            walk(path, &base, &mut entries, &mut files)?;
        } else if path.is_file() {
            let size = path.metadata()?.len();
            entries.push(FileEntry {
                rel: base.clone(),
                size,
                dir: false,
            });
            files.push((base, path.clone()));
        }
    }
    Ok((Offer { id, entries }, files))
}

fn walk(
    dir: &Path,
    prefix: &str,
    entries: &mut Vec<FileEntry>,
    files: &mut Vec<(String, PathBuf)>,
) -> io::Result<()> {
    let mut children: Vec<_> = fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
    children.sort_by_key(|e| e.file_name());
    for ent in children {
        let path = ent.path();
        let name = ent.file_name().to_string_lossy().to_string();
        let rel = format!("{prefix}/{name}");
        if path.is_dir() {
            entries.push(FileEntry {
                rel: rel.clone(),
                size: 0,
                dir: true,
            });
            walk(&path, &rel, entries, files)?;
        } else if path.is_file() {
            let size = path.metadata()?.len();
            entries.push(FileEntry {
                rel: rel.clone(),
                size,
                dir: false,
            });
            files.push((rel, path));
        }
    }
    Ok(())
}

pub fn stream_file(
    path: &Path,
    rel: &str,
    id: u64,
    chunk_size: usize,
    mut emit: impl FnMut(FileChunk) -> io::Result<()>,
) -> io::Result<[u8; 32]> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut hasher = Sha256::new();
    if len == 0 {
        emit(FileChunk {
            id,
            rel: rel.to_string(),
            offset: 0,
            data: Vec::new(),
            last: true,
        })?;
        return Ok(finish(hasher));
    }
    let size = chunk_size.max(1);
    let mut buf = vec![0u8; size];
    let mut offset = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        let start = offset;
        offset += n as u64;
        emit(FileChunk {
            id,
            rel: rel.to_string(),
            offset: start,
            data: buf[..n].to_vec(),
            last: offset >= len,
        })?;
        if offset >= len {
            break;
        }
    }
    Ok(finish(hasher))
}

fn finish(hasher: Sha256) -> [u8; 32] {
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

struct IncomingFile {
    hasher: Sha256,
    file: File,
    offset: u64,
    path: PathBuf,
}

pub struct IncomingTransfer {
    root: PathBuf,
    files: HashMap<String, IncomingFile>,
}

impl IncomingTransfer {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            files: HashMap::new(),
        }
    }

    pub fn begin(&self, offer: &Offer) -> io::Result<()> {
        fs::create_dir_all(&self.root)?;
        for entry in &offer.entries {
            if !entry.dir {
                continue;
            }
            let rel = safe_rel(&entry.rel)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "bad path"))?;
            fs::create_dir_all(self.root.join(rel))?;
        }
        Ok(())
    }

    /// Write one chunk. On the last chunk, returns the SHA-256 of the bytes written.
    pub fn push(&mut self, chunk: &FileChunk) -> io::Result<Option<[u8; 32]>> {
        let rel = safe_rel(&chunk.rel)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "bad path"))?;
        if !self.files.contains_key(&chunk.rel) {
            let parent = rel.parent().unwrap_or_else(|| Path::new(""));
            let dir = self.root.join(parent);
            fs::create_dir_all(&dir)?;
            let name = rel.file_name().and_then(|s| s.to_str()).unwrap_or("file");
            let path = collision_name(&dir, name);
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)?;
            self.files.insert(
                chunk.rel.clone(),
                IncomingFile {
                    hasher: Sha256::new(),
                    file,
                    offset: 0,
                    path,
                },
            );
        }
        let state = self.files.get_mut(&chunk.rel).expect("just inserted");
        if chunk.offset != state.offset {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "chunk offset gap",
            ));
        }
        state.file.write_all(&chunk.data)?;
        state.hasher.update(&chunk.data);
        state.offset += chunk.data.len() as u64;
        if chunk.last {
            state.file.flush()?;
            let hash = finish(state.hasher.clone());
            Ok(Some(hash))
        } else {
            Ok(None)
        }
    }

    pub fn path_of(&self, rel: &str) -> Option<&Path> {
        self.files.get(rel).map(|f| f.path.as_path())
    }
}

pub fn sha256_file(path: &Path) -> io::Result<[u8; 32]> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(finish(hasher))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("passany-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn collision_renames_extension_and_bare_names() {
        let dir = scratch("name");
        fs::write(dir.join("a.txt"), b"x").unwrap();
        fs::write(dir.join("a (2).txt"), b"y").unwrap();
        assert_eq!(
            collision_name(&dir, "a.txt").file_name().unwrap(),
            "a (3).txt"
        );
        fs::write(dir.join("Makefile"), b"z").unwrap();
        assert_eq!(
            collision_name(&dir, "Makefile").file_name().unwrap(),
            "Makefile (2)"
        );
        assert_eq!(
            collision_name(&dir, "fresh.bin").file_name().unwrap(),
            "fresh.bin"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn chunked_folder_matches_sha256_and_does_not_overwrite() {
        let src = scratch("src");
        fs::create_dir_all(src.join("proj/sub")).unwrap();
        fs::write(src.join("proj/a.txt"), b"hello").unwrap();
        fs::write(src.join("proj/sub/b.txt"), b"world-and-more-bytes").unwrap();
        let (offer, files) = offer_paths(&[src.join("proj")], 7).unwrap();
        assert!(offer.entries.iter().any(|e| e.dir && e.rel == "proj/sub"));
        assert!(offer
            .entries
            .iter()
            .any(|e| e.rel == "proj/sub/b.txt" && !e.dir));
        assert!(files.iter().any(|(rel, _)| rel == "proj/a.txt"));

        let dst = scratch("dst");
        let mut rx = IncomingTransfer::new(&dst);
        rx.begin(&offer).unwrap();
        for (rel, path) in &files {
            let expected = sha256_file(path).unwrap();
            let mut got = None;
            stream_file(path, rel, offer.id, 4, |chunk| {
                assert!(chunk.data.len() <= 4);
                got = rx.push(&chunk)?;
                Ok(())
            })
            .unwrap();
            let written = got.expect("last chunk");
            assert_eq!(written, expected);
            if rel == "proj/a.txt" {
                let known = Sha256::digest(b"hello");
                assert_eq!(written.as_slice(), known.as_slice());
            }
        }
        assert_eq!(
            fs::read(dst.join("proj/sub/b.txt")).unwrap(),
            b"world-and-more-bytes"
        );

        let mut rx2 = IncomingTransfer::new(&dst);
        rx2.begin(&offer).unwrap();
        for (rel, path) in &files {
            stream_file(path, rel, offer.id, 8, |chunk| {
                rx2.push(&chunk)?;
                Ok(())
            })
            .unwrap();
        }
        assert!(dst.join("proj/a (2).txt").is_file());
        assert!(dst.join("proj/sub/b (2).txt").is_file());
        assert_eq!(fs::read(dst.join("proj/a.txt")).unwrap(), b"hello");
        let _ = fs::remove_dir_all(&src);
        let _ = fs::remove_dir_all(&dst);
    }

    #[test]
    fn paste_payloads_list_every_path() {
        let paths = [
            PathBuf::from("/tmp/a.txt"),
            PathBuf::from("/tmp/my notes.txt"),
        ];
        let uris = uri_list(&paths);
        assert!(uris.contains("file:///tmp/a.txt\n"));
        assert!(uris.contains("file:///tmp/my%20notes.txt\n"));
        let gnome = gnome_copied(&paths);
        assert!(gnome.starts_with("copy\n"));
        let plist = filenames_plist(&paths);
        assert!(plist.contains("<string>/tmp/a.txt</string>"));
        let blob = dropfiles_blob(&paths);
        assert_eq!(&blob[..4], &20u32.to_le_bytes());
        assert_eq!(&blob[16..20], &1i32.to_le_bytes());
        let wide = String::from_utf16_lossy(
            &blob[20..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .collect::<Vec<_>>(),
        );
        assert!(wide.contains("/tmp/a.txt"));
        assert!(wide.contains("/tmp/my notes.txt"));
    }

    #[test]
    fn rejects_parent_traversal() {
        assert!(safe_rel("../x").is_none());
        assert!(safe_rel("a/../../b").is_none());
        assert_eq!(safe_rel("a/b").unwrap(), PathBuf::from("a").join("b"));
    }
}
