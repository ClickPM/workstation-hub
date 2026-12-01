//! 本地 TOML 配置 Schema；配置文件拒绝未知字段与未知枚举值。

use thiserror::Error;

pub mod daemon;
pub mod displays;
pub mod hosts;
pub mod policies;
pub mod trust;

/// 配置解析或语义校验错误。
#[derive(Debug, Error)]
pub enum ConfigError {
    /// TOML 语法或类型错误，保留行列信息。
    #[error("TOML parse error: {0}")]
    Parse(#[from] toml::de::Error),
    /// 单个语义校验错误。
    #[error("invalid config at {path}: {reason}")]
    Invalid {
        /// 配置路径，例如 `network.listen[0]`。
        path: String,
        /// 失败原因。
        reason: String,
    },
    /// 多条语义校验错误。
    #[error("invalid config: {0:?}")]
    Multiple(Vec<ConfigError>),
}

pub(crate) fn invalid(path: impl Into<String>, reason: impl Into<String>) -> ConfigError {
    ConfigError::Invalid {
        path: path.into(),
        reason: reason.into(),
    }
}

pub(crate) fn finish_validation(errors: Vec<ConfigError>) -> Result<(), ConfigError> {
    match errors.len() {
        0 => Ok(()),
        1 => Err(errors.into_iter().next().expect("one error")),
        _ => Err(ConfigError::Multiple(errors)),
    }
}

pub(crate) fn parse_and_validate<T>(
    input: &str,
    validate: impl FnOnce(&T) -> Vec<ConfigError>,
) -> Result<T, ConfigError>
where
    T: serde::de::DeserializeOwned,
{
    let value: T = toml::from_str(input)?;
    finish_validation(validate(&value))?;
    Ok(value)
}
