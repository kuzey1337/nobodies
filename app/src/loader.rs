use std::{
    ffi::{c_char, c_void, CStr},
    fs,
    os::windows::ffi::OsStrExt,
    path::PathBuf,
    sync::OnceLock,
};

const DLL: &[u8] = include_bytes!("../vendor/WebView2Loader.dll");
const NOT_FOUND: i32 = 0x8007_007E_u32 as i32;

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryW(path: *const u16) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
}

fn unpack() -> Option<PathBuf> {
    let dir = std::env::var_os("ACCOUNTS_DATA")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(crate::FOLDER)))?;
    let file = dir.join("WebView2Loader.dll");
    if fs::read(&file).map_or(true, |found| found != DLL) {
        fs::create_dir_all(&dir).ok()?;
        fs::write(&file, DLL).ok()?;
    }
    Some(file)
}

fn find(name: &CStr) -> Option<*mut c_void> {
    static MODULE: OnceLock<usize> = OnceLock::new();
    let module = *MODULE.get_or_init(|| {
        let Some(file) = unpack() else { return 0 };
        let wide: Vec<u16> = file.as_os_str().encode_wide().chain([0]).collect();
        unsafe { LoadLibraryW(wide.as_ptr()) as usize }
    });
    if module == 0 {
        return None;
    }
    let found = unsafe { GetProcAddress(module as *mut c_void, name.as_ptr()) };
    (!found.is_null()).then_some(found)
}

macro_rules! forward {
    ($symbol:literal fn $name:ident($($arg:ident: $kind:ty),*)) => {
        #[no_mangle]
        unsafe extern "system" fn $name($($arg: $kind),*) -> i32 {
            match find($symbol) {
                Some(address) => {
                    let call: unsafe extern "system" fn($($kind),*) -> i32 =
                        std::mem::transmute(address);
                    call($($arg),*)
                }
                None => NOT_FOUND,
            }
        }
    };
}

forward!(c"CreateCoreWebView2EnvironmentWithOptions" fn CreateCoreWebView2EnvironmentWithOptions(
    browser: *const u16,
    data: *const u16,
    options: *mut c_void,
    handler: *mut c_void
));
forward!(c"GetAvailableCoreWebView2BrowserVersionString" fn GetAvailableCoreWebView2BrowserVersionString(
    browser: *const u16,
    version: *mut *mut u16
));
