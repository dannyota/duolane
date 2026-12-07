use anyhow::Result;
use std::fs::File;

#[cfg(not(target_os = "macos"))]
pub(crate) fn check_acl(_: &File) -> Result<()> {
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) fn check_acl(file: &File) -> Result<()> {
    use anyhow::ensure;
    use std::ffi::c_void;
    use std::os::fd::AsRawFd;
    unsafe extern "C" {
        fn acl_get_fd_np(fd: i32, kind: i32) -> *mut c_void;
        fn acl_get_entry(acl: *mut c_void, id: i32, entry: *mut *mut c_void) -> i32;
        fn acl_get_tag_type(entry: *mut c_void, tag: *mut i32) -> i32;
        fn acl_free(acl: *mut c_void) -> i32;
    }
    struct Acl(*mut c_void);
    impl Drop for Acl {
        fn drop(&mut self) {
            unsafe {
                acl_free(self.0);
            }
        }
    }
    let acl = unsafe { acl_get_fd_np(file.as_raw_fd(), 0x100) };
    if acl.is_null() {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(2) {
            return Ok(());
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
    Ok(())
}
