//! sunshine.status 处理器与纯映射。

use crate::sunshine::log::CaptureBackend as LogBackend;
use crate::sunshine::{Sunshine, SunshineHost, SunshineStatus};

use super::types::SunshineStatusOut;

/// 纯映射：Sunshine 汇总状态 → RPC 输出。
pub fn status_out(status: &SunshineStatus) -> SunshineStatusOut {
    let capture_backend = match status.capture_backend {
        LogBackend::Sck => Some(ws_proto::wire::rpc::CaptureBackend::Sck),
        LogBackend::AvFoundation => Some(ws_proto::wire::rpc::CaptureBackend::AvFoundation),
        LogBackend::Kms => Some(ws_proto::wire::rpc::CaptureBackend::Kms),
        _ => None,
    };
    SunshineStatusOut {
        version: status.version.clone(),
        running: status.api_ok,
        sessions: status.sessions.unwrap_or(0),
        encoder: (!status.encoders.is_empty()).then(|| status.encoders.join(", ")),
        capture_backend,
    }
}

/// sunshine.status 处理器；尽力而为，不失败。
pub async fn sunshine_status<H: SunshineHost>(s: &Sunshine<H>) -> SunshineStatusOut {
    status_out(&s.status().await)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sunshine::log::CaptureBackend;

    fn status(
        backend: CaptureBackend,
        encoders: Vec<&str>,
        sessions: Option<u32>,
    ) -> SunshineStatus {
        SunshineStatus {
            install: Err("not exercised".to_owned()),
            version: Some("2026.1128.53041".to_owned()),
            api_ok: true,
            conf_enforced: true,
            live_enforced: Some(true),
            output_name: None,
            sessions,
            encoders: encoders.iter().map(|s| s.to_string()).collect(),
            capture_backend: backend,
        }
    }

    #[test]
    fn mapping_known_backend_and_encoders() {
        let out = status_out(&status(
            CaptureBackend::Sck,
            vec![
                "H.264: h264_vt [videotoolbox]",
                "HEVC: hevc_vt [videotoolbox]",
            ],
            Some(2),
        ));
        assert_eq!(out.version.as_deref(), Some("2026.1128.53041"));
        assert!(out.running);
        assert_eq!(out.sessions, 2);
        assert_eq!(
            out.encoder.as_deref(),
            Some("H.264: h264_vt [videotoolbox], HEVC: hevc_vt [videotoolbox]")
        );
        assert_eq!(
            out.capture_backend,
            Some(ws_proto::wire::rpc::CaptureBackend::Sck)
        );
    }

    #[test]
    fn mapping_unknown_backend_empty_encoders_no_sessions() {
        for backend in [
            CaptureBackend::NvFbc,
            CaptureBackend::Wayland,
            CaptureBackend::X11,
            CaptureBackend::Unknown,
        ] {
            let out = status_out(&status(backend, vec![], None));
            assert_eq!(out.capture_backend, None, "{backend:?}");
            assert_eq!(out.encoder, None);
            assert_eq!(out.sessions, 0);
        }
        let kms = status_out(&status(CaptureBackend::Kms, vec!["x"], Some(0)));
        assert_eq!(
            kms.capture_backend,
            Some(ws_proto::wire::rpc::CaptureBackend::Kms)
        );
        let avf = status_out(&status(CaptureBackend::AvFoundation, vec!["x"], Some(0)));
        assert_eq!(
            avf.capture_backend,
            Some(ws_proto::wire::rpc::CaptureBackend::AvFoundation)
        );
    }
}
