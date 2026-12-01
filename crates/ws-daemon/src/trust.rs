//! trust.toml 信任库：加载、校验、原子写入与单实例锁。
//!
//! 内部类型，R1 落地 `ws_proto::config::trust` 后迁移（R1 gap）。
//! 未知键一律拒绝（所有者裁定，覆盖 02 §3.4 的「忽略」）。

use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use ws_core::HostId;

#[derive(Debug)]
pub enum TrustError {
    Io { path: PathBuf, source: io::Error },
    Parse { path: PathBuf, message: String },
    Invalid { path: PathBuf, reason: String },
}

impl fmt::Display for TrustError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TrustError::Io { path, source } => write!(f, "trust file {}: {source}", path.display()),
            TrustError::Parse { path, message } => {
                write!(f, "trust file {}: parse error: {message}", path.display())
            }
            TrustError::Invalid { path, reason } => {
                write!(f, "trust file {}: invalid: {reason}", path.display())
            }
        }
    }
}

impl std::error::Error for TrustError {}

fn invalid(path: &Path, reason: impl Into<String>) -> TrustError {
    TrustError::Invalid {
        path: path.to_path_buf(),
        reason: reason.into(),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustFile {
    #[serde(default)]
    pub clients: Vec<TrustedClient>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustedClient {
    pub spki_sha256: String,
    pub label: String,
    pub added_at: toml::value::Datetime,
}

/// 校验后的内存信任库。
#[derive(Debug, Clone)]
pub struct TrustStore {
    path: PathBuf,
    file: TrustFile,
}

fn validate_client(path: &Path, index: usize, c: &TrustedClient) -> Result<HostId, TrustError> {
    let id: HostId = c.spki_sha256.parse().map_err(|_| {
        invalid(
            path,
            format!("clients[{index}].spki_sha256 must be 64 lowercase hex chars"),
        )
    })?;
    if c.spki_sha256.len() != 64
        || !c
            .spki_sha256
            .chars()
            .all(|ch| ch.is_ascii_hexdigit() && !ch.is_ascii_uppercase())
    {
        return Err(invalid(
            path,
            format!("clients[{index}].spki_sha256 must be 64 lowercase hex chars"),
        ));
    }
    let trimmed = c.label.trim();
    if trimmed.is_empty() {
        return Err(invalid(
            path,
            format!("clients[{index}].label must be non-empty after trim"),
        ));
    }
    if c.label.len() > 128 {
        return Err(invalid(
            path,
            format!("clients[{index}].label must be at most 128 bytes"),
        ));
    }
    if c.label.chars().any(|ch| ch.is_control()) {
        return Err(invalid(
            path,
            format!("clients[{index}].label must not contain control characters"),
        ));
    }
    let dt = &c.added_at;
    if dt.date.is_none() || dt.time.is_none() || dt.offset.is_none() {
        return Err(invalid(
            path,
            format!("clients[{index}].added_at must have date, time and offset"),
        ));
    }
    Ok(id)
}

fn validate_file(path: &Path, file: &TrustFile) -> Result<Vec<HostId>, TrustError> {
    let mut ids = Vec::with_capacity(file.clients.len());
    for (i, c) in file.clients.iter().enumerate() {
        let id = validate_client(path, i, c)?;
        if ids.contains(&id) {
            return Err(invalid(
                path,
                format!("clients[{i}].spki_sha256 duplicates an earlier entry"),
            ));
        }
        ids.push(id);
    }
    Ok(ids)
}

/// 简化 civil-from-days（Howard Hinnant 算法）转 UTC 日期时间文本，秒精度，偏移 Z。
pub fn utc_datetime_string(epoch_secs: i64) -> String {
    let days = epoch_secs.div_euclid(86_400);
    let secs = epoch_secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    let hh = secs / 3600;
    let mm = (secs % 3600) / 60;
    let ss = secs % 60;
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z")
}

fn now_utc_string() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    utc_datetime_string(secs)
}

/// CLI/UDS 输入归一化：trim、小写化。
pub fn normalize_spki(input: &str) -> String {
    input.trim().to_ascii_lowercase()
}

impl TrustStore {
    /// 加载 trust.toml；文件缺失视为空库，解析/校验错误拒绝启动。
    pub fn load(path: &Path) -> Result<Self, TrustError> {
        let text = match fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Ok(Self {
                    path: path.to_path_buf(),
                    file: TrustFile { clients: vec![] },
                });
            }
            Err(e) => {
                return Err(TrustError::Io {
                    path: path.to_path_buf(),
                    source: e,
                });
            }
        };
        let file: TrustFile = toml::from_str(&text).map_err(|e| TrustError::Parse {
            path: path.to_path_buf(),
            message: e.to_string(),
        })?;
        validate_file(path, &file)?;
        Ok(Self {
            path: path.to_path_buf(),
            file,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 列出（spki, label, added_at 文本）。
    pub fn list(&self) -> Vec<TrustedClient> {
        self.file.clients.clone()
    }

    pub fn host_ids(&self) -> Vec<HostId> {
        self.file
            .clients
            .iter()
            .filter_map(|c| c.spki_sha256.parse().ok())
            .collect()
    }

    /// 新增或更新；返回 created。已存在只更新 label，保留 added_at。
    pub fn add_client(&mut self, spki: &str, label: &str) -> Result<bool, TrustError> {
        let spki = normalize_spki(spki);
        // 输入先校验；然后 clone → 改 → 校验 → 落盘，全过才替换内存值，
        // 任何失败路径内存与磁盘保持一致。
        if spki.parse::<HostId>().is_err() {
            return Err(invalid(
                &self.path,
                "spki_sha256 must be 64 lowercase hex chars",
            ));
        }
        let mut file = self.file.clone();
        let created =
            if let Some(existing) = file.clients.iter_mut().find(|c| c.spki_sha256 == spki) {
                existing.label = label.to_string();
                false
            } else {
                let added_at: toml::value::Datetime = now_utc_string()
                    .parse()
                    .map_err(|_| invalid(&self.path, "internal datetime conversion failure"))?;
                file.clients.push(TrustedClient {
                    spki_sha256: spki,
                    label: label.to_string(),
                    added_at,
                });
                true
            };
        validate_file(&self.path, &file)?;
        self.write_file(&file)?;
        self.file = file;
        Ok(created)
    }

    pub fn remove(&mut self, spki: &str) -> Result<bool, TrustError> {
        let spki = normalize_spki(spki);
        let mut file = self.file.clone();
        let before = file.clients.len();
        file.clients.retain(|c| c.spki_sha256 != spki);
        if file.clients.len() == before {
            return Ok(false);
        }
        self.write_file(&file)?;
        self.file = file;
        Ok(true)
    }

    fn write_file(&self, file: &TrustFile) -> Result<(), TrustError> {
        let text = toml::to_string_pretty(file).map_err(|e| TrustError::Parse {
            path: self.path.clone(),
            message: e.to_string(),
        })?;
        crate::fsutil::atomic_write(&self.path, text.as_bytes(), 0o600).map_err(|e| {
            TrustError::Io {
                path: self.path.clone(),
                source: e,
            }
        })
    }
}

/// trust.toml.lock 单实例锁；同时作为 ws-daemon 单实例守卫。
#[derive(Debug)]
pub struct TrustLock {
    #[allow(dead_code)]
    _file: fs::File,
    path: PathBuf,
}

#[derive(Debug)]
pub enum LockError {
    WouldBlock,
    Io(io::Error),
}

impl fmt::Display for LockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LockError::WouldBlock => write!(f, "lock already held"),
            LockError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for LockError {}

impl TrustLock {
    pub fn try_lock(path: &Path) -> Result<Self, LockError> {
        use std::os::unix::fs::OpenOptionsExt;
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .mode(0o600)
            .open(path)
            .map_err(LockError::Io)?;
        file.try_lock().map_err(|e| match e {
            std::fs::TryLockError::WouldBlock => LockError::WouldBlock,
            std::fs::TryLockError::Error(e) => LockError::Io(e),
        })?;
        Ok(Self {
            _file: file,
            path: path.to_path_buf(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPKI_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const SPKI_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn dir() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn write(dir: &tempfile::TempDir, text: &str) -> PathBuf {
        let p = dir.path().join("trust.toml");
        fs::write(&p, text).unwrap();
        p
    }

    #[test]
    fn datetime_conversion() {
        assert_eq!(utc_datetime_string(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc_datetime_string(1764590400), "2025-12-01T12:00:00Z");
        // 2024-02-29T12:00:00Z = 1709208000
        assert_eq!(utc_datetime_string(1709208000), "2024-02-29T12:00:00Z");
        // 闰日前一秒
        assert_eq!(utc_datetime_string(1709164799), "2024-02-28T23:59:59Z");
        // 负数（epoch 前）
        assert_eq!(utc_datetime_string(-1), "1969-12-31T23:59:59Z");
    }

    #[test]
    fn missing_file_is_empty() {
        let d = dir();
        let store = TrustStore::load(&d.path().join("trust.toml")).unwrap();
        assert!(store.list().is_empty());
    }

    #[test]
    fn unknown_keys_rejected_top_and_entry() {
        let d = dir();
        let p = write(
            &d,
            "bogus = 1\n[[clients]]\nspki_sha256 = \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"\nlabel = \"x\"\nadded_at = 2025-12-01T12:00:00Z\n",
        );
        assert!(matches!(
            TrustStore::load(&p),
            Err(TrustError::Parse { .. })
        ));
        let p = write(
            &d,
            "[[clients]]\nspki_sha256 = \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"\nlabel = \"x\"\nadded_at = 2025-12-01T12:00:00Z\nextra = 1\n",
        );
        assert!(matches!(
            TrustStore::load(&p),
            Err(TrustError::Parse { .. })
        ));
    }

    #[test]
    fn bad_spki_rejected() {
        let d = dir();
        let p = write(
            &d,
            "[[clients]]\nspki_sha256 = \"zzzz\"\nlabel = \"x\"\nadded_at = 2025-12-01T12:00:00Z\n",
        );
        assert!(matches!(
            TrustStore::load(&p),
            Err(TrustError::Invalid { .. })
        ));
    }

    #[test]
    fn uppercase_spki_rejected_in_file() {
        let d = dir();
        let p = write(
            &d,
            "[[clients]]\nspki_sha256 = \"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\"\nlabel = \"x\"\nadded_at = 2025-12-01T12:00:00Z\n",
        );
        assert!(matches!(
            TrustStore::load(&p),
            Err(TrustError::Invalid { .. })
        ));
    }

    #[test]
    fn duplicate_spki_rejected() {
        let d = dir();
        let p = write(
            &d,
            "[[clients]]\nspki_sha256 = \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"\nlabel = \"x\"\nadded_at = 2025-12-01T12:00:00Z\n[[clients]]\nspki_sha256 = \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"\nlabel = \"y\"\nadded_at = 2025-12-01T12:00:00Z\n",
        );
        assert!(matches!(
            TrustStore::load(&p),
            Err(TrustError::Invalid { .. })
        ));
    }

    #[test]
    fn label_rules() {
        let d = dir();
        for label in ["", "   "] {
            let p = write(
                &d,
                &format!(
                    "[[clients]]\nspki_sha256 = \"{SPKI_A}\"\nlabel = \"{label}\"\nadded_at = 2025-12-01T12:00:00Z\n"
                ),
            );
            assert!(
                matches!(TrustStore::load(&p), Err(TrustError::Invalid { .. })),
                "label {label:?}"
            );
        }
        let long = "x".repeat(129);
        let p = write(
            &d,
            &format!(
                "[[clients]]\nspki_sha256 = \"{SPKI_A}\"\nlabel = \"{long}\"\nadded_at = 2025-12-01T12:00:00Z\n"
            ),
        );
        assert!(matches!(
            TrustStore::load(&p),
            Err(TrustError::Invalid { .. })
        ));
        let p = write(
            &d,
            &format!(
                "[[clients]]\nspki_sha256 = \"{SPKI_A}\"\nlabel = \"a\\u0007b\"\nadded_at = 2025-12-01T12:00:00Z\n"
            ),
        );
        assert!(matches!(
            TrustStore::load(&p),
            Err(TrustError::Invalid { .. })
        ));
    }

    #[test]
    fn added_at_requires_full_offset_datetime() {
        let d = dir();
        let p = write(
            &d,
            &format!(
                "[[clients]]\nspki_sha256 = \"{SPKI_A}\"\nlabel = \"x\"\nadded_at = 2025-12-01T12:00:00\n"
            ),
        );
        assert!(matches!(
            TrustStore::load(&p),
            Err(TrustError::Invalid { .. })
        ));
    }

    #[test]
    fn add_update_remove_roundtrip() {
        let d = dir();
        let p = d.path().join("trust.toml");
        let mut store = TrustStore::load(&p).unwrap();
        assert!(store.add_client(SPKI_A, "alpha").unwrap());
        assert!(!store.add_client(SPKI_A, "alpha2").unwrap());
        let list = store.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].label, "alpha2");
        assert!(list[0].added_at.offset.is_some());
        assert!(
            store
                .add_client(&SPKI_B.to_ascii_uppercase(), "beta")
                .unwrap()
        );
        assert_eq!(store.list().len(), 2);
        // 重载校验 roundtrip
        let mut store = TrustStore::load(&p).unwrap();
        assert_eq!(store.list().len(), 2);
        assert!(store.remove(&SPKI_A.to_ascii_uppercase()).unwrap());
        assert!(!store.remove(SPKI_A).unwrap());
        assert_eq!(store.list().len(), 1);
        // 文件权限 0600
        let mode = crate::fsutil::file_mode(&p).unwrap();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn trust_lock_second_fails() {
        let d = dir();
        let p = d.path().join("trust.toml.lock");
        let first = TrustLock::try_lock(&p).unwrap();
        match TrustLock::try_lock(&p) {
            Err(LockError::WouldBlock) => {}
            other => panic!("expected WouldBlock, got {other:?}"),
        }
        drop(first);
        assert!(TrustLock::try_lock(&p).is_ok());
    }

    #[test]
    fn invalid_label_leaves_store_and_file_unchanged() {
        let d = dir();
        let p = d.path().join("trust.toml");
        let mut store = TrustStore::load(&p).unwrap();
        store.add_client(SPKI_A, "alpha").unwrap();
        let before = std::fs::read_to_string(&p).unwrap();
        let long = "x".repeat(129);
        assert!(store.add_client(SPKI_B, &long).is_err());
        assert_eq!(store.list().len(), 1);
        assert_eq!(store.list()[0].label, "alpha");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), before);
        assert!(store.add_client(SPKI_A, &long).is_err());
        assert_eq!(store.list()[0].label, "alpha");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), before);
        assert!(store.add_client(SPKI_B, "beta").unwrap());
        assert_eq!(store.list().len(), 2);
    }
}
