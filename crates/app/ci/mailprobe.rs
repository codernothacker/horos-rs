//! A made-up mail program for the flow part "network". It has the functions of Simple MAPI and
//! writes what it is given into the file `VIEWER_FLOW_MAIL`, instead of showing a message.
#![allow(clippy::missing_safety_doc)]

use std::ffi::{CStr, OsString, c_char, c_void};
use std::fmt::Write;
use std::os::windows::ffi::OsStringExt;

#[repr(C)]
pub struct File<T> {
    reserved: u32,
    flags: u32,
    position: u32,
    path: *const T,
    name: *const T,
    kind: *const c_void,
}

#[repr(C)]
pub struct Message<T> {
    reserved: u32,
    subject: *const T,
    text: *const T,
    kind: *const T,
    received: *const T,
    conversation: *const T,
    flags: u32,
    from: *const c_void,
    to_count: u32,
    to: *const c_void,
    file_count: u32,
    files: *const File<T>,
}

unsafe fn wide(text: *const u16) -> String {
    if text.is_null() {
        return "none".into();
    }
    let length = (0..).take_while(|i| unsafe { *text.add(*i) } != 0).count();
    let text = unsafe { std::slice::from_raw_parts(text, length) };
    OsString::from_wide(text).to_string_lossy().into_owned()
}

unsafe fn narrow(text: *const c_char) -> String {
    if text.is_null() {
        return "none".into();
    }
    unsafe { CStr::from_ptr(text) }
        .to_string_lossy()
        .into_owned()
}

unsafe fn take<T>(
    kind: &str,
    message: *const Message<T>,
    flags: u32,
    read: unsafe fn(*const T) -> String,
) -> u32 {
    let mut out = String::new();
    unsafe {
        let m = &*message;
        let _ = writeln!(
            out,
            "{kind}\nsubject: {}\ntext: {}",
            read(m.subject),
            read(m.text)
        );
        let _ = writeln!(out, "dialog: {}\nreceivers: {}", flags & 8 != 0, m.to_count);
        let _ = writeln!(out, "files: {}", m.file_count);
        for i in 0..m.file_count as usize {
            let path = read((*m.files.add(i)).path);
            let size = std::fs::metadata(&path).map_or(0, |m| m.len());
            let name = path.rsplit('\\').next().unwrap_or_default();
            let _ = writeln!(out, "{name}, {size} bytes");
            if size == 0 {
                return 11;
            }
        }
    }
    match std::env::var_os("VIEWER_FLOW_MAIL").map(|file| std::fs::write(file, out)) {
        Some(Ok(())) => 0,
        _ => 2,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn MAPISendMailW(
    _session: usize,
    _window: usize,
    message: *const Message<u16>,
    flags: u32,
    _reserved: u32,
) -> u32 {
    unsafe { take("MAPISendMailW", message, flags, wide) }
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn MAPISendMail(
    _session: usize,
    _window: usize,
    message: *const Message<c_char>,
    flags: u32,
    _reserved: u32,
) -> u32 {
    unsafe { take("MAPISendMail", message, flags, narrow) }
}
