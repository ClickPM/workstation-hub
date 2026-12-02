//! 显式结束串流会话的窄接口。

use crate::sunshine::api::{ApiError, SunshineApi};

/// sunshine.end_session：仅用户显式「结束串流会话」时调用；切流路径禁止（规则 2）
pub async fn end_session(api: &SunshineApi) -> Result<bool, ApiError> {
    const PATH: &str = "/api/apps/close";
    let bytes = api.post_json(PATH, "{}".to_owned()).await?;
    parse_end_session_response(&bytes)
}

fn parse_end_session_response(bytes: &[u8]) -> Result<bool, ApiError> {
    if bytes.is_empty() {
        return Ok(false);
    }
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|e| ApiError::Decode(e.to_string()))?;
    Ok(value
        .get("status")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    // (自查 Cat-5 / review-3 #10) 空响应体或 JSON 缺少布尔 status 时均不得当成确认成功（true）。
    #[test]
    fn missing_or_non_bool_status_is_not_confirmed_success() {
        assert!(parse_end_session_response(br#"{"status":true}"#).unwrap());
        assert!(!parse_end_session_response(br#"{"status":false}"#).unwrap());
        assert!(!parse_end_session_response(b"").unwrap());
        assert!(!parse_end_session_response(br#"{"error":"busy"}"#).unwrap());
        assert!(!parse_end_session_response(br#"{"status":"true"}"#).unwrap());
    }
}
