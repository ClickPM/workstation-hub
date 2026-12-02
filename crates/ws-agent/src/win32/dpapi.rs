//! Windows 用户范围 DPAPI 私钥加密与原子持久化（规则 8 / 规则 9）。

use std::fmt;
use std::path::Path;
use thiserror::Error;

/// DPAPI 加解密与密钥文件操作错误。
#[derive(Debug, Error)]
pub enum DpapiError {
    /// Win32 API 失败。
    #[error("DPAPI Win32 error: {0}")]
    Win32(String),
    /// 文件 I/O 失败。
    #[error("identity file I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// 密钥文件类型不安全（非普通文件或为符号链接 / 重解析点）。
    #[error("insecure identity file: {0}")]
    InsecureFile(String),
    /// 解密后的密钥不是合法 Ed25519 PKCS#8。
    #[error("identity key error: {0}")]
    Identity(#[from] ws_core::identity::IdentityError),
    /// 非 Windows 平台不可用。
    #[error("DPAPI is only available on Windows")]
    UnsupportedPlatform,
}

/// 析构时通过 volatile 写零擦除内存的敏感字节缓冲区；`Debug` 绝不输出内容（规则 8）。
pub struct ZeroizingBytes(Vec<u8>);

impl ZeroizingBytes {
    /// 接管一个敏感字节缓冲区。
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }

    /// 以只读切片访问明文。
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for ZeroizingBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ZeroizingBytes({} bytes)", self.0.len())
    }
}

impl Drop for ZeroizingBytes {
    fn drop(&mut self) {
        wipe_bytes(&mut self.0);
    }
}

#[cfg(windows)]
fn wipe_bytes(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        // SAFETY: `b` 是合法可写单字节引用，volatile 写防止编译器裁掉清零操作。
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

#[cfg(not(windows))]
fn wipe_bytes(buf: &mut [u8]) {
    buf.fill(0);
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::os::windows::fs::MetadataExt;
    use std::ptr;
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;

    struct LocalAllocGuard {
        ptr: *mut u8,
        len: usize,
        wipe_on_drop: bool,
    }

    impl Drop for LocalAllocGuard {
        fn drop(&mut self) {
            if !self.ptr.is_null() {
                if self.wipe_on_drop && self.len > 0 {
                    // SAFETY: `self.ptr` 指向 CryptUnprotectData 分配的 `self.len` 字节有效内存。
                    let slice = unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) };
                    wipe_bytes(slice);
                }
                // SAFETY: `self.ptr` 由 CryptProtectData / CryptUnprotectData 通过 LocalAlloc 分配，只释放一次。
                let _ = unsafe { LocalFree(Some(HLOCAL(self.ptr.cast()))) };
            }
        }
    }

    pub fn protect_current_user(plaintext: &[u8]) -> Result<Vec<u8>, DpapiError> {
        let len = u32::try_from(plaintext.len())
            .map_err(|_| DpapiError::Win32("plaintext exceeds u32::MAX".into()))?;
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: len,
            pbData: if plaintext.is_empty() {
                ptr::null_mut()
            } else {
                plaintext.as_ptr().cast_mut()
            },
        };
        let mut out_blob = CRYPT_INTEGER_BLOB::default();
        // 严禁加 CRYPTPROTECT_LOCAL_MACHINE：只允许当前用户解密（规则 8）。
        // SAFETY: `in_blob` 在调用期间有效；`out_blob` 由 Win32 写入并通过 `LocalAllocGuard` 释放。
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
        }
        .map_err(|e| DpapiError::Win32(format!("CryptProtectData failed: {e}")))?;
        let _guard = LocalAllocGuard {
            ptr: out_blob.pbData,
            len: out_blob.cbData as usize,
            wipe_on_drop: false,
        };
        if out_blob.pbData.is_null() || out_blob.cbData == 0 {
            return Err(DpapiError::Win32(
                "CryptProtectData returned empty buffer".into(),
            ));
        }
        // SAFETY: `out_blob.pbData` 非空且至少含 `out_blob.cbData` 字节，由 `_guard` 保持有效。
        let bytes =
            unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) };
        Ok(bytes.to_vec())
    }

    pub fn unprotect_current_user(ciphertext: &[u8]) -> Result<ZeroizingBytes, DpapiError> {
        if ciphertext.is_empty() {
            return Err(DpapiError::Win32("empty DPAPI ciphertext".into()));
        }
        let len = u32::try_from(ciphertext.len())
            .map_err(|_| DpapiError::Win32("ciphertext exceeds u32::MAX".into()))?;
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: len,
            pbData: ciphertext.as_ptr().cast_mut(),
        };
        let mut out_blob = CRYPT_INTEGER_BLOB::default();
        // SAFETY: `in_blob` 在调用期间有效；`out_blob` 由 Win32 分配，`_guard` 在释放前清零。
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
        }
        .map_err(|e| DpapiError::Win32(format!("CryptUnprotectData failed: {e}")))?;
        let _guard = LocalAllocGuard {
            ptr: out_blob.pbData,
            len: out_blob.cbData as usize,
            wipe_on_drop: true,
        };
        let plain = if out_blob.pbData.is_null() || out_blob.cbData == 0 {
            Vec::new()
        } else {
            // SAFETY: `out_blob.pbData` 非空且至少含 `out_blob.cbData` 字节，由 `_guard` 保持有效。
            unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) }
                .to_vec()
        };
        Ok(ZeroizingBytes::new(plain))
    }

    pub fn load_or_create_identity(path: &Path) -> Result<ws_core::identity::Identity, DpapiError> {
        use std::io::Write;
        loop {
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            if !parent.exists() {
                std::fs::create_dir_all(parent)?;
            }
            match std::fs::symlink_metadata(path) {
                Ok(meta) => {
                    let is_reparse = (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0;
                    if !meta.file_type().is_file() || meta.file_type().is_symlink() || is_reparse {
                        return Err(DpapiError::InsecureFile(
                            "identity path must be a regular non-reparse file".into(),
                        ));
                    }
                    let ciphertext = std::fs::read(path)?;
                    let plain = unprotect_current_user(&ciphertext)?;
                    return Ok(ws_core::identity::Identity::from_pkcs8_der(
                        plain.as_bytes(),
                    )?);
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(err.into()),
            }

            let identity = ws_core::identity::Identity::generate()?;
            let der = ZeroizingBytes::new(identity.to_pkcs8_der());
            let ciphertext = protect_current_user(der.as_bytes())?;
            drop(der);

            let tmp = path.with_extension(format!(
                "tmp.{}.{:016x}",
                std::process::id(),
                rand::random::<u64>()
            ));
            {
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&tmp)?;
                if let Err(err) = (|| -> std::io::Result<()> {
                    file.write_all(&ciphertext)?;
                    file.sync_all()?;
                    Ok(())
                })() {
                    drop(file);
                    let _ = std::fs::remove_file(&tmp);
                    return Err(err.into());
                }
            }
            // hard_link 不会覆盖已存在目标：并发创建时失败方清理临时文件并回环加载胜出者。
            match std::fs::hard_link(&tmp, path) {
                Ok(()) => {
                    let _ = std::fs::remove_file(&tmp);
                    return Ok(identity);
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    let _ = std::fs::remove_file(&tmp);
                    continue;
                }
                Err(err) => {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(err.into());
                }
            }
        }
    }
}

/// 使用当前用户范围 DPAPI（`CRYPTPROTECT_UI_FORBIDDEN`）加密明文。
pub fn protect_current_user(plaintext: &[u8]) -> Result<Vec<u8>, DpapiError> {
    #[cfg(windows)]
    {
        imp::protect_current_user(plaintext)
    }
    #[cfg(not(windows))]
    {
        let _ = plaintext;
        Err(DpapiError::UnsupportedPlatform)
    }
}

/// 使用当前用户范围 DPAPI 解密密文，返回析构自动清零的缓冲区。
pub fn unprotect_current_user(ciphertext: &[u8]) -> Result<ZeroizingBytes, DpapiError> {
    #[cfg(windows)]
    {
        imp::unprotect_current_user(ciphertext)
    }
    #[cfg(not(windows))]
    {
        let _ = ciphertext;
        Err(DpapiError::UnsupportedPlatform)
    }
}

/// 以 DPAPI 用户范围加密加载或原子创建本机 Ed25519 身份；已存在时绝不覆盖（规则 8 / 9）。
pub fn load_or_create_identity(path: &Path) -> Result<ws_core::identity::Identity, DpapiError> {
    #[cfg(windows)]
    {
        imp::load_or_create_identity(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err(DpapiError::UnsupportedPlatform)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!(
                "wsh-dpapi-{tag}-{}-{:016x}",
                std::process::id(),
                rand::random::<u64>()
            ));
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn dpapi_identity_create_reload_and_no_plaintext_on_disk() {
        let dir = TempDir::new("reload");
        let path = dir.0.join("identity.dpapi");
        let first = load_or_create_identity(&path).expect("create identity");
        let second = load_or_create_identity(&path).expect("reload identity");
        assert_eq!(first.host_id(), second.host_id());

        let disk = std::fs::read(&path).expect("read ciphertext");
        let raw_der = first.to_pkcs8_der();
        assert!(
            !disk.windows(raw_der.len()).any(|w| w == raw_der.as_slice()),
            "ciphertext on disk must not contain raw PKCS#8 DER bytes"
        );
        assert!(
            !disk.windows(17).any(|w| w == b"BEGIN PRIVATE KEY"),
            "ciphertext on disk must not contain PEM text"
        );
    }

    #[test]
    fn dpapi_concurrent_create_same_host_id() {
        for round in 0..8 {
            let dir = TempDir::new(&format!("race-{round}"));
            let path = dir.0.join("identity.dpapi");
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
            let mut joins = Vec::new();
            for _ in 0..8 {
                let p = path.clone();
                let b = barrier.clone();
                joins.push(std::thread::spawn(move || {
                    b.wait();
                    load_or_create_identity(&p).map(|id| id.host_id())
                }));
            }
            let ids: Vec<_> = joins
                .into_iter()
                .map(|j| j.join().expect("thread").expect("load_or_create"))
                .collect();
            let reload = load_or_create_identity(&path).expect("reload").host_id();
            assert!(
                ids.iter().all(|id| *id == reload),
                "round {round}: concurrent create produced differing host_ids"
            );
        }
    }

    #[test]
    fn dpapi_corrupt_ciphertext_errors_without_overwriting() {
        let dir = TempDir::new("corrupt");
        let path = dir.0.join("identity.dpapi");
        let sentinel = b"corrupted-dpapi-payload-must-stay-untouched".to_vec();
        std::fs::write(&path, &sentinel).unwrap();
        let err = load_or_create_identity(&path).unwrap_err();
        assert!(matches!(err, DpapiError::Win32(_)), "unexpected {err:?}");
        assert_eq!(
            std::fs::read(&path).unwrap(),
            sentinel,
            "corrupt identity file must not be overwritten"
        );
    }

    #[test]
    fn zeroizing_bytes_debug_redacts_secret() {
        let z = ZeroizingBytes::new(b"top-secret-key".to_vec());
        let dbg = format!("{z:?}");
        assert!(!dbg.contains("top-secret"));
        assert!(dbg.contains("14 bytes"));
    }
}
