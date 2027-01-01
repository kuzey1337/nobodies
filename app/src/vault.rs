use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
    ptr,
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    },
};

fn convert(bytes: &[u8], seal: bool) -> io::Result<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    };
    let flags = CRYPTPROTECT_UI_FORBIDDEN;
    let done = unsafe {
        if seal {
            CryptProtectData(
                &input,
                ptr::null(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                flags,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                ptr::null_mut(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                flags,
                &mut output,
            )
        }
    };
    if done == 0 {
        return Err(io::Error::last_os_error());
    }
    let result =
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() };
    unsafe { LocalFree(output.pbData as _) };
    Ok(result)
}

pub fn save(file: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    crate::store::replace_file(file, &convert(bytes, true)?)
}

pub fn load(file: &Path) -> io::Result<Vec<u8>> {
    convert(&fs::read(file)?, false)
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct Login {
    pub username: String,
    pub password: String,
}

pub fn login_file(dir: &Path, id: &str) -> PathBuf {
    dir.join("logins").join(format!("{id}.bin"))
}

pub fn login_of(dir: &Path, id: &str) -> Option<Login> {
    serde_json::from_slice(&load(&login_file(dir, id)).ok()?).ok()
}

pub fn save_login(dir: &Path, id: &str, login: &Login) -> bool {
    serde_json::to_vec(login)
        .ok()
        .is_some_and(|bytes| save(&login_file(dir, id), &bytes).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_bytes_are_unreadable_and_come_back() {
        let file = std::env::temp_dir().join(format!("accounts-vault-{}", crate::store::now()));
        save(&file, b"secret session").unwrap();
        let raw = fs::read(&file).unwrap();
        assert!(!raw.windows(6).any(|w| w == b"secret"));
        assert_eq!(load(&file).unwrap(), b"secret session");
        fs::remove_file(file).unwrap();
    }
}
