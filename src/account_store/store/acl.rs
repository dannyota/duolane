use anyhow::Result;
use std::fs::File;

pub(crate) fn check_acl(file: &File) -> Result<()> {
    inspect_acl(file, false).map(|_| ())
}

pub(crate) fn snapshot_acl(file: &File) -> Result<Vec<u8>> {
    inspect_acl(file, true)
}

#[cfg(not(target_os = "macos"))]
fn inspect_acl(_: &File, _: bool) -> Result<Vec<u8>> {
    Ok(Vec::new())
}

#[cfg(target_os = "macos")]
fn inspect_acl(file: &File, capture: bool) -> Result<Vec<u8>> {
    use anyhow::ensure;
    use std::ffi::{c_char, c_void};
    use std::os::fd::AsRawFd;
    unsafe extern "C" {
        fn acl_get_fd_np(fd: i32, kind: i32) -> *mut c_void;
        fn acl_get_entry(acl: *mut c_void, id: i32, entry: *mut *mut c_void) -> i32;
        fn acl_get_tag_type(entry: *mut c_void, tag: *mut i32) -> i32;
        fn acl_to_text(acl: *mut c_void, len: *mut isize) -> *mut c_char;
        fn acl_free(acl: *mut c_void) -> i32;
    }
    struct Acl(*mut c_void);
    impl Drop for Acl {
        fn drop(&mut self) {
            unsafe { acl_free(self.0) };
        }
    }
    let acl = unsafe { acl_get_fd_np(file.as_raw_fd(), 0x100) };
    if acl.is_null() {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(2) {
            return Ok(Vec::new());
        }
        return Err(err.into());
    }
    let acl = Acl(acl);
    let mut id = 0;
    loop {
        let mut entry = std::ptr::null_mut();
        if unsafe { acl_get_entry(acl.0, id, &mut entry) } != 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(22) {
                break;
            }
            return Err(err.into());
        }
        let mut tag = 0;
        if unsafe { acl_get_tag_type(entry, &mut tag) } != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        ensure!(tag == 2, "unsafe or unknown ACL entry");
        id = -1;
    }
    if !capture {
        return Ok(Vec::new());
    }
    let mut len = 0;
    let text = unsafe { acl_to_text(acl.0, &mut len) };
    ensure!(!text.is_null());
    let text = Acl(text.cast());
    ensure!((0..=65536).contains(&len));
    Ok(unsafe { std::slice::from_raw_parts(text.0.cast::<u8>(), len as usize) }.to_vec())
}
