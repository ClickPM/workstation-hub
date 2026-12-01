//! 显式结束串流会话的窄接口。

use crate::sunshine::api::{ApiError, SunshineApi};

/// sunshine.end_session：仅用户显式「结束串流会话」时调用；切流路径禁止（规则 2）
pub async fn end_session(api: &SunshineApi) -> Result<bool, ApiError> {
    const PATH: &str = "/api/apps/close";
    let bytes = api.post_json(PATH, "{}".to_owned()).await?;
    if bytes.is_empty() {
        return Ok(true);
    }
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|e| ApiError::Decode(e.to_string()))?;
    Ok(value
        .get("status")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true))
}
