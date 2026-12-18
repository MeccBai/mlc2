use std::path::Path;
// Arguments, scratch storage and callbacks are valid only for this synchronous call.
pub type HostEntry = unsafe extern "C" fn(
    *mut u8,
    unsafe extern "C" fn(*const u8, u64, i32),
    *mut u8,
    u64,
    unsafe extern "C" fn(*mut u8, *const u8, u64),
    *mut u8,
);

pub struct Library(*mut std::ffi::c_void);
impl Library {
    pub fn open(path: &Path) -> Result<Self, String> {
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            let path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
            let handle = unsafe { native::LoadLibraryW(path.as_ptr()) };
            if handle.is_null() {
                return Err(format!(
                    "Cannot load constant library: {}",
                    std::io::Error::last_os_error()
                ));
            }
            return Ok(Self(handle));
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            use std::os::unix::ffi::OsStrExt;
            let path =
                std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
            let flags = 2 | if cfg!(target_os = "macos") { 4 } else { 0 }; // RTLD_NOW | RTLD_LOCAL.
            let handle = unsafe { native::dlopen(path.as_ptr(), flags) };
            if handle.is_null() {
                return Err(native::error());
            }
            return Ok(Self(handle));
        }
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = path;
            Err("Unsupported constant-library host OS".into())
        }
    }
    /// # Safety
    /// The named symbol must be an exported bridge with the returned ABI.
    /// The returned function pointer may only be used while this library lives.
    pub unsafe fn entry(&self, name: &str) -> Result<HostEntry, String> {
        let name = std::ffi::CString::new(name).map_err(|e| e.to_string())?;
        #[cfg(windows)]
        let address = unsafe { native::GetProcAddress(self.0, name.as_ptr().cast()) };
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let address = unsafe { native::dlsym(self.0, name.as_ptr()) };
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        let address = std::ptr::null_mut::<std::ffi::c_void>();
        if address.is_null() {
            return Err("Constant entry export is missing".into());
        }
        Ok(unsafe { std::mem::transmute::<*mut std::ffi::c_void, HostEntry>(address) })
    }
}
impl Drop for Library {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            native::FreeLibrary(self.0);
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        unsafe {
            native::dlclose(self.0);
        }
    }
}
#[cfg(windows)]
mod native {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn LoadLibraryW(path: *const u16) -> *mut std::ffi::c_void;
        pub fn GetProcAddress(
            module: *mut std::ffi::c_void,
            name: *const u8,
        ) -> *mut std::ffi::c_void;
        pub fn FreeLibrary(module: *mut std::ffi::c_void) -> i32;
    }
}
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod native {
    use std::ffi::CStr;
    #[cfg_attr(target_os = "linux", link(name = "dl"))]
    unsafe extern "C" {
        pub fn dlopen(path: *const std::ffi::c_char, flags: i32) -> *mut std::ffi::c_void;
        pub fn dlsym(
            module: *mut std::ffi::c_void,
            name: *const std::ffi::c_char,
        ) -> *mut std::ffi::c_void;
        pub fn dlclose(module: *mut std::ffi::c_void) -> i32;
        fn dlerror() -> *const std::ffi::c_char;
    }
    pub fn error() -> String {
        unsafe {
            let error = dlerror();
            if error.is_null() {
                "Cannot load constant library".into()
            } else {
                format!(
                    "Cannot load constant library: {}",
                    CStr::from_ptr(error).to_string_lossy()
                )
            }
        }
    }
}

#[test]
fn failed_library_load_returns_an_error() {
    assert!(Library::open(Path::new("__mlc_missing_constant_library__")).is_err());
}
