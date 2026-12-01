//! sunshine.conf 的保形解析、强制项与回滚记录。

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::fsutil;
use crate::sunshine::SunshinePaths;

/// 规则 7 的三项强制配置。
pub const ENFORCED: [(&str, &str); 3] = [
    ("origin_web_ui_allowed", "pc"),
    ("lan_encryption_mode", "2"),
    ("wan_encryption_mode", "2"),
];

#[derive(Debug, Error)]
pub enum ConfError {
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("record decode error: {0}")]
    RecordDecode(String),
    #[error("record encode error: {0}")]
    RecordEncode(String),
    #[error("invalid output_name")]
    InvalidOutputName,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Line {
    Raw(String),
    Key { key: String, value: String },
    ListContinuation(String),
}

/// 保留原始行的 sunshine.conf 表示；渲染不改变未触碰内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SunshineConf {
    lines: Vec<Line>,
    trailing_newline: bool,
}

impl Default for SunshineConf {
    fn default() -> Self {
        Self {
            lines: Vec::new(),
            trailing_newline: true,
        }
    }
}

impl SunshineConf {
    /// 解析配置文本。first occurrence wins；多行 `[` 值内不识别 key。
    pub fn parse(input: &str) -> Self {
        let trailing_newline = input.ends_with('\n') || input.is_empty();
        let mut lines = Vec::new();
        let mut in_list = false;
        for raw in input.lines() {
            if in_list {
                if raw.contains(']') {
                    in_list = false;
                }
                lines.push(Line::ListContinuation(raw.to_owned()));
                continue;
            }
            let trimmed = raw.trim_start_matches([' ', '\t']);
            let key_line = if trimmed.is_empty() || trimmed.starts_with('#') {
                None
            } else {
                trimmed.split_once('=').and_then(|(k, _)| {
                    let key = k.trim_end_matches([' ', '\t']);
                    (!key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
                        .then_some(key.to_owned())
                })
            };
            if let Some(key) = key_line {
                let (_, value_part) = trimmed.split_once('=').expect("key line contains equals");
                let value = strip_comment(value_part)
                    .trim_matches([' ', '\t'])
                    .to_owned();
                if value.starts_with('[') && !value.contains(']') {
                    in_list = true;
                }
                lines.push(Line::Key { key, value });
            } else {
                lines.push(Line::Raw(raw.to_owned()));
            }
        }
        Self {
            lines,
            trailing_newline,
        }
    }

    pub fn read(path: &PathBuf) -> io::Result<Self> {
        Ok(Self::parse(&fs::read_to_string(path)?))
    }

    /// 第一个出现的 key 的有效值。
    pub fn get(&self, key: &str) -> Option<&str> {
        self.lines.iter().find_map(|line| match line {
            Line::Key { key: k, value } if k == key => Some(value.as_str()),
            _ => None,
        })
    }

    /// 替换第一个出现；不存在则追加。
    pub fn set(&mut self, key: &str, value: &str) {
        for line in &mut self.lines {
            if matches!(line, Line::Key { key: k, .. } if k == key) {
                *line = Line::Key {
                    key: key.to_owned(),
                    value: value.to_owned(),
                };
                return;
            }
        }
        self.lines.push(Line::Key {
            key: key.to_owned(),
            value: value.to_owned(),
        });
    }

    /// 删除所有出现。
    pub fn remove(&mut self, key: &str) {
        self.lines
            .retain(|line| !matches!(line, Line::Key { key: k, .. } if k == key));
    }

    /// 保形渲染。
    pub fn render(&self) -> String {
        let mut out = String::new();
        for line in &self.lines {
            match line {
                Line::Raw(s) | Line::ListContinuation(s) => out.push_str(s),
                Line::Key { key, value } => {
                    out.push_str(key);
                    out.push_str(" = ");
                    out.push_str(value);
                }
            }
            out.push('\n');
        }
        if !self.trailing_newline && out.ends_with('\n') {
            out.pop();
        }
        out
    }
}

fn strip_comment(value: &str) -> &str {
    match value.find('#') {
        Some(i) => &value[..i],
        None => value,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnforceOutcome {
    pub changed_keys: Vec<&'static str>,
    pub created_file: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct OriginalValue {
    present: bool,
    #[serde(default)]
    value: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct RollbackRecord {
    #[serde(default)]
    keys: BTreeMap<String, OriginalValue>,
}

fn read_conf_or_empty(path: &PathBuf) -> io::Result<(SunshineConf, bool)> {
    match fs::read_to_string(path) {
        Ok(s) => Ok((SunshineConf::parse(&s), false)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok((SunshineConf::default(), true)),
        Err(e) => Err(e),
    }
}

fn read_record(path: &PathBuf) -> Result<RollbackRecord, ConfError> {
    match fs::read_to_string(path) {
        Ok(s) => toml::from_str(&s).map_err(|e| ConfError::RecordDecode(e.to_string())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(RollbackRecord::default()),
        Err(e) => Err(e.into()),
    }
}

fn write_record(path: &Path, record: &RollbackRecord) -> Result<(), ConfError> {
    if let Some(parent) = path.parent() {
        fsutil::ensure_private_dir(parent)?;
    }
    let body =
        toml::to_string_pretty(record).map_err(|e| ConfError::RecordEncode(e.to_string()))?;
    let text =
        format!("# ws-daemon：首次强制前 Sunshine 配置项的原值（rollback 用），不要手改\n{body}");
    fsutil::atomic_write(path, text.as_bytes(), 0o600)?;
    Ok(())
}

/// 强制三项安全键；完全满足时什么都不写。
pub fn enforce(paths: &SunshinePaths) -> Result<EnforceOutcome, ConfError> {
    let (mut conf, created_file) = read_conf_or_empty(&paths.conf_file)?;
    let changed_keys: Vec<&'static str> = ENFORCED
        .iter()
        .filter_map(|(k, v)| (conf.get(k) != Some(*v)).then_some(*k))
        .collect();
    if changed_keys.is_empty() {
        return Ok(EnforceOutcome {
            changed_keys,
            created_file: false,
        });
    }

    let mut record = read_record(&paths.enforce_record)?;
    for (key, _) in ENFORCED.iter().filter(|(k, _)| changed_keys.contains(k)) {
        record
            .keys
            .entry((*key).to_owned())
            .or_insert_with(|| match conf.get(key) {
                Some(v) => OriginalValue {
                    present: true,
                    value: v.to_owned(),
                },
                None => OriginalValue {
                    present: false,
                    value: String::new(),
                },
            });
    }
    write_record(&paths.enforce_record, &record)?;

    let mode = fsutil::file_mode(&paths.conf_file).unwrap_or(0o600) & 0o7777;
    for (key, value) in ENFORCED {
        conf.set(key, value);
    }
    if let Some(parent) = paths.conf_file.parent() {
        fs::create_dir_all(parent)?;
    }
    fsutil::atomic_write(&paths.conf_file, conf.render().as_bytes(), mode)?;
    Ok(EnforceOutcome {
        changed_keys,
        created_file,
    })
}

/// 按首次强制时保存的原值回滚；无记录是 no-op。
pub fn rollback(paths: &SunshinePaths) -> Result<(), ConfError> {
    let record = read_record(&paths.enforce_record)?;
    if record.keys.is_empty() && !paths.enforce_record.exists() {
        return Ok(());
    }
    let (mut conf, _) = read_conf_or_empty(&paths.conf_file)?;
    let before = conf.render();
    for (key, original) in &record.keys {
        if original.present {
            conf.set(key, &original.value);
        } else {
            conf.remove(key);
        }
    }
    let after = conf.render();
    if before != after {
        let mode = fsutil::file_mode(&paths.conf_file).unwrap_or(0o600) & 0o7777;
        fsutil::atomic_write(&paths.conf_file, after.as_bytes(), mode)?;
    }
    match fs::remove_file(&paths.enforce_record) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

/// 设置 output_name（只接受十进制数字）；None 表示删除全部出现。
pub fn set_output_name(paths: &SunshinePaths, value: Option<&str>) -> Result<bool, ConfError> {
    if let Some(v) = value
        && (v.is_empty() || !v.chars().all(|c| c.is_ascii_digit()))
    {
        return Err(ConfError::InvalidOutputName);
    }
    let (mut conf, created) = read_conf_or_empty(&paths.conf_file)?;
    if created && value.is_none() {
        return Ok(false);
    }
    let before = conf.render();
    match value {
        Some(v) => conf.set("output_name", v),
        None => conf.remove("output_name"),
    }
    let after = conf.render();
    if before == after {
        return Ok(false);
    }
    let mode = fsutil::file_mode(&paths.conf_file).unwrap_or(0o600) & 0o7777;
    fsutil::atomic_write(&paths.conf_file, after.as_bytes(), mode)?;
    Ok(true)
}

pub fn read_output_name(paths: &SunshinePaths) -> Result<Option<String>, ConfError> {
    let (conf, _) = read_conf_or_empty(&paths.conf_file)?;
    Ok(conf.get("output_name").map(str::to_owned))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    fn paths() -> (tempfile::TempDir, SunshinePaths) {
        let d = tempfile::tempdir().unwrap();
        let p = SunshinePaths::with_dirs(d.path().join("sunshine"), d.path().join("state"));
        (d, p)
    }

    #[test]
    fn first_wins_comments_and_multiline_lists() {
        let c = SunshineConf::parse("a = 1 # x\na = 2\nlist = [\nnokey = bad\n  x\n]\n# a = 9\n");
        assert_eq!(c.get("a"), Some("1"));
        assert_eq!(c.get("nokey"), None);
        assert_eq!(c.get("list"), Some("["));
    }

    #[test]
    fn set_remove_render_preserves_lines_and_newline() {
        let mut c = SunshineConf::parse("# hi\na=1\nraw line");
        c.set("a", "2");
        c.set("b", "x");
        c.remove("missing");
        assert!(c.render().starts_with("# hi\na = 2\nraw line\nb = x"));
        c.remove("b");
        assert!(!c.render().ends_with('\n'));
    }

    #[test]
    fn enforce_noop_writes_nothing() {
        let (_d, p) = paths();
        fs::create_dir_all(&p.config_dir).unwrap();
        let text = "origin_web_ui_allowed = pc\nlan_encryption_mode = 2\nwan_encryption_mode = 2\n";
        fsutil::atomic_write(&p.conf_file, text.as_bytes(), 0o600).unwrap();
        let before_mtime = fs::metadata(&p.conf_file).unwrap().modified().unwrap();
        std::thread::sleep(Duration::from_millis(20));
        let out = enforce(&p).unwrap();
        assert!(out.changed_keys.is_empty());
        assert_eq!(fs::read(&p.conf_file).unwrap(), text.as_bytes());
        assert_eq!(
            fs::metadata(&p.conf_file).unwrap().modified().unwrap(),
            before_mtime
        );
        assert!(!p.enforce_record.exists());
    }

    #[test]
    fn enforce_records_original_once_and_rollback_restores_exact_text() {
        let (_d, p) = paths();
        fs::create_dir_all(&p.config_dir).unwrap();
        let original = "# c\nlan_encryption_mode = 1\nwan_encryption_mode = 0\n";
        fsutil::atomic_write(&p.conf_file, original.as_bytes(), 0o640).unwrap();
        let out = enforce(&p).unwrap();
        assert_eq!(
            out.changed_keys,
            vec![
                "origin_web_ui_allowed",
                "lan_encryption_mode",
                "wan_encryption_mode"
            ]
        );
        assert!(p.enforce_record.exists());
        let rec1 = fs::read(&p.enforce_record).unwrap();
        fsutil::atomic_write(&p.conf_file, b"lan_encryption_mode = 9\n", 0o600).unwrap();
        let out2 = enforce(&p).unwrap();
        assert!(!out2.changed_keys.is_empty());
        assert_eq!(fs::read(&p.enforce_record).unwrap(), rec1);
        rollback(&p).unwrap();
        let rolled = fs::read_to_string(&p.conf_file).unwrap();
        assert!(rolled.contains("lan_encryption_mode = 1"));
        assert!(rolled.contains("wan_encryption_mode = 0"));
        assert!(!rolled.contains("origin_web_ui_allowed = pc"));
        assert!(!p.enforce_record.exists());
        assert_eq!(
            fsutil::file_mode(&p.enforce_record).err().unwrap().kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn missing_conf_created_private_and_modes() {
        let (_d, p) = paths();
        let out = enforce(&p).unwrap();
        assert!(out.created_file);
        assert_eq!(fsutil::file_mode(&p.conf_file).unwrap() & 0o777, 0o600);
        assert_eq!(fsutil::file_mode(&p.enforce_record).unwrap() & 0o777, 0o600);
        assert_eq!(fsutil::file_mode(&p.state_dir).unwrap() & 0o777, 0o700);
    }

    #[test]
    fn output_name_validation_and_write() {
        let (_d, p) = paths();
        fs::create_dir_all(&p.config_dir).unwrap();
        fsutil::atomic_write(&p.conf_file, b"a = 1\n", 0o600).unwrap();
        assert!(set_output_name(&p, Some("3")).unwrap());
        assert_eq!(read_output_name(&p).unwrap().as_deref(), Some("3"));
        assert!(!set_output_name(&p, Some("3")).unwrap());
        assert!(set_output_name(&p, None).unwrap());
        assert_eq!(read_output_name(&p).unwrap(), None);
        assert!(set_output_name(&p, Some("x")).is_err());
    }

    #[test]
    fn absent_original_is_removed_on_rollback() {
        let (_d, p) = paths();
        fs::create_dir_all(&p.config_dir).unwrap();
        fsutil::atomic_write(&p.conf_file, b"x = 1", 0o600).unwrap();
        enforce(&p).unwrap();
        rollback(&p).unwrap();
        let text = fs::read_to_string(&p.conf_file).unwrap();
        assert!(!text.contains("lan_encryption_mode"));
        assert!(!text.contains("wan_encryption_mode"));
        assert!(!text.contains("origin_web_ui_allowed"));
    }

    #[test]
    fn parse_empty() {
        assert_eq!(SunshineConf::parse("").render(), "");
    }

    #[test]
    fn system_time_sanity_for_mtime_test() {
        assert!(SystemTime::now() > SystemTime::UNIX_EPOCH);
    }
}
