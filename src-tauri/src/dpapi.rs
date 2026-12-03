//! Windows DPAPI（用户作用域）加解密——私有源密码、登录索引、AI 密钥落盘都用这一份。
//! 密文只有同一 Windows 用户能解；换机 / 换用户无法解开（符合本地凭据预期）。
//! macOS 上由登录钥匙串里的密钥代劳。

use zeroize::Zeroizing;

/// Seals bytes for this user only.
#[cfg(windows)]
pub fn seal(plain: &[u8]) -> Result<Vec<u8>, String> {
    run(plain, true).map(|bytes| bytes.to_vec())
}

/// Opens what [`seal`] sealed; the plain bytes are wiped when dropped.
#[cfg(windows)]
pub fn open(sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, String> {
    run(sealed, false)
}

/// One DPAPI call, never showing a prompt; the buffer Windows hands back is wiped before it is
/// freed, so no copy of a secret is left in freed memory.
#[cfg(windows)]
fn run(input: &[u8], protect: bool) -> Result<Zeroizing<Vec<u8>>, String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };
    let data = CRYPT_INTEGER_BLOB {
        cbData: input.len() as u32,
        pbData: input.as_ptr() as *mut u8,
    };
    let mut out = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        if protect {
            CryptProtectData(
                &data,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &data,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        }
    };
    if ok == 0 || out.pbData.is_null() {
        return Err(if protect {
            "DPAPI 加密失败".into()
        } else {
            "DPAPI 解密失败".into()
        });
    }
    let bytes = unsafe {
        let returned = std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
        let bytes = Zeroizing::new(returned.to_vec());
        zeroize::Zeroize::zeroize(returned);
        LocalFree(out.pbData as _);
        bytes
    };
    Ok(bytes)
}

/// On macOS the key that seals the data lives in the login keychain; never plain text.
#[cfg(not(windows))]
pub fn seal(plain: &[u8]) -> Result<Vec<u8>, String> {
    crate::macos::protect::seal(plain)
}

#[cfg(not(windows))]
pub fn open(sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, String> {
    crate::macos::protect::open(sealed)
}

pub fn encrypt(plain: &str) -> Result<Vec<u8>, String> {
    seal(plain.as_bytes())
}

pub fn decrypt(data: &[u8]) -> Result<String, String> {
    String::from_utf8(open(data)?.to_vec()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn what_is_sealed_opens_again() {
        let sealed = super::encrypt("s3cret").unwrap();
        assert_ne!(sealed, b"s3cret");
        assert_eq!(super::decrypt(&sealed).unwrap(), "s3cret");
    }
}
