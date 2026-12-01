//! `trust.toml` Schema（服务端信任库，02 § 3.4「信任库」）；拒绝未知字段。

use super::{ConfigError, finish_validation, invalid, parse_and_validate};
use crate::config::hosts::SpkiSha256;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
pub use toml::value::Datetime;

/// `trust.toml` 顶层结构。
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TrustFile {
    /// 受信客户端列表。
    #[serde(default)]
    pub clients: Vec<TrustedClient>,
}

/// 一个受信客户端。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TrustedClient {
    /// 客户端证书的 SPKI SHA-256 指纹（64 位小写 hex）。
    pub spki_sha256: SpkiSha256,
    /// 显示名。
    pub label: String,
    /// 添加时刻，必须带偏移量。
    pub added_at: Datetime,
}

impl TrustFile {
    /// 解析并校验 TOML 文本。
    pub fn from_toml_str(input: &str) -> Result<Self, ConfigError> {
        parse_and_validate(input, Self::validate)
    }

    /// 序列化为 TOML；先校验再写出。
    pub fn to_toml_string(&self) -> Result<String, ConfigError> {
        finish_validation(self.validate())?;
        toml::to_string_pretty(self).map_err(|e| ConfigError::Invalid {
            path: "trust".into(),
            reason: e.to_string(),
        })
    }

    pub(crate) fn validate(&self) -> Vec<ConfigError> {
        let mut errors = Vec::new();
        let mut seen = HashSet::new();
        for (i, client) in self.clients.iter().enumerate() {
            if !seen.insert(client.spki_sha256) {
                errors.push(invalid(
                    format!("clients[{i}].spki_sha256"),
                    "duplicate spki_sha256",
                ));
            }
            let dt = &client.added_at;
            if dt.date.is_none() || dt.time.is_none() || dt.offset.is_none() {
                errors.push(invalid(
                    format!("clients[{i}].added_at"),
                    "must be an offset date-time, e.g. 2026-12-01T12:00:00Z",
                ));
            }
        }
        errors
    }
}
