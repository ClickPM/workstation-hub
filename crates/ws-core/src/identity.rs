//! Ed25519 身份密钥、证书与 host_id 推导。

use crate::HostId;
use rustls::pki_types::CertificateDer;
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::path::Path;
use std::time::{Duration, SystemTime};
use thiserror::Error;

/// 身份生成、加载或解析失败。
#[derive(Debug, Error)]
pub enum IdentityError {
    /// rcgen 操作失败。
    #[error("identity crypto error: {0}")]
    Crypto(#[from] rcgen::Error),
    /// X.509 解析失败。
    #[error("certificate parse error: {0}")]
    CertificateParse(String),
    /// 私钥不是 Ed25519 PKCS#8。
    #[error("private key is not an Ed25519 PKCS#8 key")]
    NotEd25519,
    /// 文件 I/O 失败。
    #[error("identity file I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// 私钥文件权限或类型不安全。
    #[error("insecure identity file: {0}")]
    InsecureFile(String),
    /// 私钥 PEM 解析失败。
    #[error("invalid identity PEM")]
    InvalidPem,
}

/// 本机 Ed25519 身份；`Debug` 只输出 host_id 前 8 位，绝不输出私钥。
pub struct Identity {
    key: rcgen::KeyPair,
    cert_der: CertificateDer<'static>,
    host_id: HostId,
    not_before: SystemTime,
    not_after: SystemTime,
}

impl core::fmt::Debug for Identity {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let hex = self.host_id.to_string();
        f.debug_struct("Identity")
            .field("host_id", &&hex[..8])
            .finish_non_exhaustive()
    }
}

impl Clone for Identity {
    fn clone(&self) -> Self {
        self.with_validity(self.not_before, self.not_after)
            .expect("identity roundtrip")
    }
}

fn sign_cert(
    key: &rcgen::KeyPair,
    not_before: SystemTime,
    not_after: SystemTime,
) -> Result<(rcgen::Certificate, CertificateDer<'static>), IdentityError> {
    let mut params = rcgen::CertificateParams::new(vec!["workstation-hub".to_owned()])?;
    params.not_before = not_before.into();
    params.not_after = not_after.into();
    let cert = params.self_signed(key)?;
    let der = cert.der().clone();
    Ok((cert, der))
}

fn default_validity() -> (SystemTime, SystemTime) {
    let now = SystemTime::now();
    (
        now - Duration::from_secs(24 * 60 * 60),
        SystemTime::UNIX_EPOCH + Duration::from_secs(253_402_300_799),
    )
}

impl Identity {
    /// 生成新的 Ed25519 身份。
    pub fn generate() -> Result<Self, IdentityError> {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519)?;
        Self::from_key(key)
    }

    fn from_key(key: rcgen::KeyPair) -> Result<Self, IdentityError> {
        let (not_before, not_after) = default_validity();
        let (_, cert_der) = sign_cert(&key, not_before, not_after)?;
        let host_id = host_id_from_cert(&cert_der)?;
        Ok(Self {
            key,
            cert_der,
            host_id,
            not_before,
            not_after,
        })
    }

    /// 从 PKCS#8 DER 私钥恢复身份；非 Ed25519 拒绝。
    pub fn from_pkcs8_der(der: &[u8]) -> Result<Self, IdentityError> {
        let pkcs8 = rustls::pki_types::PrivatePkcs8KeyDer::from(der);
        let key = rcgen::KeyPair::from_pkcs8_der_and_sign_algo(&pkcs8, &rcgen::PKCS_ED25519)
            .map_err(|_| IdentityError::NotEd25519)?;
        Self::from_key(key)
    }

    /// 导出 PKCS#8 DER 私钥。
    pub fn to_pkcs8_der(&self) -> Vec<u8> {
        self.key.serialize_der()
    }

    /// 以 `0600` 语义加载或创建 PEM 私钥文件；已存在时绝不覆盖。
    #[cfg(unix)]
    pub fn load_or_create(path: &Path) -> Result<Self, IdentityError> {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
        loop {
            // 单段相对路径的 parent 是空串：按 "." 处理。
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            if !parent.exists() {
                std::fs::create_dir_all(parent)?;
                std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
            }
            match std::fs::symlink_metadata(path) {
                Ok(meta) => {
                    if !meta.file_type().is_file()
                        || meta.file_type().is_symlink()
                        || meta.mode() & 0o077 != 0
                    {
                        return Err(IdentityError::InsecureFile(
                            "must be a regular non-symlink file with mode 0600".into(),
                        ));
                    }
                    let text = std::fs::read_to_string(path)?;
                    let key =
                        rcgen::KeyPair::from_pem(&text).map_err(|_| IdentityError::InvalidPem)?;
                    return Self::from_pkcs8_der(&key.serialize_der());
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(err.into()),
            }

            let identity = Self::generate()?;
            let pem = identity.key.serialize_pem();
            let tmp = path.with_extension(format!(
                "tmp.{}.{:016x}",
                std::process::id(),
                rand::random::<u64>()
            ));
            {
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&tmp)?;
                // 写入 / 落盘失败：清掉临时文件再返回原始错误，不留残迹。
                if let Err(err) = write_tmp(&mut file, pem.as_bytes()) {
                    drop(file);
                    let _ = std::fs::remove_file(&tmp);
                    return Err(err.into());
                }
            }
            // hard_link 不覆盖已存在的目标：另一调用先落盘时清理临时文件并回环加载。
            match std::fs::hard_link(&tmp, path) {
                Ok(()) => {
                    let _ = std::fs::remove_file(&tmp);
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
            std::fs::File::open(parent)?.sync_all()?;
            return Ok(identity);
        }
    }

    /// 用同一把私钥按指定有效期重新签证书。
    pub fn with_validity(
        &self,
        not_before: SystemTime,
        not_after: SystemTime,
    ) -> Result<Self, IdentityError> {
        let key = rcgen::KeyPair::from_pkcs8_der_and_sign_algo(
            &rustls::pki_types::PrivatePkcs8KeyDer::from(self.key.serialize_der()),
            &rcgen::PKCS_ED25519,
        )?;
        let (_, cert_der) = sign_cert(&key, not_before, not_after)?;
        let host_id = host_id_from_cert(&cert_der)?;
        Ok(Self {
            key,
            cert_der,
            host_id,
            not_before,
            not_after,
        })
    }

    /// 由证书 SPKI 推导的 host_id。
    pub fn host_id(&self) -> HostId {
        self.host_id
    }

    /// 当前自签证书 DER。
    pub fn certificate_der(&self) -> &CertificateDer<'static> {
        &self.cert_der
    }

    #[doc(hidden)]
    pub fn private_key_der(&self) -> rustls::pki_types::PrivateKeyDer<'static> {
        rustls::pki_types::PrivatePkcs8KeyDer::from(self.key.serialize_der()).into()
    }

    #[doc(hidden)]
    pub fn certificate_chain(&self) -> Vec<CertificateDer<'static>> {
        vec![self.cert_der.clone()]
    }
}

#[cfg(all(test, unix))]
thread_local! {
    static FAIL_TMP_SYNC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// 写入并落盘临时身份文件。
#[cfg(unix)]
fn write_tmp(file: &mut std::fs::File, pem: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    file.write_all(pem)?;
    file.sync_all()?;
    #[cfg(test)]
    if FAIL_TMP_SYNC.with(|f| f.get()) {
        return Err(std::io::Error::other("injected"));
    }
    Ok(())
}

/// 从 X.509 证书 DER 提取 SPKI 并计算 SHA-256。
pub fn host_id_from_cert(cert: &CertificateDer<'_>) -> Result<HostId, IdentityError> {
    let (_, parsed) = x509_parser::parse_x509_certificate(cert.as_ref())
        .map_err(|err| IdentityError::CertificateParse(err.to_string()))?;
    let spki = parsed.tbs_certificate.subject_pki.raw;
    let mut out = [0u8; 32];
    out.copy_from_slice(&Sha256::digest(spki));
    Ok(HostId::from_bytes(out))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn tmp_file_removed_when_write_fails() {
        let dir = std::env::temp_dir().join(format!(
            "ws-identity-tmp-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        FAIL_TMP_SYNC.with(|f| f.set(true));
        let out = Identity::load_or_create(&dir.join("identity.pem"));
        assert!(out.is_err(), "injected sync failure must error");
        let entries: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
        assert!(entries.is_empty(), "no residue allowed: {entries:?}");
        FAIL_TMP_SYNC.with(|f| f.set(false));
        let out = Identity::load_or_create(&dir.join("identity.pem"));
        assert!(out.is_ok(), "must succeed after clearing the flag");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
