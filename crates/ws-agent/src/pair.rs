//! R6 CPace 配对编排：候选地址串行尝试、完整 SPKI 锚定与单写者提交。

use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use ws_core::HostId;
use ws_core::cpace::PairCode;
use ws_core::pair::{
    PairClientOptions, PairClientOutcome, PairError, run_pair_client_authenticated,
};
use ws_proto::config::hosts::{EndpointConfig, HostConfig, LinkKind, Os, SpkiSha256};
use ws_proto::error_code::ErrorCode;
use ws_proto::local::{LocalHostsPairCpaceParams, LocalHostsPairCpaceResult, LocalPairCpaceStatus};
use ws_proto::wire::pair::{PairFinish, PairOs};
use ws_proto::wire::rpc::WireError;

use crate::discover::valid_spki_prefix;
use crate::registry::{HostRegistry, RegistryError};
use crate::win32::egress::{EgressProbe, probe_egress};

const PAIR_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Debug)]
/// 配对参数的安全校验与规范化；配对码只以 `PairCode` 形式存在。
pub struct ValidatedPairParams {
    /// SPKI 前 8 字节。
    pub spki_prefix: [u8; 8],
    /// 去重后的候选地址。
    pub addrs: Vec<SocketAddr>,
    /// 规范化配对码。
    pub code: PairCode,
    /// 可选展示名。
    pub label: Option<String>,
    /// 可选主机 id。
    pub host_id: Option<String>,
}

/// 校验本地配对参数，绝不记录或回显配对码。
pub fn validate_params(
    params: &LocalHostsPairCpaceParams,
) -> Result<ValidatedPairParams, WireError> {
    if !valid_spki_prefix(&params.spki_prefix) {
        return Err(invalid("spki_prefix must be 16 lowercase hex characters"));
    }
    if params.addrs.is_empty() || params.addrs.len() > 32 {
        return Err(invalid("addrs must contain 1..=32 socket addresses"));
    }
    let mut addrs = Vec::with_capacity(params.addrs.len());
    for raw in &params.addrs {
        let addr = raw
            .parse::<SocketAddr>()
            .map_err(|_| invalid("addrs contains an invalid socket address"))?;
        if addr.port() == 0 || addr.ip().is_unspecified() || addr.ip().is_multicast() {
            return Err(invalid(
                "addrs contains an unspecified, multicast, or zero-port address",
            ));
        }
        if !addrs.contains(&addr) {
            addrs.push(addr);
        }
    }
    let code = PairCode::normalize(&params.code).map_err(|_| invalid("invalid pair code"))?;
    let label = params
        .label
        .as_deref()
        .map(validate_label)
        .transpose()?
        .flatten();
    let host_id = params
        .host_id
        .as_deref()
        .map(validate_host_id)
        .transpose()?;
    let mut prefix = [0u8; 8];
    for (index, byte) in prefix.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&params.spki_prefix[index * 2..index * 2 + 2], 16)
            .map_err(|_| invalid("invalid spki_prefix"))?;
    }
    Ok(ValidatedPairParams {
        spki_prefix: prefix,
        addrs,
        code,
        label,
        host_id,
    })
}

fn invalid(message: &str) -> WireError {
    WireError {
        code: ErrorCode::InvalidParams,
        message: message.into(),
    }
}

fn validate_label(label: &str) -> Result<Option<String>, WireError> {
    if label.is_empty() {
        return Ok(None);
    }
    if label.len() > 128 || label.chars().any(char::is_control) {
        return Err(invalid(
            "label must be 1..=128 bytes without control characters",
        ));
    }
    Ok(Some(label.to_owned()))
}

/// 规则与主机 id 共用的安全 ASCII 校验。
pub fn validate_host_id(id: &str) -> Result<String, WireError> {
    if id.is_empty()
        || id.starts_with('-')
        || id.len() > 64
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
    {
        return Err(invalid("host_id must be 1..=64 safe ASCII characters"));
    }
    Ok(id.to_owned())
}

fn classify_addr(addr: SocketAddr) -> Option<(LinkKind, String)> {
    let EgressProbe {
        egress: ws_core::channel::Egress::Interface { name, kind },
        ..
    } = probe_egress(addr, None)
    else {
        return None;
    };
    matches!(kind, LinkKind::Usb4Tb | LinkKind::Wired).then_some((kind, name))
}

/// 服务端拒绝结果；消息由核心层固定安全文案产生，绝不含配对码。
pub fn rejected_result(error: PairError) -> Option<LocalHostsPairCpaceResult> {
    let PairError::Rejected {
        code,
        message,
        remaining_attempts,
    } = error
    else {
        return None;
    };
    Some(LocalHostsPairCpaceResult {
        status: LocalPairCpaceStatus::Rejected,
        host: None,
        remaining_attempts,
        code: Some(code),
        message: Some(message),
    })
}

/// 执行生产 CPace 配对并原子写入主机注册表。
pub async fn pair_cpace(
    registry: Arc<HostRegistry>,
    params: LocalHostsPairCpaceParams,
) -> Result<LocalHostsPairCpaceResult, WireError> {
    let validated = validate_params(&params)?;
    let identity = registry.identity();
    let mut client_label = String::new();
    for ch in crate::win32::egress::local_hostname().chars() {
        if ch.is_control() {
            continue;
        }
        if client_label.len() + ch.len_utf8() > 128 {
            break;
        }
        client_label.push(ch);
    }
    let client_label = if client_label.is_empty() {
        "Windows".to_owned()
    } else {
        client_label
    };
    let mut classified = Vec::new();
    for addr in validated.addrs.clone() {
        if let Some((kind, _)) = classify_addr(addr) {
            classified.push((addr, kind));
        }
    }
    if classified.is_empty() {
        return Err(WireError {
            code: ErrorCode::NotReachableFromHere,
            message: "no candidate address is reachable over USB4/Thunderbolt or wired egress"
                .into(),
        });
    }
    for (addr, _kind) in classified.clone() {
        let result = run_pair_client_authenticated(PairClientOptions {
            addr,
            bind: None,
            identity: identity.clone(),
            spki_prefix: validated.spki_prefix,
            code: validated.code.clone(),
            client_label: client_label.clone(),
            timeout: PAIR_TIMEOUT,
        })
        .await;
        match result {
            Ok(outcome) => {
                return finish_pair(registry, validated, outcome, &classified)
                    .await
                    .map(|host| LocalHostsPairCpaceResult {
                        status: LocalPairCpaceStatus::Paired,
                        host: Some(host),
                        remaining_attempts: None,
                        code: None,
                        message: None,
                    });
            }
            Err(error @ PairError::Rejected { .. }) => {
                return Ok(rejected_result(error).expect("rejected result"));
            }
            Err(PairError::PinnedKeyMismatch) => {
                return Err(WireError {
                    code: ErrorCode::PinnedKeyMismatch,
                    message: "paired server SPKI does not match the discovered prefix".into(),
                });
            }
            Err(_) => {}
        }
    }
    Err(WireError {
        code: ErrorCode::Timeout,
        message: "no candidate address completed CPace pairing".into(),
    })
}

async fn finish_pair(
    registry: Arc<HostRegistry>,
    params: ValidatedPairParams,
    outcome: PairClientOutcome,
    candidates: &[(SocketAddr, LinkKind)],
) -> Result<ws_proto::local::LocalHostSummary, WireError> {
    if outcome.server_spki.as_bytes()[..8] != params.spki_prefix {
        return Err(WireError {
            code: ErrorCode::PinnedKeyMismatch,
            message: "paired server SPKI does not match the discovered prefix".into(),
        });
    }
    let PairFinish { os, hostname, .. } = outcome.finish;
    let os = match os {
        PairOs::Macos => Os::Macos,
        PairOs::Linux => Os::Linux,
        PairOs::Unknown => {
            return Err(WireError {
                code: ErrorCode::InvalidParams,
                message: "pair_finish contains an unsupported OS".into(),
            });
        }
    };
    if hostname.is_empty() || hostname.len() > 255 || hostname.chars().any(char::is_control) {
        return Err(WireError {
            code: ErrorCode::InvalidParams,
            message: "pair_finish contains an invalid hostname".into(),
        });
    }
    let default_id = format!("host-{}", hex_prefix(outcome.server_spki));
    let id = params.host_id.clone().unwrap_or(default_id);
    validate_host_id(&id)?;
    let candidate = HostConfig {
        id,
        label: params.label.unwrap_or(hostname),
        os,
        enabled: true,
        pinned_spki_sha256: SpkiSha256::from_bytes(*outcome.server_spki.as_bytes()),
        ssh_bootstrap_target: String::new(),
        endpoints: candidates
            .iter()
            .enumerate()
            .map(|(index, (addr, kind))| EndpointConfig {
                id: format!("discovered-{}", index + 1),
                priority: index as u32 + 1,
                addr: *addr,
                kind_hint: *kind,
                via_host: None,
                bind_local_ip: None,
            })
            .collect(),
        clipboard: Default::default(),
        stream: Default::default(),
    };
    registry
        .upsert_paired_host(params.host_id, candidate)
        .await
        .map(|(host, _)| host)
        .map_err(|error| match error {
            RegistryError::InvalidParams(message) => invalid(&message),
            other => WireError {
                code: other.error_code(),
                message: other.to_string(),
            },
        })
}

fn hex_prefix(host_id: HostId) -> String {
    host_id.as_bytes()[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// 测试缝：使用注入的配对执行器，不接触真实网络。
pub async fn pair_cpace_with_runner<R, F>(
    registry: Arc<HostRegistry>,
    params: LocalHostsPairCpaceParams,
    mut runner: R,
) -> Result<LocalHostsPairCpaceResult, WireError>
where
    R: FnMut(PairClientOptions) -> F + Send,
    F: Future<Output = Result<PairClientOutcome, PairError>> + Send,
{
    let validated = validate_params(&params)?;
    let identity = registry.identity();
    // 测试缝直接使用候选地址，不依赖真实 Windows 出口探测。
    let classified: Vec<(SocketAddr, LinkKind)> = validated
        .addrs
        .iter()
        .copied()
        .map(|addr| (addr, LinkKind::Wired))
        .collect();
    for (addr, _kind) in classified.clone() {
        match runner(PairClientOptions {
            addr,
            bind: None,
            identity: identity.clone(),
            spki_prefix: validated.spki_prefix,
            code: validated.code.clone(),
            client_label: "Windows".into(),
            timeout: PAIR_TIMEOUT,
        })
        .await
        {
            Ok(outcome) => {
                let host = finish_pair(registry, validated, outcome, &classified).await?;
                return Ok(LocalHostsPairCpaceResult {
                    status: LocalPairCpaceStatus::Paired,
                    host: Some(host),
                    remaining_attempts: None,
                    code: None,
                    message: None,
                });
            }
            Err(error @ PairError::Rejected { .. }) => {
                return Ok(rejected_result(error).expect("rejected result"));
            }
            Err(PairError::PinnedKeyMismatch) => {
                return Err(WireError {
                    code: ErrorCode::PinnedKeyMismatch,
                    message: "paired server SPKI does not match the discovered prefix".into(),
                });
            }
            Err(_) => {}
        }
    }
    Err(WireError {
        code: ErrorCode::Timeout,
        message: "no candidate address completed CPace pairing".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ws_proto::wire::pair::PairListenAddrs;

    fn params() -> LocalHostsPairCpaceParams {
        LocalHostsPairCpaceParams {
            spki_prefix: "0123456789abcdef".into(),
            addrs: vec!["192.168.1.2:7443".into()],
            code: "abcd-efgh".into(),
            label: Some("Mac mini".into()),
            host_id: Some("mac-mini".into()),
        }
    }

    #[test]
    fn validates_pair_code_prefix_addresses_and_ids_without_echoing_code() {
        let validated = validate_params(&params()).unwrap();
        assert_eq!(
            validated.spki_prefix,
            [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef]
        );
        assert_eq!(validated.addrs.len(), 1);
        assert_eq!(validated.host_id.as_deref(), Some("mac-mini"));
        let mut bad = params();
        bad.code = "00000000".into();
        let error = validate_params(&bad).unwrap_err();
        assert!(!error.message.contains("00000000"));
        bad = params();
        bad.spki_prefix = "0123456789ABCDEF".into();
        assert_eq!(
            validate_params(&bad).unwrap_err().code,
            ErrorCode::InvalidParams
        );
        bad = params();
        bad.addrs = vec!["0.0.0.0:7443".into()];
        assert!(validate_params(&bad).is_err());
        bad = params();
        bad.host_id = Some("-bad".into());
        assert!(validate_params(&bad).is_err());
    }

    async fn registry(tag: &str) -> (std::path::PathBuf, Arc<HostRegistry>) {
        use crate::check::CheckOptions;
        use crate::paths::AgentPaths;
        use crate::registry::RegistryConfig;
        use ws_core::channel::{ChannelParams, ManualEnvironment};
        use ws_core::identity::Identity;

        let root = std::env::temp_dir().join(format!(
            "wsh-pair-{tag}-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = AgentPaths::from_root(&root);
        paths.ensure_dirs().unwrap();
        let registry = Arc::new(
            HostRegistry::load_and_start(RegistryConfig {
                paths,
                identity: Identity::generate().unwrap(),
                env: Arc::new(ManualEnvironment::new()),
                channel_params: ChannelParams::default(),
                capabilities: vec![],
                check_options: CheckOptions::default(),
                self_write_suppressor: None,
                notifications: None,
            })
            .await
            .unwrap(),
        );
        (root, registry)
    }

    fn successful_outcome() -> PairClientOutcome {
        let mut spki = [0x42; 32];
        spki[..8].copy_from_slice(&[0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef]);
        PairClientOutcome {
            server_spki: HostId::from_bytes(spki),
            finish: PairFinish {
                server_mac: [0; 32],
                os: PairOs::Macos,
                hostname: "Mac mini".into(),
                listen_addrs: PairListenAddrs::new(vec!["192.168.1.2:7443".into()]),
            },
        }
    }

    #[tokio::test]
    async fn transport_failure_falls_back_to_next_candidate() {
        let (root, registry) = registry("fallback").await;
        let mut params = params();
        params.addrs = vec!["192.168.1.2:7443".into(), "192.168.1.3:7443".into()];
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let runner_calls = calls.clone();
        let result = pair_cpace_with_runner(registry.clone(), params, move |opts| {
            runner_calls.lock().unwrap().push(opts.addr);
            async move {
                if opts.addr.port() == 7443 && opts.addr.ip().to_string() == "192.168.1.2" {
                    Err(PairError::Connect("connection refused".into()))
                } else {
                    Ok(successful_outcome())
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(result.status, LocalPairCpaceStatus::Paired);
        assert_eq!(calls.lock().unwrap().len(), 2);
        registry.shutdown().await;
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn pinned_mismatch_stops_without_trying_later_candidates() {
        let (root, registry) = registry("pinned-stop").await;
        let mut params = params();
        params.addrs = vec!["192.168.1.2:7443".into(), "192.168.1.3:7443".into()];
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let runner_calls = calls.clone();
        let error = pair_cpace_with_runner(registry.clone(), params, move |opts| {
            runner_calls.lock().unwrap().push(opts.addr);
            async { Err(PairError::PinnedKeyMismatch) }
        })
        .await
        .unwrap_err();
        assert_eq!(error.code, ErrorCode::PinnedKeyMismatch);
        assert_eq!(calls.lock().unwrap().len(), 1);
        registry.shutdown().await;
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn structured_rejection_stops_before_replaying_code_to_other_addresses() {
        use crate::check::CheckOptions;
        use crate::paths::AgentPaths;
        use crate::registry::RegistryConfig;
        use std::sync::Mutex as StdMutex;
        use ws_core::channel::{ChannelParams, ManualEnvironment};
        use ws_core::identity::Identity;

        let root = std::env::temp_dir().join(format!(
            "wsh-pair-reject-{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let paths = AgentPaths::from_root(&root);
        paths.ensure_dirs().unwrap();
        let registry = Arc::new(
            HostRegistry::load_and_start(RegistryConfig {
                paths,
                identity: Identity::generate().unwrap(),
                env: Arc::new(ManualEnvironment::new()),
                channel_params: ChannelParams::default(),
                capabilities: vec![],
                check_options: CheckOptions::default(),
                self_write_suppressor: None,
                notifications: None,
            })
            .await
            .unwrap(),
        );
        let mut params = params();
        params.addrs = vec![
            "192.168.1.2:7443".into(),
            "192.168.1.3:7443".into(),
            "192.168.1.4:7443".into(),
        ];
        let calls = Arc::new(StdMutex::new(Vec::new()));
        let runner_calls = calls.clone();
        let result = pair_cpace_with_runner(registry.clone(), params, move |opts| {
            runner_calls.lock().unwrap().push(opts.addr);
            async move {
                Err(PairError::Rejected {
                    code: ErrorCode::PinRejected,
                    message: "pair code rejected".into(),
                    remaining_attempts: Some(2),
                })
            }
        })
        .await
        .unwrap();
        assert_eq!(calls.lock().unwrap().len(), 1);
        assert_eq!(result.status, LocalPairCpaceStatus::Rejected);
        assert_eq!(result.remaining_attempts, Some(2));
        assert_eq!(result.code, Some(ErrorCode::PinRejected));
        registry.shutdown().await;
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn rejection_preserves_remaining_attempts_and_never_contains_code() {
        let result = rejected_result(PairError::Rejected {
            code: ErrorCode::PinRejected,
            message: "pair code rejected".into(),
            remaining_attempts: Some(2),
        })
        .unwrap();
        assert_eq!(result.status, LocalPairCpaceStatus::Rejected);
        assert_eq!(result.remaining_attempts, Some(2));
        assert_eq!(result.code, Some(ErrorCode::PinRejected));
        assert!(!result.message.unwrap().contains("ABCDEFGH"));
    }
}
