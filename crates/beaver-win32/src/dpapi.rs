use thiserror::Error;
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};

#[derive(Debug, Error)]
pub enum DpapiError {
    #[error("DPAPI 加密失败: {0}")]
    Protect(String),
    #[error("DPAPI 解密失败: {0}")]
    Unprotect(String),
}

/// 使用 Windows DPAPI 将敏感数据绑定当前用户加密落盘
pub fn dpapi_protect(plaintext: &[u8]) -> Result<Vec<u8>, DpapiError> {
    if plaintext.is_empty() {
        return Ok(Vec::new());
    }
    let mut input_buf = plaintext.to_vec();
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: input_buf.len() as u32,
        pbData: input_buf.as_mut_ptr(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();

    unsafe {
        CryptProtectData(
            &in_blob,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
        .map_err(|e| DpapiError::Protect(e.to_string()))?;

        let result = if out_blob.pbData.is_null() || out_blob.cbData == 0 {
            Vec::new()
        } else {
            std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize).to_vec()
        };

        if !out_blob.pbData.is_null() {
            let _ = LocalFree(Some(HLOCAL(out_blob.pbData.cast())));
        }
        Ok(result)
    }
}

/// 使用 Windows DPAPI 解密由 `dpapi_protect` 生成的密文
pub fn dpapi_unprotect(ciphertext: &[u8]) -> Result<Vec<u8>, DpapiError> {
    if ciphertext.is_empty() {
        return Ok(Vec::new());
    }
    let mut input_buf = ciphertext.to_vec();
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: input_buf.len() as u32,
        pbData: input_buf.as_mut_ptr(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();

    unsafe {
        CryptUnprotectData(
            &in_blob,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
        .map_err(|e| DpapiError::Unprotect(e.to_string()))?;

        let result = if out_blob.pbData.is_null() || out_blob.cbData == 0 {
            Vec::new()
        } else {
            std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize).to_vec()
        };

        if !out_blob.pbData.is_null() {
            let _ = LocalFree(Some(HLOCAL(out_blob.pbData.cast())));
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpapi_roundtrip_utf8_and_empty() {
        assert!(dpapi_protect(b"").unwrap().is_empty());
        assert!(dpapi_unprotect(b"").unwrap().is_empty());

        let secret = "emby_token_中文测试_1234567890".as_bytes();
        let enc = dpapi_protect(secret).expect("dpapi protect failed");
        assert_ne!(enc, secret);
        assert!(!enc.is_empty());

        let dec = dpapi_unprotect(&enc).expect("dpapi unprotect failed");
        assert_eq!(dec, secret);
    }
}
