// PassAny - https://github.com/Dyaln2012516/passany
// Copyright 2026 猛码 (mengma)
// Licensed under the Apache License, Version 2.0. See LICENSE and NOTICE.
// SPDX-License-Identifier: Apache-2.0

use std::io;
use std::path::Path;

const SHOW_REQUEST_FILE: &str = "passany.show-request";

/// A process-wide guard that is held for the lifetime of the application.
///
/// Windows uses a named mutex so different copies of the executable still
/// share the same guard. Unix platforms use an advisory lock on a file in the
/// user's configuration directory. Both locks are released by the operating
/// system when the process exits, including after a crash.
pub struct InstanceLock {
    #[cfg(windows)]
    handle: *mut std::ffi::c_void,
    #[cfg(unix)]
    file: std::fs::File,
}

impl InstanceLock {
    /// Try to become the only running PassAny process.
    ///
    /// `Ok(None)` means another instance already owns the lock. An I/O or OS
    /// error is returned when the lock cannot be checked safely.
    pub fn acquire(config_dir: &Path) -> io::Result<Option<Self>> {
        #[cfg(windows)]
        {
            let _ = config_dir;
            let name: Vec<u16> = "Local\\PassAny.SingleInstance"
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let handle = unsafe { CreateMutexW(std::ptr::null(), 1, name.as_ptr()) };
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
                unsafe {
                    CloseHandle(handle);
                }
                return Ok(None);
            }
            Ok(Some(Self { handle }))
        }

        #[cfg(unix)]
        {
            use std::fs::OpenOptions;
            use std::os::fd::AsRawFd;

            let file = OpenOptions::new()
                .create(true)
                .read(true)
                .write(true)
                .open(config_dir.join("passany.instance.lock"))?;
            let result = unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) };
            if result == 0 {
                Ok(Some(Self { file }))
            } else {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::WouldBlock {
                    Ok(None)
                } else {
                    Err(error)
                }
            }
        }

        #[cfg(not(any(windows, unix)))]
        {
            let _ = config_dir;
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "single-instance locking is unsupported on this platform",
            ))
        }
    }
}

/// Ask the already-running process to show its main window.
pub fn request_show(config_dir: &Path) -> io::Result<()> {
    std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(config_dir.join(SHOW_REQUEST_FILE))
        .map(|_| ())
        .or_else(|error| {
            if error.kind() == io::ErrorKind::AlreadyExists {
                Ok(())
            } else {
                Err(error)
            }
        })
}

/// Consume one pending request from a blocked second launch.
pub fn take_show_request(config_dir: &Path) -> bool {
    match std::fs::remove_file(config_dir.join(SHOW_REQUEST_FILE)) {
        Ok(()) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(_) => false,
    }
}

#[cfg(windows)]
const ERROR_ALREADY_EXISTS: u32 = 183;

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn CreateMutexW(
        mutex_attributes: *const std::ffi::c_void,
        initial_owner: i32,
        name: *const u16,
    ) -> *mut std::ffi::c_void;
    fn GetLastError() -> u32;
    fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
}

#[cfg(windows)]
impl Drop for InstanceLock {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.handle);
        }
    }
}

#[cfg(unix)]
const LOCK_EX: i32 = 2;
#[cfg(unix)]
const LOCK_NB: i32 = 4;

#[cfg(unix)]
unsafe extern "C" {
    fn flock(fd: i32, operation: i32) -> i32;
}

#[cfg(test)]
mod tests {
    use super::{request_show, take_show_request, InstanceLock};
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn second_acquire_is_rejected_until_first_is_dropped() {
        let dir = std::env::temp_dir().join(format!(
            "passany-single-instance-test-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock")
                .as_nanos()
        ));
        fs::create_dir_all(&dir).expect("create test directory");

        let first = InstanceLock::acquire(&dir)
            .expect("first lock attempt")
            .expect("first instance should acquire the lock");
        assert!(
            InstanceLock::acquire(&dir)
                .expect("second lock attempt")
                .is_none(),
            "a second instance must not acquire the lock"
        );

        drop(first);
        assert!(
            InstanceLock::acquire(&dir)
                .expect("lock attempt after release")
                .is_some(),
            "the lock should be available after the first instance exits"
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn show_request_is_delivered_once() {
        let dir = std::env::temp_dir().join(format!(
            "passany-show-request-test-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock")
                .as_nanos()
        ));
        fs::create_dir_all(&dir).expect("create test directory");

        assert!(!take_show_request(&dir));
        request_show(&dir).expect("write show request");
        request_show(&dir).expect("coalesce show request");
        assert!(take_show_request(&dir));
        assert!(!take_show_request(&dir));

        let _ = fs::remove_dir_all(dir);
    }
}
