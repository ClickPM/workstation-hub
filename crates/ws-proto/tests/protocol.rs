use minicbor::{Decode, Encoder};
use std::io::Read;
use ws_proto::RawCbor;
use ws_proto::config::daemon::DaemonConfig;
use ws_proto::config::displays::DisplaysFile;
use ws_proto::config::hosts::HostsFile;
use ws_proto::config::policies::{Action, PoliciesFile, PolicyDelivery};
use ws_proto::error_code::ErrorCode;
use ws_proto::frame::{
    FrameError, MAX_CONTROL_FRAME_LEN, decode_payload, encode_frame, parse_frame_header, read_frame,
};
use ws_proto::local::*;
use ws_proto::version::{RevisionRange, negotiate};
use ws_proto::wire::event::*;
use ws_proto::wire::hello::*;
use ws_proto::wire::ids::*;
use ws_proto::wire::message::ControlMessage;
use ws_proto::wire::rpc::*;

fn cbor<T: minicbor::Encode<()>>(value: &T) -> Vec<u8> {
    let mut out = Vec::new();
    let mut e = Encoder::new(&mut out);
    value.encode(&mut e, &mut ()).unwrap();
    out
}

fn decode_cbor<'b, T: Decode<'b, ()>>(bytes: &'b [u8]) -> T {
    let mut d = minicbor::Decoder::new(bytes);
    T::decode(&mut d, &mut ()).unwrap()
}

fn empty_raw() -> RawCbor {
    RawCbor::from_bytes(vec![0xa0]).unwrap()
}

fn sample_display() -> DisplayInfo {
    DisplayInfo {
        edid_hash: EdidHash::from("xmi27a1-example"),
        uuid: "display-uuid".into(),
        connector: "HDMI-1".into(),
        hpd: true,
        ddc_capable: true,
        is_virtual: false,
    }
}

fn sample_clip_offer() -> ClipOffer {
    ClipOffer {
        offer_id: OfferId::from([9; 16]),
        origin: ClipboardOrigin::Windows,
        seq: 3,
        kind: ClipboardKind::Text,
        mimes: vec!["text/plain".into()],
        total_bytes: 12,
        entries: vec![],
        image: None,
    }
}

fn roundtrip_message(message: &ControlMessage) -> ControlMessage {
    let frame = encode_frame(message).unwrap();
    decode_payload(&frame[4..]).unwrap()
}

#[test]
fn unknown_keys_are_ignored() {
    let mut out = Vec::new();
    let mut e = Encoder::new(&mut out);
    e.map(5).unwrap();
    e.str("type").unwrap().str("client_hello").unwrap();
    e.str("api_revision").unwrap().u32(1).unwrap();
    e.str("api_min_revision").unwrap().u32(1).unwrap();
    e.str("capabilities").unwrap().array(0).unwrap();
    e.str("future_key")
        .unwrap()
        .map(1)
        .unwrap()
        .str("x")
        .unwrap()
        .u8(1)
        .unwrap();
    let msg: ControlMessage = decode_cbor(&out);
    assert!(matches!(msg, ControlMessage::ClientHello(_)));
}

#[test]
fn unknown_enum_value_maps_to_unknown() {
    assert_eq!(
        decode_cbor::<Capability>(&cbor(&"future capability")),
        Capability::Unknown
    );
    assert_eq!(
        decode_cbor::<ErrorCode>(&cbor(&"future_error")),
        ErrorCode::Unknown
    );
    assert_eq!(
        decode_cbor::<RpcMethod>(&cbor(&"future.method")),
        RpcMethod::Unknown
    );
    assert_eq!(
        decode_cbor::<LocalMethod>(&cbor(&"future.local")),
        LocalMethod::Unknown
    );

    let mut out = Vec::new();
    let mut e = Encoder::new(&mut out);
    e.map(1)
        .unwrap()
        .str("type")
        .unwrap()
        .str("future_type")
        .unwrap();
    assert_eq!(decode_cbor::<ControlMessage>(&out), ControlMessage::Unknown);
}

#[test]
fn missing_required_key_is_error() {
    let mut out = Vec::new();
    let mut e = Encoder::new(&mut out);
    e.map(2).unwrap();
    e.str("api_revision").unwrap().u32(1).unwrap();
    e.str("capabilities").unwrap().array(0).unwrap();
    let mut d = minicbor::Decoder::new(&out);
    let err = ClientHello::decode(&mut d, &mut ()).unwrap_err();
    assert!(err.to_string().contains("api_min_revision"), "{err}");
}

#[test]
fn duplicate_key_is_error() {
    let mut out = Vec::new();
    let mut e = Encoder::new(&mut out);
    e.map(4).unwrap();
    e.str("api_revision").unwrap().u32(1).unwrap();
    e.str("api_revision").unwrap().u32(1).unwrap();
    e.str("api_min_revision").unwrap().u32(1).unwrap();
    e.str("capabilities").unwrap().array(0).unwrap();
    let mut d = minicbor::Decoder::new(&out);
    let err = ClientHello::decode(&mut d, &mut ()).unwrap_err();
    assert!(
        err.to_string().contains("duplicate key api_revision"),
        "{err}"
    );
}

struct HeaderOnly;
impl Read for HeaderOnly {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.len() == 4 {
            let len = (MAX_CONTROL_FRAME_LEN + 1) as u32;
            buf.copy_from_slice(&len.to_be_bytes());
            Ok(4)
        } else {
            panic!("body must not be read");
        }
    }
}

#[test]
fn frame_over_limit_rejected_at_header() {
    let mut r = HeaderOnly;
    let err = read_frame(&mut r, MAX_CONTROL_FRAME_LEN).unwrap_err();
    assert!(matches!(err, FrameError::TooLarge { .. }));
}

#[test]
fn frame_at_limit_ok() {
    assert_eq!(
        parse_frame_header(
            (MAX_CONTROL_FRAME_LEN as u32).to_be_bytes(),
            MAX_CONTROL_FRAME_LEN
        )
        .unwrap(),
        MAX_CONTROL_FRAME_LEN
    );
    let mut bytes = (MAX_CONTROL_FRAME_LEN as u32).to_be_bytes().to_vec();
    bytes.extend(vec![0u8; MAX_CONTROL_FRAME_LEN]);
    let mut cursor = std::io::Cursor::new(bytes);
    assert_eq!(
        read_frame(&mut cursor, MAX_CONTROL_FRAME_LEN)
            .unwrap()
            .len(),
        MAX_CONTROL_FRAME_LEN
    );
}

struct Oversize;
impl minicbor::Encode<()> for Oversize {
    fn encode<W: minicbor::encode::Write>(
        &self,
        e: &mut Encoder<W>,
        _: &mut (),
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        e.map(1)?
            .str("data")?
            .bytes(&vec![0u8; MAX_CONTROL_FRAME_LEN])?;
        Ok(())
    }
}

#[test]
fn frame_encode_rejects_oversize() {
    assert!(matches!(
        encode_frame(&Oversize),
        Err(FrameError::TooLarge { .. })
    ));
}

fn push_cbor_text(out: &mut Vec<u8>, text: &str) {
    assert!(text.len() < 24);
    out.push(0x60 + text.len() as u8);
    out.extend_from_slice(text.as_bytes());
}

fn client_hello_payload_with_unknown_value(value: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut out = vec![0xa5];
    push_cbor_text(&mut out, "type");
    push_cbor_text(&mut out, "client_hello");
    push_cbor_text(&mut out, "api_revision");
    out.push(0x01);
    push_cbor_text(&mut out, "api_min_revision");
    out.push(0x01);
    push_cbor_text(&mut out, "capabilities");
    out.push(0x80);
    push_cbor_text(&mut out, "x");
    value(&mut out);
    out
}

#[test]
fn deeply_nested_payload_is_rejected() {
    let payload = client_hello_payload_with_unknown_value(|out| {
        out.extend(std::iter::repeat_n(0x81, 500_000));
        out.push(0x00);
    });
    assert!(payload.len() < MAX_CONTROL_FRAME_LEN);
    let mut frame = (payload.len() as u32).to_be_bytes().to_vec();
    frame.extend_from_slice(&payload);
    let mut cursor = std::io::Cursor::new(frame);
    let payload = read_frame(&mut cursor, MAX_CONTROL_FRAME_LEN).unwrap();
    let result = decode_payload::<ControlMessage>(&payload);
    assert!(result.is_err());
}

#[test]
fn nesting_at_limit_ok() {
    // 顶层 map 深度为 1；再放 31 层数组，最深容器正好为 32。
    let payload = client_hello_payload_with_unknown_value(|out| {
        out.extend(std::iter::repeat_n(0x81, 31));
        out.push(0x00);
    });
    let decoded: ControlMessage = decode_payload(&payload).unwrap();
    assert!(matches!(decoded, ControlMessage::ClientHello(_)));
}

#[test]
fn set_vcp_requires_expected_owner() {
    let mut out = Vec::new();
    let mut e = Encoder::new(&mut out);
    e.map(3).unwrap();
    e.str("edid_hash").unwrap().str("xmi27a1").unwrap();
    e.str("code").unwrap().u8(0x60).unwrap();
    e.str("value").unwrap().u16(16).unwrap();
    let mut d = minicbor::Decoder::new(&out);
    let err = SetVcpParams::decode(&mut d, &mut ()).unwrap_err();
    assert!(err.to_string().contains("expected_owner"), "{err}");
}

#[test]
fn control_state_snapshot_roundtrip() {
    let snapshot = ControlStateSnapshot {
        seq: 42,
        state: empty_raw(),
    };
    let decoded = roundtrip_message(&ControlMessage::StateSnapshot(snapshot.clone()));
    assert_eq!(decoded, ControlMessage::StateSnapshot(snapshot));
}

#[test]
fn hostile_array_length_does_not_preallocate() {
    let bytes = [0x9a, 0xff, 0xff, 0xff, 0xff];
    let mut d = minicbor::Decoder::new(&bytes);
    let result = Vec::<u8>::decode(&mut d, &mut ());
    assert!(result.is_err());
}

#[test]
fn version_incompatible_reports_upgrade_hint() {
    let local = RevisionRange {
        api_revision: 1,
        api_min_revision: 1,
    };
    let peer = RevisionRange {
        api_revision: 3,
        api_min_revision: 2,
    };
    let err = negotiate(local, peer).unwrap_err();
    let text = err.to_string();
    assert!(
        text.contains("[1, 1]") && text.contains("[2, 3]") && text.contains("本端过旧"),
        "{text}"
    );
    assert!(err.upgrade_hint().contains("本端过旧"));

    let err = negotiate(peer, local).unwrap_err();
    let text = err.to_string();
    assert!(
        text.contains("[2, 3]") && text.contains("[1, 1]") && text.contains("对端过旧"),
        "{text}"
    );
}

#[test]
fn version_negotiates_min_revision() {
    let local = RevisionRange {
        api_revision: 3,
        api_min_revision: 1,
    };
    let peer = RevisionRange {
        api_revision: 2,
        api_min_revision: 1,
    };
    assert_eq!(negotiate(local, peer).unwrap(), 2);
}

fn request_cases() -> Vec<Request> {
    let id = RequestId::from([1; 16]);
    let edid = EdidHash::from("xmi27a1-example");
    let empty = vec![
        RpcCall::HostInfo(HostInfoParams {}),
        RpcCall::HostPrivacyStatus(HostPrivacyStatusParams {}),
        RpcCall::HostNetworkInterfaces(HostNetworkInterfacesParams {}),
        RpcCall::SessionPing(SessionPingParams {}),
        RpcCall::DisplayList(DisplayListParams {}),
    ];
    let mut requests: Vec<Request> = empty
        .into_iter()
        .map(|call| Request {
            request_id: id,
            delivery: Delivery::AtLeastOnce,
            call,
        })
        .collect();
    requests.extend([
        Request {
            request_id: id,
            delivery: Delivery::AtLeastOnce,
            call: RpcCall::DisplayReadVcp(ReadVcpParams {
                edid_hash: edid.clone(),
                code: 0x60,
            }),
        },
        Request {
            request_id: id,
            delivery: Delivery::AtLeastOnce,
            call: RpcCall::DisplaySetVcp(SetVcpParams {
                edid_hash: edid,
                code: 0x60,
                value: 16,
                expected_owner: "master".into(),
            }),
        },
        Request {
            request_id: id,
            delivery: Delivery::AtLeastOnce,
            call: RpcCall::DisplayEnsureCaptureTarget(EnsureCaptureTargetParams {
                target: CaptureTarget::Physical,
            }),
        },
        Request {
            request_id: id,
            delivery: Delivery::AtLeastOnce,
            call: RpcCall::PolicyReportMasterState(ReportMasterStateParams {
                state: MasterState::Awake,
            }),
        },
        Request {
            request_id: id,
            delivery: Delivery::AtMostOnce,
            call: RpcCall::PolicyExecAction(ExecActionParams {
                action: PowerAction::CustomHook,
                hook_name: Some("pause".into()),
            }),
        },
        Request {
            request_id: id,
            delivery: Delivery::AtLeastOnce,
            call: RpcCall::SunshineStatus(SunshineStatusParams {}),
        },
        Request {
            request_id: id,
            delivery: Delivery::AtLeastOnce,
            call: RpcCall::SunshinePairBegin(PairBeginParams {
                pin: PairPin::new("1234"),
                client_name: "ws".into(),
                timeout_s: 10,
            }),
        },
        Request {
            request_id: id,
            delivery: Delivery::AtLeastOnce,
            call: RpcCall::SunshinePairCancel(PairCancelParams {
                pairing_id: PairingId::new("pairing"),
            }),
        },
        Request {
            request_id: id,
            delivery: Delivery::AtLeastOnce,
            call: RpcCall::SunshineEndSession(EndSessionParams {}),
        },
        Request {
            request_id: id,
            delivery: Delivery::AtLeastOnce,
            call: RpcCall::ClipboardOffer(sample_clip_offer()),
        },
        Request {
            request_id: id,
            delivery: Delivery::AtLeastOnce,
            call: RpcCall::ClipboardPull(ClipboardPullParams {
                offer_id: OfferId::from([9; 16]),
            }),
        },
    ]);
    requests
}

#[test]
fn rpc_roundtrip_all_methods() {
    let requests = request_cases();
    assert_eq!(requests.len(), 16);
    for request in requests {
        request.validate().unwrap();
        let decoded = roundtrip_message(&ControlMessage::Request(request.clone()));
        assert_eq!(decoded, ControlMessage::Request(request));
    }

    let response = Response {
        request_id: RequestId::from([1; 16]),
        method: RpcMethod::DisplayList,
        outcome: Ok(RpcResult::DisplayList(DisplayListResult {
            displays: vec![sample_display()],
        })),
    };
    let decoded = roundtrip_message(&ControlMessage::Response(response.clone()));
    assert_eq!(decoded, ControlMessage::Response(response));
}

#[test]
fn event_roundtrip_all_events() {
    let events = vec![
        EventBody::DisplayChanged(DisplayChanged {
            displays: vec![sample_display()],
        }),
        EventBody::OwnerChanged(OwnerChanged {
            edid_hash: EdidHash::from("xmi27a1-example"),
            owner: Some("master".into()),
        }),
        EventBody::HealthChanged(HealthChanged {
            status: HealthStatus::Healthy,
            message: None,
        }),
        EventBody::ClipOffer(sample_clip_offer()),
    ];
    for (seq, body) in events.into_iter().enumerate() {
        let event = Event {
            seq: seq as u64 + 1,
            body,
        };
        let decoded = roundtrip_message(&ControlMessage::Event(event.clone()));
        assert_eq!(decoded, ControlMessage::Event(event));
    }
}

#[test]
fn custom_hook_requires_at_most_once() {
    let request = Request {
        request_id: RequestId::from([1; 16]),
        delivery: Delivery::AtLeastOnce,
        call: RpcCall::PolicyExecAction(ExecActionParams {
            action: PowerAction::CustomHook,
            hook_name: Some("x".into()),
        }),
    };
    assert!(request.validate().is_err());

    let toml = r#"
[[rules]]
id = "r"
trigger = "master_session_locked"
actions = [{ type = "custom_hook", host = "h", name = "x", delivery = "at_least_once" }]
"#;
    assert!(PoliciesFile::from_toml_str(toml).is_err());
}

fn daemon_with_listen(listen: &str) -> String {
    format!("[network]\nlisten = [{listen}]\n")
}

#[test]
fn daemon_listen_rejects_unspecified_ipv4() {
    assert!(DaemonConfig::from_toml_str(&daemon_with_listen("\"0.0.0.0:7443\"")).is_err());
}

#[test]
fn daemon_listen_rejects_unspecified_ipv6() {
    assert!(DaemonConfig::from_toml_str(&daemon_with_listen("\"[::]:7443\"")).is_err());
}

#[test]
fn daemon_listen_rejects_mapped_unspecified() {
    assert!(DaemonConfig::from_toml_str(&daemon_with_listen("\"[::ffff:0.0.0.0]:7443\"")).is_err());
}

#[test]
fn daemon_enforce_values_are_mandatory() {
    let text = r#"
[network]
listen = ["127.0.0.1:7443"]
[sunshine]
enforce = { origin_web_ui_allowed = "pc", lan_encryption_mode = 1, wan_encryption_mode = 2 }
"#;
    assert!(DaemonConfig::from_toml_str(text).is_err());
}

fn valid_hosts_toml() -> String {
    let hex = "ab".repeat(32);
    format!(
        r#"
[[hosts]]
id = "mac"
label = "Mac"
os = "macos"
enabled = true
pinned_spki_sha256 = "{hex}"
ssh_bootstrap_target = "mac"
[[hosts.endpoints]]
id = "lan"
priority = 1
addr = "127.0.0.1:7443"
kind_hint = "wired"
[[hosts]]
id = "arch"
label = "Arch"
os = "linux"
enabled = true
pinned_spki_sha256 = "{hex}"
ssh_bootstrap_target = "arch"
[[hosts.endpoints]]
id = "tb"
priority = 1
addr = "127.0.0.2:7443"
kind_hint = "usb4_tb"
via_host = "mac"
"#
    )
}

#[test]
fn hosts_via_host_must_exist() {
    let bad = valid_hosts_toml().replace("via_host = \"mac\"", "via_host = \"missing\"");
    assert!(HostsFile::from_toml_str(&bad).is_err());
}

#[test]
fn hosts_ssh_target_rejects_leading_dash() {
    let bad = valid_hosts_toml().replace(
        "ssh_bootstrap_target = \"mac\"",
        "ssh_bootstrap_target = \"-bad\"",
    );
    assert!(HostsFile::from_toml_str(&bad).is_err());
}

#[test]
fn hosts_toml_roundtrip() {
    let hosts = HostsFile::from_toml_str(&valid_hosts_toml()).unwrap();
    let text = hosts.to_toml_string().unwrap();
    let reparsed = HostsFile::from_toml_str(&text).unwrap();
    assert_eq!(hosts, reparsed);
}

#[test]
fn config_rejects_unknown_fields() {
    let bad = valid_hosts_toml() + "\nunexpected = true\n";
    assert!(HostsFile::from_toml_str(&bad).is_err());
}

#[test]
fn local_method_catalog_complete() {
    let names = [
        "hosts.list",
        "hosts.put",
        "hosts.remove",
        "hosts.check",
        "hosts.bootstrap",
        "hosts.cancel_bootstrap",
        "channel.force",
        "display.list",
        "display.read_vcp",
        "display.set_vcp",
        "display.ensure_capture_target",
        "stream.pair",
        "stream.start",
        "stream.stop",
        "clipboard.pull",
        "clipboard.cancel",
        "clipboard.settings",
        "policy.list",
        "policy.reload",
        "trust.list",
        "trust.remove",
        "trust.pair_open",
        "state.subscribe",
    ];
    for name in names {
        let decoded: LocalMethod = decode_cbor(&cbor(&name));
        assert_ne!(decoded, LocalMethod::Unknown, "{name}");
    }
}

#[test]
fn local_messages_roundtrip() {
    let raw = empty_raw();
    let messages = vec![
        LocalMessage::LocalHello(LocalHello {
            api_revision: 1,
            client_kind: ClientKind::Ui,
            pid: 42,
        }),
        LocalMessage::Request(LocalRequest {
            request_id: RequestId::from([1; 16]),
            method: LocalMethod::HostsList,
            params: Some(raw.clone()),
        }),
        LocalMessage::Response(LocalResponse {
            request_id: RequestId::from([1; 16]),
            method: LocalMethod::HostsList,
            outcome: Ok(raw.clone()),
        }),
        LocalMessage::StateSnapshot(StateSnapshot {
            seq: 1,
            hosts: raw.clone(),
            channels: raw.clone(),
            displays: raw.clone(),
            transfers: raw.clone(),
            health: raw.clone(),
        }),
        LocalMessage::StateDelta(StateDelta {
            seq: 2,
            ops: vec![DeltaOp {
                topic: Topic::Hosts,
                op: DeltaOpKind::Upsert,
                key: "mac".into(),
                value: Some(raw.clone()),
            }],
        }),
        LocalMessage::ResyncRequired(ResyncRequired {}),
    ];
    for message in messages {
        let frame = encode_frame(&message).unwrap();
        let decoded: LocalMessage = decode_payload(&frame[4..]).unwrap();
        assert_eq!(decoded, message);
    }
}

fn spec_toml_blocks() -> Vec<String> {
    let spec = include_str!("../../../docs/architecture/02-protocol-and-ffi-spec.md");
    let mut blocks = Vec::new();
    let mut rest = spec;
    while let Some(start) = rest.find("```toml") {
        rest = &rest[start + 7..];
        let end = rest.find("```").expect("toml block end");
        blocks.push(rest[..end].trim().to_owned());
        rest = &rest[end + 3..];
    }
    blocks
}

fn spec_block(index: usize) -> String {
    // 02 用 “…” 作为 SPKI 占位符；测试中替换为固定合法 hex。
    spec_toml_blocks()[index].replace("\"…\"", &format!("\"{}\"", "ab".repeat(32)))
}

#[test]
fn spec_example_hosts_parses() {
    HostsFile::from_toml_str(&spec_block(0)).unwrap();
}

#[test]
fn spec_example_displays_parses() {
    DisplaysFile::from_toml_str(&spec_block(1)).unwrap();
}

#[test]
fn spec_example_policies_parses() {
    let policies = PoliciesFile::from_toml_str(&spec_block(2)).unwrap();
    assert!(
        policies
            .rules
            .iter()
            .flat_map(|r| &r.actions)
            .any(|a| matches!(
                a,
                Action::CustomHook {
                    delivery: PolicyDelivery::AtMostOnce,
                    ..
                }
            ))
    );
}

#[test]
fn spec_example_daemon_parses() {
    DaemonConfig::from_toml_str(&spec_block(3)).unwrap();
}
