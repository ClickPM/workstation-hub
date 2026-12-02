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
    Key {
        key: String,
        value: String,
        raw: String,
        ending: String,
        modified: bool,
    },
    ListContinuation(String),
}

impl Line {
    fn raw_content(raw: &str) -> (&str, &str) {
        if let Some(body) = raw.strip_suffix("\r\n") {
            (body, "\r\n")
        } else if let Some(body) = raw.strip_suffix('\n') {
            (body, "\n")
        } else {
            (raw, "")
        }
    }
}

/// 保留原始字节的 sunshine.conf 表示；未修改的行按原字节渲染。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SunshineConf {
    lines: Vec<Line>,
}

fn split_line_ending(raw: &str) -> (&str, &str) {
    Line::raw_content(raw)
}

fn bracket_delta(value: &str) -> i32 {
    let mut delta = 0i32;
    for b in value.bytes() {
        if b == b'[' {
            delta += 1;
        } else if b == b']' {
            delta -= 1;
        }
    }
    delta
}

fn parse_key_line(raw: &str) -> Option<(String, String, String)> {
    let (content, ending) = split_line_ending(raw);
    let trimmed_start = content.trim_start_matches([' ', '\t']);
    if trimmed_start.is_empty() || trimmed_start.starts_with('#') {
        return None;
    }
    let (key_part, value_part) = trimmed_start.split_once('=')?;
    let key = key_part.trim_end_matches([' ', '\t']);
    if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    let after_eq = value_part.trim_start_matches([' ', '\t']);
    let comment = after_eq.find('#');
    let value = match comment {
        Some(pos) => &after_eq[..pos],
        None => after_eq,
    };
    if value.is_empty() && comment.is_none() {
        return None;
    }
    Some((key.to_owned(), value.to_owned(), ending.to_owned()))
}

impl SunshineConf {
    /// 解析配置文本。first occurrence wins；多行 `[` 值内不识别 key。
    pub fn parse(input: &str) -> Self {
        let mut lines = Vec::new();
        let mut list_depth = 0i32;
        for raw in input.split_inclusive('\n') {
            if list_depth > 0 {
                let (content, _) = split_line_ending(raw);
                list_depth += bracket_delta(content);
                lines.push(Line::ListContinuation(raw.to_owned()));
                continue;
            }
            if let Some((key, value, ending)) = parse_key_line(raw) {
                if value.starts_with('[') {
                    list_depth = bracket_delta(&value).max(0);
                }
                lines.push(Line::Key {
                    key,
                    value,
                    raw: raw.to_owned(),
                    ending,
                    modified: false,
                });
            } else {
                lines.push(Line::Raw(raw.to_owned()));
            }
        }
        Self { lines }
    }

    pub fn read(path: &Path) -> io::Result<Self> {
        let target = resolve_conf_target(path)?;
        Ok(Self::parse(&fs::read_to_string(target)?))
    }

    /// 第一个有效 key 的 Sunshine 语义值：去掉 `=` 后前导空白，不前 trim 尾部空白。
    pub fn get(&self, key: &str) -> Option<&str> {
        self.lines.iter().find_map(|line| match line {
            Line::Key { key: k, value, .. } if k == key => Some(value.as_str()),
            _ => None,
        })
    }

    fn default_ending(&self) -> &'static str {
        for line in &self.lines {
            let raw = match line {
                Line::Raw(raw) | Line::ListContinuation(raw) => raw,
                Line::Key { raw, .. } => raw,
            };
            if raw.ends_with("\r\n") {
                return "\r\n";
            }
            if raw.ends_with('\n') {
                return "\n";
            }
        }
        "\n"
    }

    /// 替换第一个有效出现；不存在则追加。修改行规范化为 `key = value`，保留原行尾风格。
    pub fn set(&mut self, key: &str, value: &str) {
        for line in &mut self.lines {
            if matches!(line, Line::Key { key: k, .. } if k == key) {
                if let Line::Key {
                    key: k,
                    value: v,
                    modified,
                    ..
                } = line
                {
                    *k = key.to_owned();
                    *v = value.to_owned();
                    *modified = true;
                }
                return;
            }
        }
        let ending = self.default_ending().to_owned();
        if matches!(self.lines.last(), Some(Line::Raw(raw) | Line::ListContinuation(raw)) if !raw.ends_with('\n'))
            || matches!(self.lines.last(), Some(Line::Key { raw, .. }) if !raw.ends_with('\n'))
        {
            self.lines.push(Line::Raw(ending.clone()));
        }
        self.lines.push(Line::Key {
            key: key.to_owned(),
            value: value.to_owned(),
            raw: String::new(),
            ending,
            modified: true,
        });
    }

    /// rollback 专用：把第一个出现替换为记录下来的原始行内容，保留该行行尾。
    fn set_raw(&mut self, key: &str, raw_content: &str) {
        for line in &mut self.lines {
            if matches!(line, Line::Key { key: k, .. } if k == key) {
                let ending = match line {
                    Line::Key { ending, .. } => ending.clone(),
                    _ => unreachable!(),
                };
                *line = Line::Raw(format!("{raw_content}{ending}"));
                return;
            }
        }
        let ending = self.default_ending().to_owned();
        if matches!(self.lines.last(), Some(Line::Raw(raw) | Line::ListContinuation(raw)) if !raw.ends_with('\n'))
            || matches!(self.lines.last(), Some(Line::Key { raw, .. }) if !raw.ends_with('\n'))
        {
            self.lines.push(Line::Raw(ending.clone()));
        }
        self.lines.push(Line::Raw(format!("{raw_content}{ending}")));
    }

    fn first_raw_line(&self, key: &str) -> Option<String> {
        self.lines.iter().find_map(|line| match line {
            Line::Key { key: k, raw, .. } if k == key => Some(split_line_ending(raw).0.to_owned()),
            _ => None,
        })
    }

    /// 删除所有有效出现。
    pub fn remove(&mut self, key: &str) {
        self.lines
            .retain(|line| !matches!(line, Line::Key { key: k, .. } if k == key));
    }

    /// 删除第一个有效出现；返回是否删除了行。
    pub fn remove_first(&mut self, key: &str) -> bool {
        if let Some(pos) = self
            .lines
            .iter()
            .position(|line| matches!(line, Line::Key { key: k, .. } if k == key))
        {
            self.lines.remove(pos);
            true
        } else {
            false
        }
    }

    /// 渲染；未触碰行逐字节保持输入。
    pub fn render(&self) -> String {
        let mut out = String::new();
        for line in &self.lines {
            match line {
                Line::Raw(raw) | Line::ListContinuation(raw) => out.push_str(raw),
                Line::Key {
                    key,
                    value,
                    raw,
                    ending,
                    modified,
                } => {
                    if *modified {
                        out.push_str(key);
                        out.push_str(" = ");
                        out.push_str(value);
                        out.push_str(ending);
                    } else {
                        out.push_str(raw);
                    }
                }
            }
        }
        out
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
    #[serde(default)]
    line: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct RollbackRecord {
    #[serde(default)]
    keys: BTreeMap<String, OriginalValue>,
}

/// `output_name` 接管来源记录：
/// - `output_name`: 当前由 ws-daemon 写入的虚拟屏 ID（切回物理屏后为 None）；
/// - `original`: 首次接管前 `sunshine.conf` 中 `output_name` 的原值（存在或不存在）。
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct OutputNameRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    output_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    original: Option<OriginalValue>,
}

/// 解析 sunshine.conf 的最终写入目标：
/// 非符号链接或尚不存在时原样返回；是符号链接时解析真实目标（含悬空链接），
/// 使后续原子替换落在真实目标所在目录，不覆盖符号链接本身。
fn resolve_conf_target(path: &Path) -> io::Result<PathBuf> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(path.to_path_buf()),
        Err(e) => return Err(e),
    };
    if !meta.file_type().is_symlink() {
        return Ok(path.to_path_buf());
    }
    match fs::canonicalize(path) {
        Ok(resolved) => Ok(resolved),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            // 悬空符号链接：手工跟随最多 16 跳得到最终待创建目标路径。
            let mut current = path.to_path_buf();
            for _ in 0..16 {
                let link = fs::read_link(&current)?;
                let next = if link.is_relative() {
                    current
                        .parent()
                        .map(|p| p.join(&link))
                        .unwrap_or_else(|| link.clone())
                } else {
                    link
                };
                match fs::symlink_metadata(&next) {
                    Ok(m) if m.file_type().is_symlink() => current = next,
                    Ok(_) => return Ok(next),
                    Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(next),
                    Err(err) => return Err(err),
                }
            }
            Err(io::Error::other(format!(
                "too many levels of symbolic links: {}",
                path.display()
            )))
        }
        Err(e) => Err(e),
    }
}

fn read_target_or_empty(target: &Path) -> io::Result<(SunshineConf, bool)> {
    match fs::read_to_string(target) {
        Ok(s) => Ok((SunshineConf::parse(&s), false)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok((SunshineConf::default(), true)),
        Err(e) => Err(e),
    }
}

fn read_conf_or_empty(path: &Path) -> io::Result<(SunshineConf, bool)> {
    let target = resolve_conf_target(path)?;
    read_target_or_empty(&target)
}

fn write_target_atomic(target: &Path, content: &[u8]) -> io::Result<()> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let mode = fsutil::file_mode(target).unwrap_or(0o600) & 0o7777;
    fsutil::atomic_write(target, content, mode)?;
    Ok(())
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

/// 强制三项安全键；完全满足时什么都不写，只改写值不同的键行。
pub fn enforce(paths: &SunshinePaths) -> Result<EnforceOutcome, ConfError> {
    enforce_with_hook(paths, || {})
}

fn enforce_with_hook(
    paths: &SunshinePaths,
    before_write: impl FnOnce(),
) -> Result<EnforceOutcome, ConfError> {
    let target = resolve_conf_target(&paths.conf_file)?;
    let (mut conf, created_file) = read_target_or_empty(&target)?;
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
                    line: conf.first_raw_line(key).unwrap_or_default(),
                },
                None => OriginalValue {
                    present: false,
                    value: String::new(),
                    line: String::new(),
                },
            });
    }
    write_record(&paths.enforce_record, &record)?;

    for (key, value) in ENFORCED.iter().filter(|(k, _)| changed_keys.contains(k)) {
        conf.set(key, value);
    }
    before_write();
    write_target_atomic(&target, conf.render().as_bytes())?;
    Ok(EnforceOutcome {
        changed_keys,
        created_file,
    })
}

/// 回滚结果：恢复了的键与被用户改动保留的键。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RollbackOutcome {
    pub restored: Vec<String>,
    pub conflicts: Vec<String>,
}

/// 按首次强制 / 首次接管 `output_name` 时保存的原值回滚；无记录是 no-op。
pub fn rollback(paths: &SunshinePaths) -> Result<RollbackOutcome, ConfError> {
    rollback_with_hook(paths, || {})
}

fn rollback_with_hook(
    paths: &SunshinePaths,
    before_write: impl FnOnce(),
) -> Result<RollbackOutcome, ConfError> {
    let record = read_record(&paths.enforce_record)?;
    let output_record = read_output_name_record(&paths.output_name_record)?;
    let mut outcome = RollbackOutcome::default();
    if record.keys.is_empty() && !paths.enforce_record.exists() && output_record.is_none() {
        return Ok(outcome);
    }
    let target = resolve_conf_target(&paths.conf_file)?;
    let (mut conf, _) = read_target_or_empty(&target)?;
    let before = conf.render();
    for (key, original) in &record.keys {
        // 只有当前值仍等于本进程写入的强制值时才恢复；用户改过的保留并报冲突。
        let enforced = ENFORCED.iter().find(|(k, _)| k == key).map(|(_, v)| *v);
        let still_owned = enforced.is_some_and(|v| conf.get(key) == Some(v));
        if !still_owned {
            warn_key_conflict(key);
            outcome.conflicts.push(key.clone());
            continue;
        }
        if original.present {
            if original.line.is_empty() {
                conf.set(key, &original.value);
            } else {
                conf.set_raw(key, &original.line);
            }
        } else {
            conf.remove_first(key);
        }
        outcome.restored.push(key.clone());
    }
    let mut output_name_conflict = false;
    if let Some(ref output_rec) = output_record
        && let Some(ref original) = output_rec.original
    {
        // 当前值须等于本进程最后落盘的状态（虚拟屏 ID 或物理模式清键后的 None）；
        // 接管后用户手工改过的值或部分写入未落盘状态均判为冲突，保留配置与原值记录。
        let still_owned = conf.get("output_name") == output_rec.output_name.as_deref();
        if !still_owned {
            warn_key_conflict("output_name");
            outcome.conflicts.push("output_name".to_owned());
            output_name_conflict = true;
        } else if original.present {
            if original.line.is_empty() {
                conf.set("output_name", &original.value);
            } else {
                conf.set_raw("output_name", &original.line);
            }
            outcome.restored.push("output_name".to_owned());
        } else if conf.remove_first("output_name") {
            outcome.restored.push("output_name".to_owned());
        }
    }
    let after = conf.render();
    if before != after {
        before_write();
        write_target_atomic(&target, after.as_bytes())?;
    }
    match fs::remove_file(&paths.enforce_record) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    if !output_name_conflict {
        match fs::remove_file(&paths.output_name_record) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(outcome)
}

fn warn_key_conflict(key: &str) {
    tracing::warn!(
        key,
        "sunshine conf key user-edited after enforce; kept on rollback"
    );
}

/// 设置 output_name（只接受十进制数字）；None 表示删除全部出现。
pub fn set_output_name(paths: &SunshinePaths, value: Option<&str>) -> Result<bool, ConfError> {
    set_output_name_with_hook(paths, value, || {})
}

fn set_output_name_with_hook(
    paths: &SunshinePaths,
    value: Option<&str>,
    before_write: impl FnOnce(),
) -> Result<bool, ConfError> {
    if let Some(v) = value
        && (v.is_empty() || !v.chars().all(|c| c.is_ascii_digit()))
    {
        return Err(ConfError::InvalidOutputName);
    }
    let target = resolve_conf_target(&paths.conf_file)?;
    let (mut conf, created) = read_target_or_empty(&target)?;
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
    before_write();
    write_target_atomic(&target, after.as_bytes())?;
    Ok(true)
}

/// 虚拟屏切换写入：单次解析目标路径，用同一份读出内容保存首次原值并原子替换 `output_name`。
pub fn apply_virtual_output_name(paths: &SunshinePaths, id: &str) -> Result<bool, ConfError> {
    apply_virtual_output_name_with_hook(paths, id, || {})
}

fn apply_virtual_output_name_with_hook(
    paths: &SunshinePaths,
    id: &str,
    before_write: impl FnOnce(),
) -> Result<bool, ConfError> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) {
        return Err(ConfError::InvalidOutputName);
    }
    let target = resolve_conf_target(&paths.conf_file)?;
    let (mut conf, _) = read_target_or_empty(&target)?;
    let mut record = read_output_name_record(&paths.output_name_record)?.unwrap_or_default();
    if record.original.is_none() {
        record.original = Some(capture_original_output_name(&conf));
    }
    record.output_name = Some(id.to_owned());
    write_output_name_record(&paths.output_name_record, &record)?;

    let before = conf.render();
    conf.set("output_name", id);
    let after = conf.render();
    if before == after {
        return Ok(false);
    }
    before_write();
    write_target_atomic(&target, after.as_bytes())?;
    Ok(true)
}

/// 物理屏切换清键：单次解析目标路径，先保存首次原值（若原本有该键），
/// 原子清键后更新来源记录。
pub fn apply_physical_output_name(paths: &SunshinePaths) -> Result<bool, ConfError> {
    apply_physical_output_name_with_hook(paths, || {})
}

fn apply_physical_output_name_with_hook(
    paths: &SunshinePaths,
    before_write: impl FnOnce(),
) -> Result<bool, ConfError> {
    let target = resolve_conf_target(&paths.conf_file)?;
    let (mut conf, created) = read_target_or_empty(&target)?;
    let existing = read_output_name_record(&paths.output_name_record)?;
    if !existing.as_ref().is_some_and(|rec| rec.original.is_some()) {
        let original = capture_original_output_name(&conf);
        if original.present {
            let mut record = existing.unwrap_or_default();
            record.original = Some(original);
            write_output_name_record(&paths.output_name_record, &record)?;
        }
    }
    let changed = if created {
        false
    } else {
        let before = conf.render();
        conf.remove("output_name");
        let after = conf.render();
        if before == after {
            false
        } else {
            before_write();
            write_target_atomic(&target, after.as_bytes())?;
            true
        }
    };
    clear_owned_output_name(paths)?;
    Ok(changed)
}

/// 只删除第一个有效且值等于 `expected` 的 `output_name` 行，保留其余同名行。
pub fn remove_owned_output_name(paths: &SunshinePaths, expected: &str) -> Result<bool, ConfError> {
    remove_owned_output_name_with_hook(paths, expected, || {})
}

fn remove_owned_output_name_with_hook(
    paths: &SunshinePaths,
    expected: &str,
    before_write: impl FnOnce(),
) -> Result<bool, ConfError> {
    let target = resolve_conf_target(&paths.conf_file)?;
    let (mut conf, created) = read_target_or_empty(&target)?;
    if created || conf.get("output_name") != Some(expected) {
        return Ok(false);
    }
    let before = conf.render();
    conf.remove_first("output_name");
    let after = conf.render();
    if before == after {
        return Ok(false);
    }
    before_write();
    write_target_atomic(&target, after.as_bytes())?;
    Ok(true)
}

fn read_output_name_record(path: &Path) -> Result<Option<OutputNameRecord>, ConfError> {
    match fs::read_to_string(path) {
        Ok(s) => toml::from_str(&s)
            .map(Some)
            .map_err(|e| ConfError::RecordDecode(e.to_string())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(ConfError::Io(e)),
    }
}

fn write_output_name_record(path: &Path, record: &OutputNameRecord) -> Result<(), ConfError> {
    if let Some(parent) = path.parent() {
        fsutil::ensure_private_dir(parent)?;
    }
    let body =
        toml::to_string_pretty(record).map_err(|e| ConfError::RecordEncode(e.to_string()))?;
    let text = format!(
        "# written by ws-daemon: output_name ownership & rollback record, safe to delete\n{body}"
    );
    fsutil::atomic_write(path, text.as_bytes(), 0o600)?;
    Ok(())
}

fn capture_original_output_name(conf: &SunshineConf) -> OriginalValue {
    match conf.get("output_name") {
        Some(v) => OriginalValue {
            present: true,
            value: v.to_owned(),
            line: conf.first_raw_line("output_name").unwrap_or_default(),
        },
        None => OriginalValue {
            present: false,
            value: String::new(),
            line: String::new(),
        },
    }
}

/// 首次直接从物理模式清除 `output_name` 前，若尚未保存原值且 `sunshine.conf` 原本有该键，
/// 先将其原子写入来源记录，确保后续 rollback 能恢复。
pub fn snapshot_original_output_name_if_present(paths: &SunshinePaths) -> Result<(), ConfError> {
    let existing = read_output_name_record(&paths.output_name_record)?;
    if existing.as_ref().is_some_and(|rec| rec.original.is_some()) {
        return Ok(());
    }
    let (conf, _) = read_conf_or_empty(&paths.conf_file)?;
    let original = capture_original_output_name(&conf);
    if !original.present {
        return Ok(());
    }
    let mut record = existing.unwrap_or_default();
    record.original = Some(original);
    write_output_name_record(&paths.output_name_record, &record)
}

/// 记录本进程写入的 output_name 值（来源记录，0600 原子写）；
/// 首次接管前同步把 `sunshine.conf` 原有的 `output_name`（或原本没有）存进记录。
pub fn record_owned_output_name(paths: &SunshinePaths, id: &str) -> Result<(), ConfError> {
    let mut record = read_output_name_record(&paths.output_name_record)?.unwrap_or_default();
    if record.original.is_none() {
        let (conf, _) = read_conf_or_empty(&paths.conf_file)?;
        record.original = Some(capture_original_output_name(&conf));
    }
    record.output_name = Some(id.to_owned());
    write_output_name_record(&paths.output_name_record, &record)
}

/// 读来源记录里的当前接管 output_name；没有记录或已切回物理模式为 None。
pub fn owned_output_name(paths: &SunshinePaths) -> Result<Option<String>, ConfError> {
    Ok(read_output_name_record(&paths.output_name_record)?.and_then(|r| r.output_name))
}

/// 清除当前虚拟屏接管标记；若记录里保存着原本存在的用户 `output_name`，
/// 保留原值记录供 rollback 恢复，否则删除记录文件。
pub fn clear_owned_output_name(paths: &SunshinePaths) -> Result<(), ConfError> {
    let Some(mut record) = read_output_name_record(&paths.output_name_record)? else {
        return Ok(());
    };
    if record.original.as_ref().is_some_and(|orig| orig.present) {
        if record.output_name.is_some() {
            record.output_name = None;
            write_output_name_record(&paths.output_name_record, &record)?;
        }
        return Ok(());
    }
    match fs::remove_file(&paths.output_name_record) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(ConfError::Io(e)),
    }
}

pub fn read_output_name(paths: &SunshinePaths) -> Result<Option<String>, ConfError> {
    let (conf, _) = read_conf_or_empty(&paths.conf_file)?;
    Ok(conf.get("output_name").map(str::to_owned))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn paths() -> (tempfile::TempDir, SunshinePaths) {
        let d = tempfile::tempdir().unwrap();
        let p = SunshinePaths::with_dirs(d.path().join("sunshine"), d.path().join("state"));
        (d, p)
    }

    #[test]
    fn parse_render_is_byte_preserving() {
        for input in [
            "# hi\r\na\t= 1   # keep\r\n\r\nlist = [\r\nnokey = bad\r\n x\r\n]\r\nlast = no-newline",
            "a=1\nraw line",
            "\t# only tabs and comment\n\n",
            "crlf = x\r\nnext = y\r\n",
            "",
        ] {
            assert_eq!(SunshineConf::parse(input).render(), input);
        }
    }

    #[test]
    fn first_wins_comments_and_multiline_lists() {
        let c = SunshineConf::parse("a = 1 # x\na = 2\nlist = [\nnokey = bad\n  x\n]\n# a = 9\n");
        assert_eq!(c.get("a"), Some("1 "));
        assert_eq!(c.get("nokey"), None);
        assert_eq!(c.get("list"), Some("["));
    }

    #[test]
    fn sunshine_value_semantics_keep_trailing_space() {
        let c = SunshineConf::parse("origin_web_ui_allowed = pc # x\nspaced\t=\t2  \n");
        assert_eq!(c.get("origin_web_ui_allowed"), Some("pc "));
        assert_eq!(c.get("spaced"), Some("2  "));
    }

    #[test]
    fn empty_value_without_comment_is_not_an_entry() {
        let c = SunshineConf::parse("a =\na = 2\nempty_comment = # x\n");
        assert_eq!(c.get("a"), Some("2"));
        assert_eq!(c.get("empty_comment"), Some(""));
    }

    #[test]
    fn set_modified_line_preserves_ending_and_untouched_bytes() {
        let mut c = SunshineConf::parse("# hi\r\na=1   # note\r\nraw line\r\n");
        c.set("a", "2");
        assert_eq!(c.render(), "# hi\r\na = 2\r\nraw line\r\n");
    }

    #[test]
    fn remove_and_append_render() {
        let mut c = SunshineConf::parse("a=1\nraw line\n");
        c.set("b", "x");
        c.remove("a");
        assert_eq!(c.render(), "raw line\nb = x\n");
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
    fn enforce_rewrites_trailing_space_value_as_not_enforced() {
        let (_d, p) = paths();
        fs::create_dir_all(&p.config_dir).unwrap();
        let text =
            "origin_web_ui_allowed = pc # x\nlan_encryption_mode = 2\nwan_encryption_mode = 2\n";
        fsutil::atomic_write(&p.conf_file, text.as_bytes(), 0o600).unwrap();
        let out = enforce(&p).unwrap();
        assert_eq!(out.changed_keys, vec!["origin_web_ui_allowed"]);
        assert!(
            fs::read_to_string(&p.conf_file)
                .unwrap()
                .contains("origin_web_ui_allowed = pc\n")
        );
    }

    #[test]
    fn enforce_records_original_once_and_rollback_restores_exact_bytes() {
        let (_d, p) = paths();
        fs::create_dir_all(&p.config_dir).unwrap();
        let original = "# c\r\nlan_encryption_mode=1   # note\r\nwan_encryption_mode = 0\r\n";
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
        let enforced_text = fs::read_to_string(&p.conf_file)
            .unwrap()
            .replace("lan_encryption_mode = 2", "lan_encryption_mode = 9");
        fsutil::atomic_write(&p.conf_file, enforced_text.as_bytes(), 0o600).unwrap();
        let out2 = enforce(&p).unwrap();
        assert!(!out2.changed_keys.is_empty());
        assert_eq!(fs::read(&p.enforce_record).unwrap(), rec1);
        rollback(&p).unwrap();
        let rolled = fs::read(&p.conf_file).unwrap();
        assert_eq!(rolled, original.as_bytes());
        assert!(!p.enforce_record.exists());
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

    fn user_edit(conf: &std::path::Path, key: &str, value: &str) {
        let text = fs::read_to_string(conf).unwrap();
        let mut c = SunshineConf::parse(&text);
        c.set(key, value);
        fsutil::atomic_write(conf, c.render().as_bytes(), 0o600).unwrap();
    }

    #[test]
    fn rollback_keeps_user_edit_when_original_absent() {
        let (_d, p) = paths();
        fs::create_dir_all(&p.config_dir).unwrap();
        fsutil::atomic_write(&p.conf_file, b"x = 1\n", 0o600).unwrap();
        enforce(&p).unwrap();
        // 用户把强制值 2 改成 5：原记录是「键不存在」，回滚不得动它。
        user_edit(&p.conf_file, "lan_encryption_mode", "5");
        let out = rollback(&p).unwrap();
        let text = fs::read_to_string(&p.conf_file).unwrap();
        assert!(
            text.contains("lan_encryption_mode = 5"),
            "user edit must be kept, got: {text}"
        );
        assert!(!p.enforce_record.exists());
        assert_eq!(out.conflicts, vec!["lan_encryption_mode".to_string()]);
        assert!(!out.restored.iter().any(|k| k == "lan_encryption_mode"));
        // 未动过的两键照常移除（原记录为不存在）。
        assert_eq!(out.restored.len(), 2);
    }

    #[test]
    fn rollback_keeps_user_edit_when_original_present() {
        let (_d, p) = paths();
        fs::create_dir_all(&p.config_dir).unwrap();
        fsutil::atomic_write(&p.conf_file, b"lan_encryption_mode = 1\n", 0o600).unwrap();
        enforce(&p).unwrap();
        // 用户接管后改成 7：不得恢复成原始的 1。
        user_edit(&p.conf_file, "lan_encryption_mode", "7");
        let out = rollback(&p).unwrap();
        let text = fs::read_to_string(&p.conf_file).unwrap();
        assert!(
            text.contains("lan_encryption_mode = 7"),
            "user edit must be kept, got: {text}"
        );
        // 未动过的键照常恢复 / 移除。
        assert!(!text.contains("origin_web_ui_allowed"));
        assert_eq!(out.conflicts, vec!["lan_encryption_mode".to_string()]);
        assert_eq!(out.restored.len(), 2);
    }

    #[test]
    fn parse_empty() {
        assert_eq!(SunshineConf::parse("").render(), "");
    }

    #[test]
    fn output_name_record_roundtrip() {
        let (_d, p) = paths();
        std::fs::create_dir_all(&p.state_dir).unwrap();
        assert_eq!(owned_output_name(&p).unwrap(), None);
        record_owned_output_name(&p, "7").unwrap();
        assert_eq!(owned_output_name(&p).unwrap().as_deref(), Some("7"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&p.output_name_record)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
        clear_owned_output_name(&p).unwrap();
        assert_eq!(owned_output_name(&p).unwrap(), None);
        clear_owned_output_name(&p).unwrap();
    }

    // (review-2 #6) 回滚只删除自己确认拥有的首行，保留用户后加的同名行。
    #[test]
    fn rollback_removes_only_first_owned_duplicate_line() {
        let (_d, p) = paths();
        fs::create_dir_all(&p.config_dir).unwrap();
        fsutil::atomic_write(&p.conf_file, b"x = 1\n", 0o600).unwrap();
        enforce(&p).unwrap();
        // 用户在 daemon 追加的强制行之后又手写了一条同名配置。
        let mut text = fs::read_to_string(&p.conf_file).unwrap();
        text.push_str("lan_encryption_mode = 1\n");
        fsutil::atomic_write(&p.conf_file, text.as_bytes(), 0o600).unwrap();

        let out = rollback(&p).unwrap();
        assert!(out.restored.iter().any(|k| k == "lan_encryption_mode"));
        let after = fs::read_to_string(&p.conf_file).unwrap();
        assert!(
            !after.contains("lan_encryption_mode = 2"),
            "daemon-added line must be removed, got: {after}"
        );
        assert!(
            after.contains("lan_encryption_mode = 1\n"),
            "user duplicate line must be preserved, got: {after}"
        );
    }

    // (review-2 #6) 启动清理只删除自己确认拥有的 output_name 首行，保留其后的用户副屏设置。
    #[test]
    fn remove_owned_output_name_preserves_subsequent_user_line() {
        let (_d, p) = paths();
        fs::create_dir_all(&p.config_dir).unwrap();
        fsutil::atomic_write(&p.conf_file, b"output_name = 60\noutput_name = 5\n", 0o600).unwrap();
        // 不匹配时不删。
        assert!(!remove_owned_output_name(&p, "99").unwrap());
        assert_eq!(
            fs::read_to_string(&p.conf_file).unwrap(),
            "output_name = 60\noutput_name = 5\n"
        );
        // 匹配首行时只删首行，保留后续用户的 output_name = 5。
        assert!(remove_owned_output_name(&p, "60").unwrap());
        assert_eq!(
            fs::read_to_string(&p.conf_file).unwrap(),
            "output_name = 5\n"
        );
    }

    // (PR review #2) sunshine.conf 为符号链接时，强制配置、采集切换、回滚均须在真实目标目录原子替换，
    // 不得用普通文件覆盖符号链接本身。
    #[cfg(unix)]
    #[test]
    fn symlink_conf_preserved_across_enforce_output_name_and_rollback() {
        use std::os::unix::fs::symlink;

        let (d, p) = paths();
        let dotfiles = d.path().join("dotfiles");
        fs::create_dir_all(&dotfiles).unwrap();
        fs::create_dir_all(&p.config_dir).unwrap();
        let real_conf = dotfiles.join("sunshine.conf");
        let original = "lan_encryption_mode = 1\nwan_encryption_mode = 0\n";
        fsutil::atomic_write(&real_conf, original.as_bytes(), 0o640).unwrap();
        symlink(&real_conf, &p.conf_file).unwrap();

        let assert_link_intact = |stage: &str| {
            let meta = fs::symlink_metadata(&p.conf_file).unwrap();
            assert!(
                meta.file_type().is_symlink(),
                "sunshine.conf must remain a symlink after {stage}"
            );
            assert_eq!(
                fs::read_link(&p.conf_file).unwrap(),
                real_conf,
                "symlink target must remain unchanged after {stage}"
            );
        };

        // 1. 强制配置
        let enforced = enforce(&p).unwrap();
        assert!(!enforced.changed_keys.is_empty());
        assert_link_intact("enforce");
        let after_enforce = fs::read_to_string(&real_conf).unwrap();
        assert!(after_enforce.contains("lan_encryption_mode = 2"));

        // 2. 采集切换（写入、删除与移除 owned output_name）
        assert!(set_output_name(&p, Some("60")).unwrap());
        assert_link_intact("set_output_name(Some)");
        assert!(
            fs::read_to_string(&real_conf)
                .unwrap()
                .contains("output_name = 60")
        );
        assert!(set_output_name(&p, None).unwrap());
        assert_link_intact("set_output_name(None)");
        assert!(
            !fs::read_to_string(&real_conf)
                .unwrap()
                .contains("output_name")
        );
        assert!(set_output_name(&p, Some("60")).unwrap());
        assert!(remove_owned_output_name(&p, "60").unwrap());
        assert_link_intact("remove_owned_output_name");
        assert!(
            !fs::read_to_string(&real_conf)
                .unwrap()
                .contains("output_name")
        );

        // 3. 回滚
        rollback(&p).unwrap();
        assert_link_intact("rollback");
        assert_eq!(fs::read_to_string(&real_conf).unwrap(), original);
        assert_eq!(fsutil::file_mode(&real_conf).unwrap() & 0o777, 0o640);
    }

    // (PR review #1) 原有 output_name = 5 → 切虚拟屏 → 切物理屏（物理模式仍不写该键）→ 回滚必须恢复原值。
    #[test]
    fn output_name_rollback_restores_original_value_after_virtual_and_physical() {
        let (_d, p) = paths();
        fs::create_dir_all(&p.config_dir).unwrap();
        fs::create_dir_all(&p.state_dir).unwrap();
        let original = "a = 1\noutput_name = 5   # side\n";
        fsutil::atomic_write(&p.conf_file, original.as_bytes(), 0o600).unwrap();

        // 切虚拟屏（接管 output_name）
        record_owned_output_name(&p, "62").unwrap();
        assert!(set_output_name(&p, Some("62")).unwrap());
        assert_eq!(read_output_name(&p).unwrap().as_deref(), Some("62"));

        // 切物理屏（物理模式仍不写 output_name）
        assert!(set_output_name(&p, None).unwrap());
        clear_owned_output_name(&p).unwrap();
        assert_eq!(read_output_name(&p).unwrap(), None);
        assert_eq!(owned_output_name(&p).unwrap(), None);

        // 回滚恢复原始 output_name 行
        let out = rollback(&p).unwrap();
        assert!(
            out.restored.iter().any(|k| k == "output_name"),
            "rollback must restore original output_name, got: {out:?}"
        );
        assert!(out.conflicts.is_empty());
        assert_eq!(
            fs::read_to_string(&p.conf_file).unwrap(),
            original,
            "original output_name line must be restored byte-for-byte"
        );
        assert!(!p.output_name_record.exists());
    }

    // (PR review #1) 对照：原本没有 output_name 时，无论经虚拟→物理→回滚还是虚拟→直接回滚，回滚后仍没有该键。
    #[test]
    fn output_name_rollback_keeps_absent_when_originally_absent() {
        let (_d, p) = paths();
        fs::create_dir_all(&p.config_dir).unwrap();
        fs::create_dir_all(&p.state_dir).unwrap();
        fsutil::atomic_write(&p.conf_file, b"a = 1\n", 0o600).unwrap();

        // 路径 1：虚拟 → 物理 → 回滚
        record_owned_output_name(&p, "62").unwrap();
        set_output_name(&p, Some("62")).unwrap();
        set_output_name(&p, None).unwrap();
        clear_owned_output_name(&p).unwrap();
        let out1 = rollback(&p).unwrap();
        assert!(out1.conflicts.is_empty());
        assert_eq!(read_output_name(&p).unwrap(), None);
        assert!(!p.output_name_record.exists());

        // 路径 2：虚拟 → 直接回滚
        record_owned_output_name(&p, "63").unwrap();
        set_output_name(&p, Some("63")).unwrap();
        let out2 = rollback(&p).unwrap();
        assert!(
            out2.restored.iter().any(|k| k == "output_name"),
            "direct rollback from virtual must remove owned output_name, got: {out2:?}"
        );
        assert_eq!(read_output_name(&p).unwrap(), None);
        assert!(!p.output_name_record.exists());
    }

    // (PR review #1) 接管后用户手工改过 output_name 时，回滚保留用户值并报告冲突。
    #[test]
    fn output_name_rollback_keeps_user_edit_after_takeover() {
        let (_d, p) = paths();
        fs::create_dir_all(&p.config_dir).unwrap();
        fs::create_dir_all(&p.state_dir).unwrap();
        fsutil::atomic_write(&p.conf_file, b"a = 1\noutput_name = 5\n", 0o600).unwrap();

        record_owned_output_name(&p, "62").unwrap();
        set_output_name(&p, Some("62")).unwrap();
        user_edit(&p.conf_file, "output_name", "9");

        let out = rollback(&p).unwrap();
        assert_eq!(read_output_name(&p).unwrap().as_deref(), Some("9"));
        assert_eq!(out.conflicts, vec!["output_name".to_owned()]);
        assert!(!out.restored.iter().any(|k| k == "output_name"));
        assert!(p.output_name_record.exists());
    }

    // (review-7 #2) 读完目标 A 之后、写入之前把符号链接改指 B，
    // enforce / 采集切换 / rollback 均须把内容写回同一次解析出的 A，不得覆盖新目标 B。
    #[cfg(unix)]
    #[test]
    fn symlink_retarget_between_read_and_write_does_not_overwrite_new_target() {
        use std::os::unix::fs::symlink;

        let retarget = |link: &Path, new_target: &Path| {
            fs::remove_file(link).unwrap();
            symlink(new_target, link).unwrap();
        };

        // 1. enforce
        {
            let (d, p) = paths();
            fs::create_dir_all(&p.config_dir).unwrap();
            let target_a = d.path().join("a.conf");
            let target_b = d.path().join("b.conf");
            let b_orig = "custom_b = keep\n";
            fsutil::atomic_write(&target_a, b"lan_encryption_mode = 1\n", 0o600).unwrap();
            fsutil::atomic_write(&target_b, b_orig.as_bytes(), 0o600).unwrap();
            symlink(&target_a, &p.conf_file).unwrap();

            enforce_with_hook(&p, || retarget(&p.conf_file, &target_b)).unwrap();
            assert_eq!(
                fs::read_to_string(&target_b).unwrap(),
                b_orig,
                "enforce must not overwrite retargeted symlink destination B"
            );
            assert!(
                fs::read_to_string(&target_a)
                    .unwrap()
                    .contains("lan_encryption_mode = 2"),
                "enforce must write back to originally resolved target A"
            );
        }

        // 2. 采集切换（set_output_name 与 remove_owned_output_name）
        {
            let (d, p) = paths();
            fs::create_dir_all(&p.config_dir).unwrap();
            let target_a = d.path().join("a.conf");
            let target_b = d.path().join("b.conf");
            let b_orig = "custom_b = keep\n";
            fsutil::atomic_write(&target_a, b"a = 1\n", 0o600).unwrap();
            fsutil::atomic_write(&target_b, b_orig.as_bytes(), 0o600).unwrap();
            symlink(&target_a, &p.conf_file).unwrap();

            assert!(
                set_output_name_with_hook(&p, Some("60"), || retarget(&p.conf_file, &target_b))
                    .unwrap()
            );
            assert_eq!(
                fs::read_to_string(&target_b).unwrap(),
                b_orig,
                "set_output_name must not overwrite retargeted destination B"
            );
            assert!(
                fs::read_to_string(&target_a)
                    .unwrap()
                    .contains("output_name = 60")
            );

            retarget(&p.conf_file, &target_a);
            assert!(
                remove_owned_output_name_with_hook(&p, "60", || retarget(&p.conf_file, &target_b))
                    .unwrap()
            );
            assert_eq!(
                fs::read_to_string(&target_b).unwrap(),
                b_orig,
                "remove_owned_output_name must not overwrite retargeted destination B"
            );
            assert!(
                !fs::read_to_string(&target_a)
                    .unwrap()
                    .contains("output_name")
            );

            // apply_virtual_output_name 与 apply_physical_output_name（读取、保存原值、写入同目标）
            retarget(&p.conf_file, &target_a);
            fsutil::atomic_write(&target_a, b"a = 1\noutput_name = 5\n", 0o600).unwrap();
            assert!(
                apply_virtual_output_name_with_hook(&p, "62", || retarget(&p.conf_file, &target_b))
                    .unwrap()
            );
            assert_eq!(fs::read_to_string(&target_b).unwrap(), b_orig);
            assert!(
                fs::read_to_string(&target_a)
                    .unwrap()
                    .contains("output_name = 62")
            );

            retarget(&p.conf_file, &target_a);
            assert!(
                apply_physical_output_name_with_hook(&p, || retarget(&p.conf_file, &target_b))
                    .unwrap()
            );
            assert_eq!(fs::read_to_string(&target_b).unwrap(), b_orig);
            assert!(
                !fs::read_to_string(&target_a)
                    .unwrap()
                    .contains("output_name")
            );
        }

        // 3. rollback
        {
            let (d, p) = paths();
            fs::create_dir_all(&p.config_dir).unwrap();
            let target_a = d.path().join("a.conf");
            let target_b = d.path().join("b.conf");
            let a_orig = "lan_encryption_mode = 1\nwan_encryption_mode = 0\n";
            let b_orig = "custom_b = keep\n";
            fsutil::atomic_write(&target_a, a_orig.as_bytes(), 0o600).unwrap();
            fsutil::atomic_write(&target_b, b_orig.as_bytes(), 0o600).unwrap();
            symlink(&target_a, &p.conf_file).unwrap();
            enforce(&p).unwrap();

            rollback_with_hook(&p, || retarget(&p.conf_file, &target_b)).unwrap();
            assert_eq!(
                fs::read_to_string(&target_b).unwrap(),
                b_orig,
                "rollback must not overwrite retargeted destination B"
            );
            assert_eq!(fs::read_to_string(&target_a).unwrap(), a_orig);
        }
    }

    // (review-7 #4) 切回物理屏时若配置已清键但来源记录尚未更新（记录仍是 62、原值是 5），
    // 回滚判为冲突时必须保留原值记录，不得删除。
    #[test]
    fn output_name_rollback_keeps_record_on_conflict_after_partial_physical_switch() {
        let (_d, p) = paths();
        fs::create_dir_all(&p.config_dir).unwrap();
        fs::create_dir_all(&p.state_dir).unwrap();
        fsutil::atomic_write(&p.conf_file, b"a = 1\noutput_name = 5   # side\n", 0o600).unwrap();

        // 切虚拟屏 62：记录里 output_name = 62、original = 5。
        assert!(apply_virtual_output_name(&p, "62").unwrap());
        // 模拟切回物理屏时配置已清键、进程在更新来源记录前退出。
        assert!(set_output_name(&p, None).unwrap());
        assert_eq!(read_output_name(&p).unwrap(), None);
        assert_eq!(owned_output_name(&p).unwrap().as_deref(), Some("62"));

        let out = rollback(&p).unwrap();
        assert_eq!(out.conflicts, vec!["output_name".to_owned()]);
        assert!(!out.restored.iter().any(|k| k == "output_name"));
        assert!(
            p.output_name_record.exists(),
            "output_name rollback record must be preserved on conflict"
        );
        let kept = read_output_name_record(&p.output_name_record)
            .unwrap()
            .expect("record must remain readable");
        let orig = kept.original.expect("original value must remain in record");
        assert!(orig.present);
        assert_eq!(orig.value, "5   ");
        assert_eq!(orig.line, "output_name = 5   # side");
    }
}
