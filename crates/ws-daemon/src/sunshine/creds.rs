//! Sunshine 管理凭据的生成、私有存储与加载。

use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::path::Path;

use hyper::header::HeaderValue;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[cfg(unix)]
use std::os::unix::fs::MetadataExt;

use crate::fsutil;
use crate::platform;

#[derive(Debug, Error)]
pub enum CredsError {
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("credential file decode error")]
    Decode,
    #[error("invalid header encoding")]
    Header,
}

/// Sunshine 管理凭据。密码不实现 Display，Debug 恒为脱敏值。
#[derive(Clone, PartialEq, Eq)]
pub struct AdminCredentials {
    username: String,
    password: String,
}

impl fmt::Debug for AdminCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AdminCredentials")
            .field("username", &self.username)
            .field("password", &"<redacted>")
            .finish()
    }
}

#[derive(Serialize, Deserialize)]
struct CredFile {
    username: String,
    password: String,
}

impl AdminCredentials {
    /// 生成 `ws-admin` 与 32 字节 /dev/urandom 熵的小写十六进制密码。
    pub fn generate() -> Result<Self, CredsError> {
        let mut bytes = [0u8; 32];
        let mut f = fs::File::open("/dev/urandom")?;
        f.read_exact(&mut bytes)?;
        let mut password = String::with_capacity(64);
        for b in bytes {
            use fmt::Write;
            write!(&mut password, "{b:02x}").expect("writing to String cannot fail");
        }
        Ok(Self {
            username: "ws-admin".to_owned(),
            password,
        })
    }

    #[cfg(test)]
    pub(crate) fn for_test(username: &str, password: &str) -> Self {
        Self {
            username: username.to_owned(),
            password: password.to_owned(),
        }
    }

    pub fn username(&self) -> &str {
        &self.username
    }

    pub(crate) fn password(&self) -> &str {
        &self.password
    }

    /// HTTP Basic Authorization 值；标记为 sensitive。
    pub(crate) fn basic_auth_value(&self) -> Result<HeaderValue, CredsError> {
        let raw = format!("{}:{}", self.username, self.password);
        let mut v = HeaderValue::from_str(&format!("Basic {}", base64_encode(raw.as_bytes())))
            .map_err(|_| CredsError::Header)?;
        v.set_sensitive(true);
        Ok(v)
    }
}

/// 手写标准 alphabet Base64（带 padding），避免新增依赖。
fn base64_encode(input: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[((n >> 18) & 63) as usize] as char);
        out.push(ALPHABET[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CredsLoad {
    Missing,
    Insecure { reason: &'static str },
    Ok(AdminCredentials),
}

/// 原子写入 0600 凭据文件，父目录为 0700。
pub fn store(path: &Path, credentials: &AdminCredentials) -> Result<(), CredsError> {
    if let Some(parent) = path.parent() {
        fsutil::ensure_private_dir(parent)?;
    }
    let file = CredFile {
        username: credentials.username.clone(),
        password: credentials.password.clone(),
    };
    let text = toml::to_string(&file).map_err(|_| CredsError::Decode)?;
    fsutil::atomic_write(path, text.as_bytes(), 0o600)?;
    Ok(())
}

/// 加载并检查安全性：常规文件、当前 uid 拥有、权限不宽于 0600。
pub fn load(path: &Path) -> Result<CredsLoad, CredsError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(CredsLoad::Missing),
        Err(e) => return Err(e.into()),
    };
    if metadata.file_type().is_symlink() {
        return Ok(CredsLoad::Insecure { reason: "symlink" });
    }
    if !metadata.is_file() {
        return Ok(CredsLoad::Insecure {
            reason: "not a regular file",
        });
    }
    if metadata.uid() != platform::current_uid() {
        return Ok(CredsLoad::Insecure {
            reason: "owned by another user",
        });
    }
    if metadata.mode() & 0o777 & !0o600 != 0 {
        return Ok(CredsLoad::Insecure {
            reason: "mode wider than 0600",
        });
    }
    let text = fs::read_to_string(path)?;
    let file: CredFile = toml::from_str(&text).map_err(|_| CredsError::Decode)?;
    if file.username.is_empty() || file.password.is_empty() {
        return Err(CredsError::Decode);
    }
    Ok(CredsLoad::Ok(AdminCredentials {
        username: file.username,
        password: file.password,
    }))
}

/// 运行 `<exe> --creds <user> <pass>`。Sunshine 只接受 argv 传凭据，因此密码会短暂出现在
/// 同机用户可见的子进程 argv 中；这里把 stdin/stdout/stderr 全部接 null、设置 30 秒超时，
/// 且错误永远不携带 argv。
pub(crate) fn run_set_credentials(
    exe: &Path,
    credentials: &AdminCredentials,
) -> Result<(), crate::sunshine::HostError> {
    use std::process::{Command, Stdio};
    let mut child = Command::new(exe)
        .arg("--creds")
        .arg(credentials.username())
        .arg(credentials.password())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| crate::sunshine::HostError::Command(format!("spawn failed: {e}")))?;
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => {
                return Err(crate::sunshine::HostError::Command(format!(
                    "credential command exited with {status}"
                )));
            }
            Ok(None) if start.elapsed() > std::time::Duration::from_secs(30) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(crate::sunshine::HostError::Command(
                    "credential command timed out".to_owned(),
                ));
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(50)),
            Err(e) => {
                return Err(crate::sunshine::HostError::Command(format!(
                    "wait failed: {e}"
                )));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_known_vectors() {
        assert_eq!(
            base64_encode(b"Aladdin:open sesame"),
            "QWxhZGRpbjpvcGVuIHNlc2FtZQ=="
        );
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
    }

    #[test]
    fn generate_format_and_debug_redacts() {
        let c = AdminCredentials::generate().unwrap();
        assert_eq!(c.username(), "ws-admin");
        assert_eq!(c.password().len(), 64);
        assert!(
            c.password()
                .chars()
                .all(|x| x.is_ascii_hexdigit() && !x.is_ascii_uppercase())
        );
        let dbg = format!("{c:?}");
        assert!(!dbg.contains(c.password()));
        assert!(dbg.contains("<redacted>"));
    }

    #[test]
    fn store_load_modes_and_insecure() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("state/cred");
        let c = AdminCredentials::generate().unwrap();
        store(&p, &c).unwrap();
        assert_eq!(fsutil::file_mode(&p).unwrap() & 0o777, 0o600);
        assert_eq!(
            fsutil::file_mode(p.parent().unwrap()).unwrap() & 0o777,
            0o700
        );
        assert_eq!(load(&p).unwrap(), CredsLoad::Ok(c.clone()));

        let missing = d.path().join("missing");
        assert_eq!(load(&missing).unwrap(), CredsLoad::Missing);
        let mut perms = fs::metadata(&p).unwrap().permissions();
        use std::os::unix::fs::PermissionsExt;
        perms.set_mode(0o644);
        fs::set_permissions(&p, perms).unwrap();
        assert!(matches!(load(&p).unwrap(), CredsLoad::Insecure { .. }));
    }

    #[cfg(unix)]
    #[test]
    fn symlink_is_insecure() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("target");
        let link = d.path().join("cred");
        let c = AdminCredentials::generate().unwrap();
        store(&target, &c).unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_eq!(
            load(&link).unwrap(),
            CredsLoad::Insecure { reason: "symlink" }
        );
    }

    #[test]
    fn auth_header_vector_and_sensitive() {
        let c = AdminCredentials::for_test("Aladdin", "open sesame");
        let h = c.basic_auth_value().unwrap();
        assert_eq!(h, "Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ==");
        assert!(h.is_sensitive());
    }
}
