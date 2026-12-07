use minicbor::{Decode, Encode, Encoder};
use std::io::Read;
use ws_proto::RawCbor;
use ws_proto::clipboard::{
    ClipboardTicket, MAX_IMAGE_BYTES, MAX_IMAGE_PIXELS, MAX_TEXT_BYTES, PNG_MIME, TEXT_MIME,
    validate_offer,
};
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
        edid_hash: Some(EdidHash::from("xmi27a1-example")),
        uuid: Some("display-uuid".into()),
        connector: Some("HDMI-1".into()),
        hpd: true,
        ddc_capable: true,
        is_virtual: false,
    }
}

/// 编码后的 CBOR 中精确匹配文本 key（长度前缀 + 字节）。
fn cbor_has_key(bytes: &[u8], key: &str) -> bool {
    let len = key.len();
    assert!(len < 256, "test keys are short");
    let mut needle = if len < 24 {
        vec![0x60u8 + len as u8]
    } else {
        vec![0x78u8, len as u8]
    };
    needle.extend_from_slice(key.as_bytes());
    bytes
        .windows(needle.len())
        .any(|window| window == needle.as_slice())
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
                switch_cooldown_s: None,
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
            call: RpcCall::SunshinePairCancel(PairCancelParams {}),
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
                offset: None,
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
fn hosts_stream_defaults_parse_roundtrip_and_validate() {
    let configured = valid_hosts_toml().replace(
        "[[hosts]]\nid = \"arch\"",
        "[hosts.stream]\nresolution = \"3840x2160\"\nfps = 60\nbitrate_kbps = 80000\nabsolute_mouse = false\n\n[[hosts]]\nid = \"arch\"",
    );
    let hosts = HostsFile::from_toml_str(&configured).unwrap();
    assert_eq!(
        hosts.hosts[0].stream.resolution.as_deref(),
        Some("3840x2160")
    );
    assert_eq!(hosts.hosts[0].stream.fps, Some(60));
    assert_eq!(hosts.hosts[0].stream.bitrate_kbps, Some(80_000));
    assert_eq!(hosts.hosts[0].stream.absolute_mouse, Some(false));
    assert_eq!(hosts.hosts[1].stream, Default::default());

    let serialized = hosts.to_toml_string().unwrap();
    assert!(serialized.contains("[hosts.stream]"));
    assert_eq!(HostsFile::from_toml_str(&serialized).unwrap(), hosts);

    for bad in [
        configured.replace("resolution = \"3840x2160\"", "resolution = \"4k\""),
        configured.replace("resolution = \"3840x2160\"", "resolution = \"0x2160\""),
        configured.replace("fps = 60", "fps = 0"),
        configured.replace("bitrate_kbps = 80000", "bitrate_kbps = 0"),
    ] {
        assert!(HostsFile::from_toml_str(&bad).is_err(), "{bad}");
    }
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
        "hosts.put_endpoints",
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
        "clipboard.status",
        "clipboard.pull",
        "clipboard.cancel",
        "clipboard.settings",
        "policy.list",
        "policy.reload",
        "trust.list",
        "trust.add_client",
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
            delivery: Delivery::AtLeastOnce,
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
            clipboard: None,
            policies: None,
            events: None,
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

#[test]
fn local_response_unknown_method_roundtrips() {
    let response = LocalResponse {
        request_id: RequestId::from([7; 16]),
        method: LocalMethod::Unknown,
        outcome: Err(ws_proto::wire::rpc::WireError {
            code: ws_proto::error_code::ErrorCode::UnknownMethod,
            message: "no such method".to_owned(),
        }),
    };
    let frame = encode_frame(&LocalMessage::Response(response.clone())).unwrap();
    let decoded: LocalMessage = decode_payload(&frame[4..]).unwrap();
    assert_eq!(decoded, LocalMessage::Response(response));
}

#[test]
fn spec_example_hosts_parses() {
    HostsFile::from_toml_str(include_str!("fixtures/hosts.toml")).unwrap();
}

#[test]
fn spec_example_displays_parses() {
    DisplaysFile::from_toml_str(include_str!("fixtures/displays.toml")).unwrap();
}

#[test]
fn spec_example_policies_parses() {
    let policies = PoliciesFile::from_toml_str(include_str!("fixtures/policies.toml")).unwrap();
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
    let daemon = DaemonConfig::from_toml_str(include_str!("fixtures/daemon.toml")).unwrap();
    assert_eq!(
        daemon.display.virtual_display.as_ref().map(|v| v.hidpi),
        Some(true)
    );
}

#[test]
fn spec_example_trust_parses() {
    ws_proto::config::trust::TrustFile::from_toml_str(include_str!("fixtures/trust.toml")).unwrap();
}

#[test]
fn host_info_result_roundtrip() {
    let result = HostInfoResult {
        os: "macos".into(),
        os_version: "15.1".into(),
        arch: "aarch64".into(),
        hostname: "studio".into(),
        sunshine: Some(SunshineStatus {
            running: true,
            sessions: 0,
            version: None,
            encoder: None,
            capture_backend: None,
        }),
    };
    let decoded: HostInfoResult = decode_cbor(&cbor(&result));
    assert_eq!(decoded, result);
    // 缺 os 必须解码失败。
    let mut partial = Vec::new();
    let mut e = Encoder::new(&mut partial);
    e.map(3).unwrap();
    for (k, v) in [
        ("os_version", "15.1"),
        ("arch", "aarch64"),
        ("hostname", "studio"),
    ] {
        e.str(k).unwrap();
        e.str(v).unwrap();
    }
    let mut d = minicbor::Decoder::new(&partial);
    assert!(HostInfoResult::decode(&mut d, &mut ()).is_err());
}

#[test]
fn host_privacy_status_roundtrip() {
    let result = HostPrivacyStatusResult {
        mac: Some(MacPrivacyStatus {
            sunshine_screen_recording: Some(PermissionStatus::Granted),
            sunshine_accessibility: Some(PermissionStatus::Denied),
            sunshine_system_audio: Some(PermissionStatus::NotDetermined),
            clipboard_access_policy: Some("always_allow".into()),
        }),
        linux: Some(LinuxPrivacyStatus {
            i2c_permission: Some(true),
            gsd_power_suspend_user: Some(false),
            gsd_power_suspend_gdm: Some(true),
            gdm_autologin_enabled: Some(false),
            sunshine_setcap: Some(true),
        }),
        allow_remote_display_sleep: Some(false),
    };
    let bytes = cbor(&result);
    let decoded: HostPrivacyStatusResult = decode_cbor(&bytes);
    assert_eq!(decoded, result);
    assert!(cbor_has_key(&bytes, "mac"));
    assert!(cbor_has_key(&bytes, "linux"));
    assert!(cbor_has_key(&bytes, "allow_remote_display_sleep"));
    assert!(cbor_has_key(&bytes, "gsd_power_suspend_user"));
    assert!(cbor_has_key(&bytes, "gsd_power_suspend_gdm"));
    assert!(!cbor_has_key(&bytes, "gsd_power_suspend_enabled"));
    // OnUse 也走一遍；未知文本映射 Unknown。
    let mac2 = MacPrivacyStatus {
        sunshine_screen_recording: Some(PermissionStatus::OnUse),
        sunshine_accessibility: None,
        sunshine_system_audio: None,
        clipboard_access_policy: None,
    };
    assert_eq!(decode_cbor::<MacPrivacyStatus>(&cbor(&mac2)), mac2);
    let decoded: PermissionStatus = decode_cbor(&cbor(&"restricted"));
    assert_eq!(decoded, PermissionStatus::Unknown);
}

#[test]
fn network_interfaces_kind_roundtrip() {
    for kind in [
        InterfaceKind::Bridge,
        InterfaceKind::Wired,
        InterfaceKind::Wifi,
        InterfaceKind::UsbEthernet,
        InterfaceKind::Thunderbolt,
        InterfaceKind::Virtual,
        InterfaceKind::Other,
    ] {
        let info = NetworkInterfaceInfo {
            name: "en0".into(),
            kind,
            addrs: vec!["10.0.0.2/24".into()],
            bridge_members: vec![],
            listening: Some(true),
        };
        let bytes = cbor(&info);
        let decoded: NetworkInterfaceInfo = decode_cbor(&bytes);
        assert_eq!(decoded, info);
        assert!(cbor_has_key(&bytes, "addrs"));
    }
    let decoded: InterfaceKind = decode_cbor(&cbor(&"loopback"));
    assert_eq!(decoded, InterfaceKind::Unknown);
}

#[test]
fn display_info_optional_fields_roundtrip() {
    let full = sample_display();
    assert_eq!(decode_cbor::<DisplayInfo>(&cbor(&full)), full);
    let bare = DisplayInfo {
        edid_hash: None,
        uuid: None,
        connector: None,
        hpd: false,
        ddc_capable: false,
        is_virtual: true,
    };
    assert_eq!(decode_cbor::<DisplayInfo>(&cbor(&bare)), bare);
}

#[test]
fn display_info_without_optional_fields_decodes() {
    let mut bytes = Vec::new();
    let mut e = Encoder::new(&mut bytes);
    e.map(3).unwrap();
    e.str("hpd").unwrap();
    e.bool(true).unwrap();
    e.str("ddc_capable").unwrap();
    e.bool(true).unwrap();
    e.str("is_virtual").unwrap();
    e.bool(false).unwrap();
    let decoded: DisplayInfo = decode_cbor(&bytes);
    assert_eq!(decoded.edid_hash, None);
    assert_eq!(decoded.uuid, None);
    assert_eq!(decoded.connector, None);
    assert!(decoded.hpd);
    // 包进 DisplayChanged 事件走 roundtrip。
    let event = Event {
        seq: 7,
        body: EventBody::DisplayChanged(DisplayChanged {
            displays: vec![decoded],
        }),
    };
    let decoded_msg = roundtrip_message(&ControlMessage::Event(event.clone()));
    assert_eq!(decoded_msg, ControlMessage::Event(event));
}

#[test]
fn set_vcp_switch_cooldown_roundtrip() {
    let params = SetVcpParams {
        edid_hash: EdidHash::from("xmi27a1-example"),
        code: 0x60,
        value: 16,
        expected_owner: "ab".repeat(32),
        switch_cooldown_s: Some(9),
    };
    let bytes = cbor(&params);
    let decoded: SetVcpParams = decode_cbor(&bytes);
    assert_eq!(decoded, params);
    assert_eq!(decoded.effective_switch_cooldown_s(), 9);
    assert!(cbor_has_key(&bytes, "switch_cooldown_s"));
}

#[test]
fn set_vcp_without_cooldown_decodes_default() {
    let params = SetVcpParams {
        edid_hash: EdidHash::from("xmi27a1-example"),
        code: 0x60,
        value: 16,
        expected_owner: "ab".repeat(32),
        switch_cooldown_s: None,
    };
    let bytes = cbor(&params);
    assert!(!cbor_has_key(&bytes, "switch_cooldown_s"));
    let decoded: SetVcpParams = decode_cbor(&bytes);
    assert_eq!(decoded.switch_cooldown_s, None);
    assert_eq!(decoded.effective_switch_cooldown_s(), 4);
}

#[test]
fn sunshine_status_optional_fields() {
    for backend in [
        CaptureBackend::NvFbc,
        CaptureBackend::Wlr,
        CaptureBackend::X11,
        CaptureBackend::Kms,
        CaptureBackend::Sck,
        CaptureBackend::AvFoundation,
    ] {
        let status = SunshineStatus {
            running: true,
            sessions: 2,
            version: Some("0.24.0".into()),
            encoder: Some("h264, hevc".into()),
            capture_backend: Some(backend),
        };
        assert_eq!(decode_cbor::<SunshineStatus>(&cbor(&status)), status);
    }
    // 旧形态：只有 running + sessions。
    let mut bytes = Vec::new();
    let mut e = Encoder::new(&mut bytes);
    e.map(2).unwrap();
    e.str("running").unwrap();
    e.bool(true).unwrap();
    e.str("sessions").unwrap();
    e.u32(1).unwrap();
    let decoded: SunshineStatus = decode_cbor(&bytes);
    assert!(decoded.running);
    assert_eq!(decoded.sessions, 1);
    assert_eq!(decoded.version, None);
    assert_eq!(decoded.encoder, None);
    assert_eq!(decoded.capture_backend, None);
}

#[test]
fn pair_cancel_has_empty_params() {
    let bytes = cbor(&PairCancelParams {});
    assert_eq!(bytes, vec![0xa0], "params must encode as empty map");
    // 旧形态带 pairing_id：未知 key 忽略。
    let mut legacy = Vec::new();
    let mut e = Encoder::new(&mut legacy);
    e.map(1).unwrap();
    e.str("pairing_id").unwrap();
    e.str("x").unwrap();
    let decoded: PairCancelParams = decode_cbor(&legacy);
    assert_eq!(decoded, PairCancelParams {});
}

#[test]
fn error_codes_pair_cancelled_busy_roundtrip() {
    for code in [ErrorCode::PairCancelled, ErrorCode::PairBusy] {
        assert_eq!(decode_cbor::<ErrorCode>(&cbor(&code)), code);
    }
}

#[test]
fn clipboard_offer_empty_result_remains_compatible() {
    let empty = ClipboardOfferResult {
        ticket: None,
        expires_in_s: None,
        offset: None,
    };
    assert_eq!(cbor(&empty), vec![0xa0]);
    assert_eq!(decode_cbor::<ClipboardOfferResult>(&[0xa0]), empty);
}

#[test]
fn clipboard_pull_result_uses_expires_in_s() {
    let result = ClipboardPullResult {
        ticket: ClipboardTicket::from_bytes([7; 32]),
        expires_in_s: 30,
    };
    let bytes = cbor(&result);
    assert!(cbor_has_key(&bytes, "expires_in_s"));
    assert_eq!(decode_cbor::<ClipboardPullResult>(&bytes), result);
}

#[test]
fn daemon_virtual_hidpi_defaults_true() {
    let input = daemon_with_listen("\"127.0.0.1:7443\"")
        + "\n[display]\nvirtual = { width = 2880, height = 1800, hz = 120 }\n";
    let cfg = DaemonConfig::from_toml_str(&input).unwrap();
    assert_eq!(
        cfg.display.virtual_display.as_ref().map(|v| v.hidpi),
        Some(true)
    );
}

#[test]
fn daemon_virtual_hidpi_requires_even_size() {
    let odd = daemon_with_listen("\"127.0.0.1:7443\"")
        + "\n[display]\nvirtual = { width = 2881, height = 1800, hz = 120 }\n";
    assert!(DaemonConfig::from_toml_str(&odd).is_err());
    let odd_no_hidpi = daemon_with_listen("\"127.0.0.1:7443\"")
        + "\n[display]\nvirtual = { width = 2881, height = 1800, hz = 120, hidpi = false }\n";
    assert!(DaemonConfig::from_toml_str(&odd_no_hidpi).is_ok());
}

#[test]
fn displays_switch_cooldown_defaults_to_4() {
    let input = "[[monitors]]\nid = \"m\"\nlabel = \"x\"\nmode = \"master_attached\"\nedid_hash = \"x\"\n[[monitors.inputs]]\nhost_id = \"h\"\nport_label = \"hdmi1\"\nvcp_code = 96\nvcp_value = 15\nvcp_readback = \"active_only\"\nhpd_on_switch_away = \"kept\"\n";
    let file = DisplaysFile::from_toml_str(input).unwrap();
    assert_eq!(file.monitors[0].switch_cooldown_s, 4);
}

fn spki_hex() -> String {
    "ab".repeat(32)
}

fn valid_trust_toml() -> String {
    format!(
        "[[clients]]\nspki_sha256 = \"{}\"\nlabel = \"ROG\"\nadded_at = 2026-12-01T12:00:00Z\n",
        spki_hex()
    )
}

#[test]
fn trust_toml_roundtrip() {
    use ws_proto::config::trust::TrustFile;
    let file = TrustFile::from_toml_str(&valid_trust_toml()).unwrap();
    let written = file.to_toml_string().unwrap();
    let reread = TrustFile::from_toml_str(&written).unwrap();
    assert_eq!(file, reread);
}

#[test]
fn trust_toml_empty_is_empty() {
    use ws_proto::config::trust::TrustFile;
    let file = TrustFile::from_toml_str("").unwrap();
    assert!(file.clients.is_empty());
}

#[test]
fn trust_toml_rejects_unknown_fields() {
    use ws_proto::config::trust::TrustFile;
    assert!(TrustFile::from_toml_str("bogus = 1\n").is_err());
    let inner = valid_trust_toml().replace("label = \"ROG\"", "label = \"ROG\"\nextra = 1");
    assert!(TrustFile::from_toml_str(&inner).is_err());
}

#[test]
fn trust_toml_rejects_bad_spki() {
    use ws_proto::config::trust::TrustFile;
    let upper = valid_trust_toml().replace(&spki_hex(), &"AB".repeat(32));
    assert!(TrustFile::from_toml_str(&upper).is_err());
    let short = valid_trust_toml().replace(&spki_hex(), &format!("{}a", "ab".repeat(31)));
    assert!(TrustFile::from_toml_str(&short).is_err());
}

#[test]
fn trust_toml_rejects_duplicate_spki() {
    use ws_proto::config::trust::TrustFile;
    let input = valid_trust_toml() + &valid_trust_toml();
    assert!(TrustFile::from_toml_str(&input).is_err());
}

#[test]
fn trust_toml_requires_offset_datetime() {
    use ws_proto::config::trust::TrustFile;
    let no_offset = valid_trust_toml().replace("2026-12-01T12:00:00Z", "2026-12-01T12:00:00");
    assert!(TrustFile::from_toml_str(&no_offset).is_err());
    let date_only = valid_trust_toml().replace("2026-12-01T12:00:00Z", "2026-12-01");
    assert!(TrustFile::from_toml_str(&date_only).is_err());
}

#[test]
fn request_peek_head_extracts_envelope() {
    use ws_proto::wire::rpc::{HostInfoParams, Request, RpcMethod};
    // 正例：完整请求信封。
    let req = Request {
        request_id: RequestId::from([7u8; 16]),
        delivery: Delivery::AtLeastOnce,
        call: RpcCall::HostInfo(HostInfoParams {}),
    };
    let frame = encode_frame(&ControlMessage::Request(req)).unwrap();
    let payload = &frame[4..];
    let (id, method) = Request::peek_head(payload).expect("head");
    assert_eq!(id.as_bytes(), &[7u8; 16]);
    assert_eq!(method, RpcMethod::HostInfo);
    // type 不是 request：None。
    let hello = ControlMessage::ServerHello(ws_proto::wire::hello::ServerHello {
        api_revision: 1,
        api_min_revision: 1,
        capabilities: vec![],
        instance_id: ws_proto::wire::ids::InstanceId::from([0u8; 16]),
        session_id: ws_proto::wire::ids::SessionId::from([0u8; 16]),
        resume_result: ws_proto::wire::hello::ResumeResult::SnapshotRequired,
    });
    let frame = encode_frame(&hello).unwrap();
    assert!(Request::peek_head(&frame[4..]).is_none());
    // 未知方法：None。
    let req = Request {
        request_id: RequestId::from([7u8; 16]),
        delivery: Delivery::AtLeastOnce,
        call: RpcCall::Unknown {
            method: "no.such".into(),
            params: None,
        },
    };
    let frame = encode_frame(&ControlMessage::Request(req)).unwrap();
    assert!(Request::peek_head(&frame[4..]).is_none());
}

fn daemon_admin_url(url: &str) -> String {
    daemon_with_listen("\"127.0.0.1:7443\"")
        + &format!("\n[sunshine]\nmanage = true\nadmin_url = \"{url}\"\n")
}

#[test]
fn admin_url_rejects_userinfo_and_bad_host() {
    for url in [
        "https://127.0.0.1:47990@evil.example/",
        "https://user@127.0.0.1:47990",
        "https://127.0.0.1:",
        "https://127.0.0.1:abc",
        "https://[::1]x:1",
        "https://[::1]:47990",
        "https://127.0.0.1",
        "https://127.0.0.1:47990/x",
    ] {
        assert!(
            DaemonConfig::from_toml_str(&daemon_admin_url(url)).is_err(),
            "{url} must be rejected when manage = true"
        );
    }
}

#[test]
fn admin_url_accepts_fixed_endpoint_and_skips_when_unmanaged() {
    for url in ["https://127.0.0.1:47990", "https://127.0.0.1:47990/"] {
        assert!(
            DaemonConfig::from_toml_str(&daemon_admin_url(url)).is_ok(),
            "{url} must be accepted"
        );
    }
    let unmanaged = daemon_with_listen("\"127.0.0.1:7443\"")
        + "\n[sunshine]\nmanage = false\nadmin_url = \"https://[::1]:47990\"\n";
    assert!(
        DaemonConfig::from_toml_str(&unmanaged).is_ok(),
        "manage = false must not validate admin_url"
    );
}

#[test]
fn policies_action_rejects_unknown_fields() {
    let input = r#"
[[rules]]
id = "r1"
trigger = "master_usb_arrived"
actions = [
  { type = "display_sleep", host = "abc", hots = "typo" },
]
"#;
    assert!(PoliciesFile::from_toml_str(input).is_err());
}

#[test]
fn local_request_preserves_delivery() {
    // 手工编码带 delivery = at_most_once 的本地请求信封。
    let mut buf = Vec::new();
    let mut e = Encoder::new(&mut buf);
    e.map(4).unwrap();
    e.str("type").unwrap().str("request").unwrap();
    e.str("request_id").unwrap().bytes(&[3u8; 16]).unwrap();
    e.str("delivery").unwrap().str("at_most_once").unwrap();
    e.str("method").unwrap().str("hosts.list").unwrap();
    let msg: LocalMessage = decode_cbor(&buf);
    let LocalMessage::Request(req) = msg else {
        panic!("expected request");
    };
    // 重新编码后 delivery 必须保留（修复前被当作未知键丢弃）。
    let mut out = Vec::new();
    let mut e2 = Encoder::new(&mut out);
    req.encode(&mut e2, &mut ()).unwrap();
    let needle: &[u8] = b"at_most_once";
    assert!(
        out.windows(needle.len()).any(|w| w == needle),
        "delivery must survive the roundtrip"
    );
}

#[test]
fn encode_frame_rejects_illformed_raw_cbor() {
    let indefinite = RawCbor::from_bytes(vec![0xbf, 0xff]).unwrap();
    let snap = ControlMessage::StateSnapshot(ControlStateSnapshot {
        seq: 1,
        state: indefinite,
    });
    assert!(encode_frame(&snap).is_err());
    // 约 40 层定长嵌套数组，超过 32 层上限。
    let mut deep = vec![0x81; 40];
    deep.push(0xf6);
    let deep = RawCbor::from_bytes(deep).unwrap();
    let snap = ControlMessage::StateSnapshot(ControlStateSnapshot {
        seq: 1,
        state: deep,
    });
    assert!(encode_frame(&snap).is_err());
}

#[test]
fn peek_head_rejects_invalid_envelope() {
    use ws_proto::wire::rpc::{Request, RpcMethod};
    // 手工构造信封 CBOR（map 键值对逐个编码）。
    fn envelope(entries: &[(&str, EnvelopeVal)]) -> Vec<u8> {
        let mut buf = Vec::new();
        let mut e = Encoder::new(&mut buf);
        e.map(entries.len() as u64).unwrap();
        for (k, v) in entries {
            e.str(k).unwrap();
            match v {
                EnvelopeVal::Str(s) => {
                    e.str(s).unwrap();
                }
                EnvelopeVal::Bytes(b) => {
                    e.bytes(b).unwrap();
                }
                EnvelopeVal::Int(i) => {
                    e.u64(*i).unwrap();
                }
                EnvelopeVal::EmptyMap => {
                    e.map(0).unwrap();
                }
            }
        }
        buf
    }
    #[derive(Clone)]
    enum EnvelopeVal<'a> {
        Str(&'a str),
        Bytes(&'a [u8]),
        Int(u64),
        EmptyMap,
    }
    let id = [9u8; 16];
    let base: Vec<(&str, EnvelopeVal)> = vec![
        ("type", EnvelopeVal::Str("request")),
        ("request_id", EnvelopeVal::Bytes(&id)),
        ("delivery", EnvelopeVal::Str("at_least_once")),
        ("method", EnvelopeVal::Str("display.set_vcp")),
        ("params", EnvelopeVal::EmptyMap),
    ];
    // (a) 有效信封 + 无效 params：peek 只看信封 → Some。
    let payload = envelope(&base);
    let got = Request::peek_head(&payload);
    assert_eq!(got.map(|(_, m)| m), Some(RpcMethod::DisplaySetVcp));
    // (b) delivery 为整数：信封不合法 → None。
    let mut bad = base.clone();
    bad[2] = ("delivery", EnvelopeVal::Int(5));
    assert!(Request::peek_head(&envelope(&bad)).is_none());
    // (c) 重复 request_id → None。
    let mut dup = base.clone();
    dup.push(("request_id", EnvelopeVal::Bytes(&id)));
    assert!(Request::peek_head(&envelope(&dup)).is_none());
    // (d) 重复 method → None。
    let mut dup = base.clone();
    dup.push(("method", EnvelopeVal::Str("host.info")));
    assert!(Request::peek_head(&envelope(&dup)).is_none());
    // (e) 重复 type → None。
    let mut dup = base.clone();
    dup.push(("type", EnvelopeVal::Str("request")));
    assert!(Request::peek_head(&envelope(&dup)).is_none());
}

#[test]
fn admin_url_rejects_bracketed_ipv4() {
    use ws_proto::config::daemon::DaemonConfig;
    // 仅接受固定端点 https://127.0.0.1:47990（末尾 / 可选）；括号 IPv4 与 IPv6 均拒绝。
    assert!(DaemonConfig::from_toml_str(&daemon_admin_url("https://[127.0.0.1]:47990")).is_err());
    assert!(DaemonConfig::from_toml_str(&daemon_admin_url("https://[::1]:47990")).is_err());
    assert!(DaemonConfig::from_toml_str(&daemon_admin_url("https://127.0.0.1:47990")).is_ok());
}

#[test]
fn link_kind_accepts_other() {
    let toml = valid_hosts_toml().replace("kind_hint = \"wired\"", "kind_hint = \"other\"");
    let hosts = HostsFile::from_toml_str(&toml).unwrap();
    assert!(
        hosts
            .to_toml_string()
            .unwrap()
            .contains("kind_hint = \"other\"")
    );
}

#[test]
fn request_envelope_rejects_duplicate_unknown_keys() {
    use ws_proto::frame::decode_payload;
    use ws_proto::wire::message::ControlMessage;
    use ws_proto::wire::rpc::{Request, RpcMethod};

    // 手工 CBOR：map 信封 + 可控未知键个数。
    // params 恒为空表：对 display.set_vcp 而言类型化非法、信封合法。
    fn envelope(host_info: bool, x_count: usize) -> Vec<u8> {
        let entries = 5 + x_count;
        let mut buf = Vec::new();
        let mut e = Encoder::new(&mut buf);
        e.map(entries as u64).unwrap();
        e.str("type").unwrap().str("request").unwrap();
        e.str("request_id").unwrap().bytes(&[9u8; 16]).unwrap();
        e.str("delivery").unwrap().str("at_least_once").unwrap();
        let method = if host_info {
            "host.info"
        } else {
            "display.set_vcp"
        };
        e.str("method").unwrap().str(method).unwrap();
        e.str("params").unwrap();
        e.map(0).unwrap();
        for _ in 0..x_count {
            e.str("x").unwrap().u64(1).unwrap();
        }
        buf
    }
    // (a) 有效 host.info + 一个未知键 → 解码成功。
    let ok = decode_payload::<ControlMessage>(&envelope(true, 1));
    assert!(
        matches!(ok, Ok(ControlMessage::Request(_))),
        "single unknown key must be skipped: {ok:?}"
    );
    // (b) 同一未知键两次 → Err。
    let dup = decode_payload::<ControlMessage>(&envelope(true, 2));
    assert!(
        dup.is_err(),
        "duplicate unknown key must be rejected: {dup:?}"
    );
    // (c) display.set_vcp 空 params（类型化非法、信封合法）+ 未知键两次 → peek_head None。
    assert!(Request::peek_head(&envelope(false, 2)).is_none());
    // (d) 对照：未知键一次 → Some(DisplaySetVcp)。
    assert_eq!(
        Request::peek_head(&envelope(false, 1)).map(|(_, m)| m),
        Some(RpcMethod::DisplaySetVcp)
    );
}

fn request_envelope_with_top_level_keys(host_info: bool, total_keys: usize) -> Vec<u8> {
    assert!(total_keys >= 5, "standard request envelope has 5 keys");
    let extra = total_keys - 5;
    let mut buf = Vec::new();
    let mut e = Encoder::new(&mut buf);
    e.map(total_keys as u64).unwrap();
    e.str("type").unwrap().str("request").unwrap();
    e.str("request_id").unwrap().bytes(&[9u8; 16]).unwrap();
    e.str("delivery").unwrap().str("at_least_once").unwrap();
    let method = if host_info {
        "host.info"
    } else {
        "display.set_vcp"
    };
    e.str("method").unwrap().str(method).unwrap();
    e.str("params").unwrap();
    e.map(0).unwrap();
    for i in 0..extra {
        let key = format!("k{i:02}");
        e.str(&key).unwrap().u64(i as u64).unwrap();
    }
    buf
}

#[test]
fn request_envelope_decode_rejects_more_than_32_top_level_keys() {
    let over_valid = request_envelope_with_top_level_keys(true, 33);
    let err = decode_payload::<ControlMessage>(&over_valid).unwrap_err();
    assert!(
        err.to_string().contains("32"),
        "expected top-level key limit error, got: {err}"
    );

    // 仅含 map(1_000_000) 头部、无正文：直接调用 Request::decode 必须在读键 / 分配前即拒绝。
    let huge_header = [0xba, 0x00, 0x0f, 0x42, 0x40];
    let mut d = minicbor::Decoder::new(&huge_header);
    let err = Request::decode(&mut d, &mut ()).unwrap_err();
    assert!(
        err.to_string().contains("32"),
        "huge map header must fail on key count limit before reading body, got: {err}"
    );
}

#[test]
fn request_envelope_peek_head_rejects_more_than_32_top_level_keys() {
    let over_valid = request_envelope_with_top_level_keys(true, 33);
    assert!(
        Request::peek_head(&over_valid).is_none(),
        "peek_head must reject request envelope with 33 top-level keys"
    );

    // 即使 params 非法，信封超限也必须由 peek_head 拒绝（关闭连接，而非回 invalid_params）。
    let over_bad_params = request_envelope_with_top_level_keys(false, 33);
    assert!(
        Request::peek_head(&over_bad_params).is_none(),
        "peek_head must reject 33-key envelope even when params are invalid"
    );
}

#[test]
fn request_envelope_accepts_exactly_32_top_level_keys() {
    assert_eq!(MAX_REQUEST_ENVELOPE_KEYS, 32);
    let exact_valid =
        request_envelope_with_top_level_keys(true, MAX_REQUEST_ENVELOPE_KEYS as usize);
    let decoded =
        decode_payload::<ControlMessage>(&exact_valid).expect("32 top-level keys must be accepted");
    assert!(matches!(decoded, ControlMessage::Request(_)));
    assert_eq!(
        Request::peek_head(&exact_valid).map(|(_, m)| m),
        Some(RpcMethod::HostInfo)
    );

    let exact_bad_params =
        request_envelope_with_top_level_keys(false, MAX_REQUEST_ENVELOPE_KEYS as usize);
    assert!(decode_payload::<ControlMessage>(&exact_bad_params).is_err());
    assert_eq!(
        Request::peek_head(&exact_bad_params).map(|(_, m)| m),
        Some(RpcMethod::DisplaySetVcp)
    );
}

#[test]
fn response_encode_rejects_result_method_mismatch() {
    use ws_proto::frame::encode_frame;
    use ws_proto::wire::message::ControlMessage;
    use ws_proto::wire::rpc::{
        HostInfoResult, Response, RpcMethod, RpcResult, SessionPingResult, WireError,
    };

    fn resp(method: RpcMethod, outcome: Result<RpcResult, WireError>) -> ControlMessage {
        ControlMessage::Response(Response {
            request_id: ws_proto::wire::ids::RequestId::from([7u8; 16]),
            method,
            outcome,
        })
    }
    let ping = || RpcResult::SessionPing(SessionPingResult {});
    let host_info = || {
        RpcResult::HostInfo(HostInfoResult {
            os: "macos".into(),
            os_version: "26".into(),
            arch: "aarch64".into(),
            hostname: "h".into(),
            sunshine: None,
        })
    };
    // 不匹配：Err。
    assert!(encode_frame(&resp(RpcMethod::HostInfo, Ok(ping()))).is_err());
    assert!(
        encode_frame(&resp(
            RpcMethod::HostInfo,
            Ok(RpcResult::Unknown { result: None })
        ))
        .is_err()
    );
    // 匹配：Ok。
    assert!(encode_frame(&resp(RpcMethod::HostInfo, Ok(host_info()))).is_ok());
    assert!(encode_frame(&resp(RpcMethod::SessionPing, Ok(ping()))).is_ok());
    assert!(
        encode_frame(&resp(
            RpcMethod::Unknown,
            Ok(RpcResult::Unknown { result: None })
        ))
        .is_ok()
    );
    assert!(
        encode_frame(&resp(
            RpcMethod::HostInfo,
            Err(WireError {
                code: ws_proto::error_code::ErrorCode::Internal,
                message: "m".into(),
            })
        ))
        .is_ok()
    );
}

#[test]
fn local_r3_payloads_and_snapshots_roundtrip() {
    fn rt<T>(value: &T)
    where
        T: Encode<()> + for<'b> Decode<'b, ()> + PartialEq + std::fmt::Debug,
    {
        let raw = encode_raw(value).expect("encode_raw");
        let decoded: T = decode_raw(&raw).expect("decode_raw");
        assert_eq!(&decoded, value);
    }

    let ep_spec = LocalEndpointSpec {
        id: "tb".into(),
        priority: 1,
        addr: "10.0.0.2:7443".into(),
        kind_hint: LocalLinkKind::Usb4Tb,
        via_host: None,
        bind_local_ip: Some("10.0.0.1".into()),
    };
    let ep_sum = LocalEndpointSummary {
        id: "tb".into(),
        priority: 1,
        addr: "10.0.0.2:7443".into(),
        kind_hint: LocalLinkKind::Usb4Tb,
        runtime_kind: Some(LocalLinkKind::Usb4Tb),
        egress_interface: Some("以太网 4".into()),
        via_host: None,
        bind_local_ip: Some("10.0.0.1".into()),
        role: Some(LocalEndpointRole::Active),
        rtt_ms: Some(1),
    };
    let host_sum = LocalHostSummary {
        id: "mac-mini-m4".into(),
        label: "Mac mini M4".into(),
        os: LocalOs::Macos,
        enabled: true,
        pinned_spki_sha256: "ab".repeat(32),
        ssh_bootstrap_target: "mac".into(),
        state: LocalChannelState::Active,
        endpoints: vec![ep_sum],
        active_endpoint_id: Some("tb".into()),
        standby_endpoint_id: Some("lan".into()),
        rtt_ms: Some(1),
        os_version: None,
        sunshine: None,
        stream: None,
    };
    let check = LocalEndpointCheck {
        endpoint_id: "tb".into(),
        addr: "10.0.0.2:7443".into(),
        status: LocalCheckStatus::Reachable,
        rtt_ms: Some(1),
        runtime_kind: Some(LocalLinkKind::Usb4Tb),
        egress_interface: Some("以太网 4".into()),
        peer_api_revision: Some(1),
        via_host: None,
        message: None,
    };

    rt(&LocalHostsListParams {});
    rt(&LocalHostsListResult {
        hosts: vec![host_sum.clone()],
    });
    rt(&LocalHostsPutParams {
        id: "mac-mini-m4".into(),
        endpoints: vec![ep_spec.clone()],
        label: Some("Mac".into()),
        enabled: Some(true),
    });
    rt(&LocalHostsPutEndpointsParams {
        id: "mac-mini-m4".into(),
        expected_spki_sha256: "ab".repeat(32),
        expected_endpoints: vec![ep_spec.clone()],
        endpoints: vec![LocalEndpointSpec {
            priority: 0,
            ..ep_spec.clone()
        }],
    });
    rt(&LocalHostsPutEndpointsParams {
        id: "mac-mini-m4".into(),
        expected_spki_sha256: "ab".repeat(32),
        expected_endpoints: vec![],
        endpoints: vec![ep_spec.clone()],
    });
    rt(&LocalHostsPutResult {
        host: host_sum.clone(),
        checks: vec![check.clone()],
    });
    rt(&LocalHostsRemoveParams {
        id: "mac-mini-m4".into(),
        confirm_streaming: Some(false),
    });
    rt(&LocalHostsRemoveResult { removed: true });
    rt(&LocalHostsCheckParams {
        host_id: Some("mac-mini-m4".into()),
        candidate_endpoints: None,
    });
    rt(&LocalHostsCheckParams {
        host_id: Some("mac-mini-m4".into()),
        candidate_endpoints: Some(vec![ep_spec.clone()]),
    });
    rt(&LocalHostsCheckResult {
        results: vec![LocalHostCheckResult {
            host_id: "mac-mini-m4".into(),
            endpoints: vec![check.clone()],
        }],
        candidate_checked: None,
    });
    rt(&LocalHostsCheckResult {
        results: vec![LocalHostCheckResult {
            host_id: "mac-mini-m4".into(),
            endpoints: vec![check.clone()],
        }],
        candidate_checked: Some(true),
    });

    // 非阻塞两段式主机密钥确认：第一段返回精确 6 字段；第二段携带 confirm_host_key。
    let host_key = LocalHostKeyConfirmation {
        host: "192.168.100.169".into(),
        port: 22,
        key_type: "ssh-ed25519".into(),
        sha256_fingerprint: "SHA256:testfingerprint".into(),
        known_hosts_line: "192.168.100.169 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAA".into(),
    };
    rt(&LocalHostsBootstrapParams {
        ssh_target: "mac".into(),
        host_id: Some("mac-mini-m4".into()),
        label: Some("Mac".into()),
        dry_run: Some(false),
        no_sunshine_pair: Some(true),
        artifact_path: None,
        confirm_host_key: Some(host_key),
        progress: Some(true),
    });
    let confirm_needed = LocalHostsBootstrapResult {
        status: LocalBootstrapStatus::HostKeyConfirmationRequired,
        bootstrap_id: None,
        host: Some("192.168.100.169".into()),
        port: Some(22),
        key_type: Some("ssh-ed25519".into()),
        sha256_fingerprint: Some("SHA256:testfingerprint".into()),
        known_hosts_line: Some("192.168.100.169 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAA".into()),
        host_id: None,
        pinned_spki_sha256: None,
        os: None,
        suggested_endpoints: None,
        suggested_listen: None,
        checks: None,
        onsite_checklist: None,
        steps: None,
    };
    let confirm_raw = encode_raw(&confirm_needed).unwrap();
    for key in [
        "status",
        "host",
        "port",
        "key_type",
        "sha256_fingerprint",
        "known_hosts_line",
    ] {
        assert!(cbor_has_key(confirm_raw.as_bytes(), key), "missing {key}");
    }
    assert!(!cbor_has_key(confirm_raw.as_bytes(), "host_id"));
    rt(&confirm_needed);
    rt(&LocalHostsBootstrapResult {
        status: LocalBootstrapStatus::Completed,
        bootstrap_id: Some("bs-1".into()),
        host: None,
        port: None,
        key_type: None,
        sha256_fingerprint: None,
        known_hosts_line: None,
        host_id: Some("mac-mini-m4".into()),
        pinned_spki_sha256: Some("ab".repeat(32)),
        os: Some(LocalOs::Macos),
        suggested_endpoints: Some(vec![ep_spec]),
        suggested_listen: Some(vec!["10.0.0.2:7443".into()]),
        checks: Some(vec![check]),
        onsite_checklist: Some(vec!["grant screen recording".into()]),
        steps: Some(vec!["probe".into(), "install".into()]),
    });
    rt(&LocalCancelBootstrapParams {
        bootstrap_id: Some("bs-1".into()),
    });
    rt(&LocalCancelBootstrapResult { cancelled: true });

    rt(&LocalChannelForceParams {
        host_id: "mac-mini-m4".into(),
        endpoint_id: Some("lan".into()),
    });
    rt(&LocalChannelForceResult {
        host_id: "mac-mini-m4".into(),
        forced_endpoint_id: Some("lan".into()),
        active_endpoint_id: Some("lan".into()),
    });

    let disp = LocalDisplayState {
        host_id: "master-windows".into(),
        hpd: true,
        ddc_capable: true,
        is_virtual: false,
        monitor_id: Some("main-4k".into()),
        edid_hash: Some(EdidHash::from("xmi27a1-66a124b6238499cd")),
        uuid: None,
        connector: Some("DISPLAY6".into()),
        active_video_owner: Some("ab".repeat(32)),
        owner_confidence: Some(LocalOwnerConfidence::High),
        vcp_readback: Some(LocalVcpReadback::ActiveOnly),
        label: None,
        inputs: None,
    };
    rt(&LocalDisplayListParams { host_id: None });
    rt(&LocalDisplayListResult {
        displays: vec![disp.clone()],
    });
    rt(&LocalDisplayReadVcpParams {
        host_id: "master-windows".into(),
        edid_hash: EdidHash::from("xmi27a1-66a124b6238499cd"),
        code: 0x60,
    });
    rt(&LocalDisplaySetVcpParams {
        edid_hash: EdidHash::from("xmi27a1-66a124b6238499cd"),
        code: 0x60,
        value: 16,
        host_id: Some("mac-mini-m4".into()),
        switch_cooldown_s: Some(4),
        force_resync: Some(true),
    });
    rt(&LocalDisplaySetVcpResult {
        confirmed: true,
        active_video_owner: Some("ab".repeat(32)),
        readback_value: Some(16),
    });
    rt(&LocalDisplayEnsureCaptureTargetParams {
        host_id: "mac-mini-m4".into(),
        target: CaptureTarget::Physical,
    });

    rt(&LocalPolicyListParams {});
    rt(&LocalPolicyListResult {
        rules: vec![LocalPolicyRuleSummary {
            id: "usb-hub-switch-to-master".into(),
            trigger: "master_usb_arrived".into(),
            actions_count: 1,
            match_vid_pid: Some("VID_1A86&PID_8091".into()),
            coalesce_ms: Some(1200),
            last_triggered_at: Some("2026-12-02T16:00:00Z".into()),
            enabled: Some(false),
            actions: Some(vec![
                LocalPolicyActionKind::DisplaySleep,
                LocalPolicyActionKind::DisplayWake,
            ]),
            action_specs: None,
        }],
    });
    rt(&LocalPolicyReloadParams {});
    rt(&LocalPolicyReloadResult { rules_loaded: 3 });

    rt(&LocalTrustListParams {});
    rt(&LocalTrustListResult {
        clients: vec![LocalTrustClient {
            spki_sha256: "ab".repeat(32),
            label: "ROG".into(),
            added_at: "2026-12-02T16:00:00Z".into(),
        }],
    });
    rt(&LocalTrustAddClientParams {
        spki_sha256: "ab".repeat(32),
        label: "ROG".into(),
    });
    rt(&LocalTrustAddClientResult { created: true });
    rt(&LocalTrustRemoveParams {
        spki_sha256: "ab".repeat(32),
    });
    rt(&LocalTrustRemoveResult { removed: true });
    rt(&LocalSubscribeResult {
        subscribed: vec![
            Topic::Hosts,
            Topic::Channels,
            Topic::Displays,
            Topic::Transfers,
            Topic::Health,
            Topic::Clipboard,
            Topic::Policies,
        ],
    });
    rt(&LocalHostPrivacyStatusParams {
        host_id: "mac-mini-m4".into(),
    });
    rt(&LocalHostPrivacyStatusResult {
        host_id: "mac-mini-m4".into(),
        onsite_checklist: vec!["确认熄屏不锁屏".into()],
        privacy: Some(HostPrivacyStatusResult {
            mac: None,
            linux: None,
            allow_remote_display_sleep: Some(true),
        }),
    });
    rt(&LocalPolicySetEnabledParams {
        id: "master-sleep-save-display".into(),
        enabled: true,
    });
    rt(&LocalPolicyCheckEnableParams {
        id: "master-sleep-save-display".into(),
    });
    rt(&LocalPolicyCheckEnableResult {
        id: "master-sleep-save-display".into(),
        allowed: true,
    });

    // state_snapshot 五节与 state_delta 组合往返。
    let snap = StateSnapshot {
        seq: 10,
        hosts: encode_raw(&SnapshotHosts {
            items: vec![host_sum.clone()],
        })
        .unwrap(),
        channels: encode_raw(&SnapshotChannels {
            items: vec![LocalChannelSnapshot {
                host_id: "mac-mini-m4".into(),
                state: LocalChannelState::Active,
                active_endpoint_id: Some("tb".into()),
                standby_endpoint_id: Some("lan".into()),
                forced_endpoint_id: None,
                active_kind: Some(LocalLinkKind::Usb4Tb),
                rtt_ms: Some(1),
            }],
        })
        .unwrap(),
        displays: encode_raw(&SnapshotDisplays {
            items: vec![disp.clone()],
        })
        .unwrap(),
        transfers: encode_raw(&SnapshotTransfers { items: vec![] }).unwrap(),
        health: encode_raw(&SnapshotHealth {
            items: vec![LocalHealthEntry {
                id: "mac-mini-m4".into(),
                status: HealthStatus::Healthy,
                message: None,
                lease: Some(LocalLeaseState::Active),
                hostname: None,
                os_version: None,
                outlets: None,
            }],
        })
        .unwrap(),
        clipboard: None,
        policies: None,
        events: None,
    };
    let frame = encode_frame(&LocalMessage::StateSnapshot(snap.clone())).unwrap();
    let decoded: LocalMessage = decode_payload(&frame[4..]).unwrap();
    assert_eq!(decoded, LocalMessage::StateSnapshot(snap));

    let delta = StateDelta {
        seq: 11,
        ops: vec![
            DeltaOp {
                topic: Topic::Hosts,
                op: DeltaOpKind::Upsert,
                key: "mac-mini-m4".into(),
                value: Some(encode_raw(&host_sum).unwrap()),
            },
            DeltaOp {
                topic: Topic::Displays,
                op: DeltaOpKind::Remove,
                key: "master-windows:xmi27a1-66a124b6238499cd".into(),
                value: None,
            },
        ],
    };
    let frame = encode_frame(&LocalMessage::StateDelta(delta.clone())).unwrap();
    let decoded: LocalMessage = decode_payload(&frame[4..]).unwrap();
    assert_eq!(decoded, LocalMessage::StateDelta(delta));
}

#[test]
fn clipboard_ticket_roundtrip_rejects_noncanonical_and_debug_redacts() {
    let ticket = ClipboardTicket::from_bytes([0x5a; 32]);
    let bytes = cbor(&ticket);
    assert_eq!(decode_cbor::<ClipboardTicket>(&bytes), ticket);
    assert_eq!(format!("{ticket:?}"), "ClipboardTicket(***)");
    assert!(!format!("{ticket:?}").contains("5a5a"));

    let upper = cbor(&"AA".repeat(32));
    let short = cbor(&"aa".repeat(31));
    let mut d = minicbor::Decoder::new(&upper);
    assert!(ClipboardTicket::decode(&mut d, &mut ()).is_err());
    let mut d = minicbor::Decoder::new(&short);
    assert!(ClipboardTicket::decode(&mut d, &mut ()).is_err());
}

fn valid_text_offer() -> ClipOffer {
    ClipOffer {
        offer_id: OfferId::from([1; 16]),
        origin: ClipboardOrigin::Windows,
        seq: 1,
        kind: ClipboardKind::Text,
        mimes: vec![TEXT_MIME.into()],
        total_bytes: 1,
        entries: vec![],
        image: None,
    }
}

#[test]
fn clipboard_offer_validation_bounds() {
    let valid = valid_text_offer();
    assert!(validate_offer(&valid, ClipboardOrigin::Windows, MAX_IMAGE_PIXELS).is_ok());

    let mut zero_seq = valid_text_offer();
    zero_seq.seq = 0;
    assert!(validate_offer(&zero_seq, ClipboardOrigin::Windows, MAX_IMAGE_PIXELS).is_err());

    let mut wrong_direction = valid_text_offer();
    assert!(validate_offer(&wrong_direction, ClipboardOrigin::Macos, MAX_IMAGE_PIXELS).is_err());
    wrong_direction.mimes = vec!["text/plain".into()];
    assert!(validate_offer(&wrong_direction, ClipboardOrigin::Windows, MAX_IMAGE_PIXELS).is_err());

    let mut zero = valid_text_offer();
    zero.total_bytes = 0;
    assert!(validate_offer(&zero, ClipboardOrigin::Windows, MAX_IMAGE_PIXELS).is_err());
    let mut over = valid_text_offer();
    over.total_bytes = MAX_TEXT_BYTES as u64 + 1;
    assert!(validate_offer(&over, ClipboardOrigin::Windows, MAX_IMAGE_PIXELS).is_err());

    let mut image = valid_text_offer();
    image.kind = ClipboardKind::Image;
    image.mimes = vec![PNG_MIME.into()];
    image.image = Some(ClipImageInfo { w: 2, h: 1 });
    image.total_bytes = 32;
    assert!(validate_offer(&image, ClipboardOrigin::Windows, MAX_IMAGE_PIXELS).is_ok());
    image.total_bytes = MAX_IMAGE_BYTES as u64 + 1;
    assert!(validate_offer(&image, ClipboardOrigin::Windows, MAX_IMAGE_PIXELS).is_err());
    image.total_bytes = 32;
    image.image = Some(ClipImageInfo { w: 16_385, h: 1 });
    assert!(validate_offer(&image, ClipboardOrigin::Windows, MAX_IMAGE_PIXELS).is_err());
    image.image = Some(ClipImageInfo {
        w: 10_001,
        h: 10_001,
    });
    assert!(validate_offer(&image, ClipboardOrigin::Windows, MAX_IMAGE_PIXELS).is_err());
    image.image = None;
    assert!(validate_offer(&image, ClipboardOrigin::Windows, MAX_IMAGE_PIXELS).is_err());

    let mut entries = valid_text_offer();
    entries.entries = vec![ClipEntry {
        name: "x".into(),
        size: 1,
        mtime: 0,
    }];
    assert!(validate_offer(&entries, ClipboardOrigin::Windows, MAX_IMAGE_PIXELS).is_err());
}

#[test]
fn clipboard_host_and_daemon_config_validation() {
    let parsed = HostsFile::from_toml_str(&valid_hosts_toml()).unwrap();
    assert!(!parsed.hosts[0].clipboard.enabled);
    assert!(parsed.hosts[0].clipboard.text);
    assert!(parsed.hosts[0].clipboard.image);

    let linux_enabled = valid_hosts_toml().replace(
        "ssh_bootstrap_target = \"arch\"",
        "ssh_bootstrap_target = \"arch\"\n[hosts.clipboard]\nenabled = true",
    );
    assert!(HostsFile::from_toml_str(&linux_enabled).is_err());

    let base = daemon_with_listen("\"127.0.0.1:7443\"");
    assert!(
        DaemonConfig::from_toml_str(&(base.clone() + "[clipboard]\nauto_fetch_files = true\n"))
            .is_ok()
    );
    assert!(
        DaemonConfig::from_toml_str(&(base.clone() + "[clipboard]\nmax_image_pixels = 0\n"))
            .is_err()
    );
    assert!(
        DaemonConfig::from_toml_str(&(base + "[clipboard]\nmax_image_pixels = 100000001\n"))
            .is_err()
    );
}

#[test]
fn policy_rule_enabled_defaults_and_roundtrip_are_exact() {
    let ordinary = r#"
[[rules]]
id = "wake"
trigger = "master_session_unlocked"
actions = [{ host = "mac", type = "display_wake" }]
"#;
    let ordinary = PoliciesFile::from_toml_str(ordinary).unwrap();
    assert_eq!(ordinary.rules[0].enabled, None);
    assert!(ordinary.rules[0].effective_enabled());
    let sleep = r#"
[[rules]]
id = "sleep"
trigger = "master_display_off"
actions = [{ host = "mac", type = "display_sleep" }]
"#;
    let sleep = PoliciesFile::from_toml_str(sleep).unwrap();
    assert!(!sleep.rules[0].effective_enabled());
    let explicit_true = sleep.to_toml_string().unwrap().replace(
        "trigger = \"master_display_off\"",
        "trigger = \"master_display_off\"\nenabled = true",
    );
    let parsed_true = PoliciesFile::from_toml_str(&explicit_true).unwrap();
    assert_eq!(parsed_true.rules[0].enabled, Some(true));
    assert!(parsed_true.rules[0].effective_enabled());
    let explicit_false = explicit_true.replace("enabled = true", "enabled = false");
    let parsed_false = PoliciesFile::from_toml_str(&explicit_false).unwrap();
    assert_eq!(parsed_false.rules[0].enabled, Some(false));
    assert!(!parsed_false.rules[0].effective_enabled());
}

#[test]
fn optional_policy_and_privacy_fields_preserve_absent_true_false() {
    let absent = HostPrivacyStatusResult {
        mac: None,
        linux: None,
        allow_remote_display_sleep: None,
    };
    let absent_bytes = cbor(&absent);
    assert!(!cbor_has_key(&absent_bytes, "allow_remote_display_sleep"));
    assert_eq!(
        decode_cbor::<HostPrivacyStatusResult>(&absent_bytes),
        absent
    );
    for value in [true, false] {
        let present = HostPrivacyStatusResult {
            mac: None,
            linux: None,
            allow_remote_display_sleep: Some(value),
        };
        let decoded: HostPrivacyStatusResult = decode_cbor(&cbor(&present));
        assert_eq!(decoded.allow_remote_display_sleep, Some(value));
    }

    let summary_absent = LocalPolicyRuleSummary {
        id: "r".into(),
        trigger: "master_display_off".into(),
        actions_count: 1,
        match_vid_pid: None,
        coalesce_ms: None,
        last_triggered_at: None,
        enabled: None,
        actions: None,
        action_specs: None,
    };
    let bytes = cbor(&summary_absent);
    assert!(!cbor_has_key(&bytes, "enabled"));
    assert!(!cbor_has_key(&bytes, "actions"));
    assert_eq!(
        decode_cbor::<LocalPolicyRuleSummary>(&bytes),
        summary_absent
    );
    for value in [true, false] {
        let present = LocalPolicyRuleSummary {
            enabled: Some(value),
            actions: Some(vec![LocalPolicyActionKind::DisplaySleep]),
            ..summary_absent.clone()
        };
        let decoded: LocalPolicyRuleSummary = decode_cbor(&cbor(&present));
        assert_eq!(decoded.enabled, Some(value));
        assert_eq!(
            decoded.actions,
            Some(vec![LocalPolicyActionKind::DisplaySleep])
        );
    }
}

#[test]
fn old_snapshot_without_clipboard_decodes_and_none_is_absent() {
    let raw = empty_raw();
    let snap = StateSnapshot {
        seq: 1,
        hosts: raw.clone(),
        channels: raw.clone(),
        displays: raw.clone(),
        transfers: raw.clone(),
        health: raw,
        clipboard: None,
        policies: None,
        events: None,
    };
    let bytes = cbor(&snap);
    assert!(!cbor_has_key(&bytes, "clipboard"));
    let decoded: StateSnapshot = decode_cbor(&bytes);
    assert_eq!(decoded, snap);
}

#[test]
fn local_events_snapshot_and_delta_roundtrip_absent_compatible() {
    let entry = LocalEventEntry {
        id: 7,
        timestamp_ms: 1_700_000_000_123,
        kind: LocalEventKind::ClipboardReceived,
        host_id: Some("mac-mini-m4".into()),
        rule_id: None,
        clipboard_kind: Some(ClipboardKind::Text.into()),
        total_bytes: Some(42),
    };
    let events_raw = encode_raw(&SnapshotEvents {
        items: vec![entry.clone()],
    })
    .unwrap();
    let raw = empty_raw();
    let snap = StateSnapshot {
        seq: 3,
        hosts: raw.clone(),
        channels: raw.clone(),
        displays: raw.clone(),
        transfers: raw.clone(),
        health: raw,
        clipboard: None,
        policies: None,
        events: Some(events_raw),
    };
    let bytes = cbor(&snap);
    assert!(cbor_has_key(&bytes, "events"));
    assert_eq!(decode_cbor::<StateSnapshot>(&bytes), snap);

    let absent = StateSnapshot {
        events: None,
        ..snap.clone()
    };
    let absent_bytes = cbor(&absent);
    assert!(!cbor_has_key(&absent_bytes, "events"));
    assert_eq!(decode_cbor::<StateSnapshot>(&absent_bytes), absent);

    let delta = StateDelta {
        seq: 8,
        ops: vec![
            DeltaOp {
                topic: Topic::Events,
                op: DeltaOpKind::Upsert,
                key: entry.id.to_string(),
                value: Some(encode_raw(&entry).unwrap()),
            },
            DeltaOp {
                topic: Topic::Events,
                op: DeltaOpKind::Remove,
                key: "1".into(),
                value: None,
            },
        ],
    };
    let frame = encode_frame(&LocalMessage::StateDelta(delta.clone())).unwrap();
    assert_eq!(
        decode_payload::<LocalMessage>(&frame[4..]).unwrap(),
        LocalMessage::StateDelta(delta)
    );
}

#[test]
fn local_bootstrap_progress_roundtrip() {
    let progress = LocalBootstrapProgress {
        request_id: RequestId::from([0x5a; 16]),
        bootstrap_id: "bs-0123456789abcdef".into(),
        step: 4,
    };
    assert_eq!(
        decode_cbor::<LocalBootstrapProgress>(&cbor(&progress)),
        progress
    );
    let frame = encode_frame(&LocalMessage::BootstrapProgress(progress.clone())).unwrap();
    assert_eq!(
        decode_payload::<LocalMessage>(&frame[4..]).unwrap(),
        LocalMessage::BootstrapProgress(progress)
    );
}

#[test]
fn local_clipboard_types_roundtrip() {
    let entry = LocalClipboardEntry {
        kind: ClipboardKind::Image.into(),
        direction: ClipboardDirection::Incoming,
        timestamp_ms: 123,
        total_bytes: 456,
        hash_prefix: Some("0123abcd".into()),
    };
    let state = LocalClipboardState {
        host_id: "mac".into(),
        enabled: true,
        text: true,
        image: true,
        supported: true,
        recent: vec![entry],
        auto_fetch_files: None,
        pending_files: None,
    };
    let snap = SnapshotClipboard { items: vec![state] };
    assert_eq!(decode_cbor::<SnapshotClipboard>(&cbor(&snap)), snap);
    let status = LocalClipboardStatusParams { host_id: None };
    assert_eq!(
        decode_cbor::<LocalClipboardStatusParams>(&cbor(&status)),
        status
    );
    let settings = LocalClipboardSettingsParams {
        host_id: "mac".into(),
        enabled: Some(true),
        text: None,
        image: None,
        auto_fetch_files: None,
    };
    assert_eq!(
        decode_cbor::<LocalClipboardSettingsParams>(&cbor(&settings)),
        settings
    );
    let cancel = LocalClipboardCancelParams {
        host_id: "mac".into(),
    };
    assert_eq!(
        decode_cbor::<LocalClipboardCancelParams>(&cbor(&cancel)),
        cancel
    );
    let cancelled = LocalClipboardCancelResult { cancelled: true };
    assert_eq!(
        decode_cbor::<LocalClipboardCancelResult>(&cbor(&cancelled)),
        cancelled
    );
}

#[test]
fn local_r4_stream_methods_roundtrip_and_validation() {
    fn rt<T>(value: &T) -> Vec<u8>
    where
        T: Encode<()> + for<'b> Decode<'b, ()> + PartialEq + std::fmt::Debug,
    {
        let raw = encode_raw(value).expect("encode_raw");
        let decoded: T = decode_raw(&raw).expect("decode_raw");
        assert_eq!(&decoded, value);
        raw.into_bytes()
    }

    // stream.pair: 默认与显式 timeout_s、边界校验。
    let pair_min = LocalStreamPairParams {
        host_id: "mac-mini-m4".into(),
        timeout_s: None,
    };
    let pair_min_bytes = rt(&pair_min);
    assert!(!cbor_has_key(&pair_min_bytes, "timeout_s"));
    assert_eq!(pair_min.effective_timeout_s(), 30);
    assert!(pair_min.validate().is_ok());

    let pair_full = LocalStreamPairParams {
        host_id: "mac-mini-m4".into(),
        timeout_s: Some(20),
    };
    let pair_full_bytes = rt(&pair_full);
    assert!(cbor_has_key(&pair_full_bytes, "timeout_s"));
    assert_eq!(pair_full.effective_timeout_s(), 20);
    assert!(pair_full.validate().is_ok());

    assert!(
        LocalStreamPairParams {
            host_id: "  ".into(),
            timeout_s: Some(10),
        }
        .validate()
        .is_err()
    );
    assert!(
        LocalStreamPairParams {
            host_id: "mac-mini-m4".into(),
            timeout_s: Some(0),
        }
        .validate()
        .is_err()
    );
    assert!(
        LocalStreamPairParams {
            host_id: "mac-mini-m4".into(),
            timeout_s: Some(31),
        }
        .validate()
        .is_err()
    );

    rt(&LocalStreamPairResult {
        paired: true,
        host_id: "mac-mini-m4".into(),
        endpoint_id: "tb".into(),
        client_name: "CKROG14AIR".into(),
    });

    // stream.start: 最小与完整载荷。
    let start_min = LocalStreamStartParams {
        host_id: "mac-mini-m4".into(),
        display_mode: None,
        resolution: None,
        fps: None,
        bitrate_kbps: None,
        absolute_mouse: None,
        monitor_id: None,
    };
    let start_min_bytes = rt(&start_min);
    for omitted in [
        "display_mode",
        "resolution",
        "fps",
        "bitrate_kbps",
        "absolute_mouse",
        "monitor_id",
    ] {
        assert!(
            !cbor_has_key(&start_min_bytes, omitted),
            "omitted key {omitted} must not appear"
        );
    }

    let start_full = LocalStreamStartParams {
        host_id: "mac-mini-m4".into(),
        display_mode: Some(LocalStreamDisplayMode::Borderless),
        resolution: Some("2880x1800".into()),
        fps: Some(120),
        bitrate_kbps: Some(80_000),
        absolute_mouse: Some(false),
        monitor_id: Some("main-4k".into()),
    };
    let start_full_bytes = rt(&start_full);
    for key in [
        "host_id",
        "display_mode",
        "resolution",
        "fps",
        "bitrate_kbps",
        "absolute_mouse",
        "monitor_id",
    ] {
        assert!(cbor_has_key(&start_full_bytes, key), "missing key {key}");
    }

    let start_res = LocalStreamStartResult {
        host_id: "mac-mini-m4".into(),
        state: LocalStreamState::Streaming,
        endpoint_id: "tb".into(),
        addr: "10.0.0.2".into(),
        display_mode: LocalStreamDisplayMode::Windowed,
        pid: Some(4242),
    };
    let start_res_bytes = rt(&start_res);
    assert!(cbor_has_key(&start_res_bytes, "pid"));
    let start_res_no_pid = LocalStreamStartResult {
        pid: None,
        ..start_res
    };
    assert!(!cbor_has_key(&rt(&start_res_no_pid), "pid"));

    // stream.stop: 默认省略 end_remote_session，显式 true 保留。
    let stop_default = LocalStreamStopParams {
        host_id: "mac-mini-m4".into(),
        end_remote_session: None,
    };
    assert!(!cbor_has_key(&rt(&stop_default), "end_remote_session"));
    let stop_end = LocalStreamStopParams {
        host_id: "mac-mini-m4".into(),
        end_remote_session: Some(true),
    };
    assert!(cbor_has_key(&rt(&stop_end), "end_remote_session"));
    rt(&LocalStreamStopResult {
        host_id: "mac-mini-m4".into(),
        stopped: true,
        remote_ended: false,
    });

    // 枚举文本全覆盖 + 未知文本映射为 Unknown。
    for mode in [
        LocalStreamDisplayMode::Windowed,
        LocalStreamDisplayMode::Borderless,
    ] {
        assert_eq!(decode_cbor::<LocalStreamDisplayMode>(&cbor(&mode)), mode);
    }
    assert_eq!(
        decode_cbor::<LocalStreamDisplayMode>(&cbor(&"exclusive_fullscreen")),
        LocalStreamDisplayMode::Unknown
    );
    for state in [
        LocalStreamState::Idle,
        LocalStreamState::Pairing,
        LocalStreamState::Starting,
        LocalStreamState::Streaming,
        LocalStreamState::Failover,
        LocalStreamState::Stopping,
        LocalStreamState::Error,
    ] {
        assert_eq!(decode_cbor::<LocalStreamState>(&cbor(&state)), state);
    }
    assert_eq!(
        decode_cbor::<LocalStreamState>(&cbor(&"paused")),
        LocalStreamState::Unknown
    );

    // 未知字段忽略。
    let mut extra = Vec::new();
    let mut e = Encoder::new(&mut extra);
    e.map(2).unwrap();
    e.str("host_id").unwrap().str("mac-mini-m4").unwrap();
    e.str("future_flag").unwrap().bool(true).unwrap();
    let decoded: LocalStreamStopParams = decode_cbor(&extra);
    assert_eq!(decoded, stop_default);
}

#[test]
fn local_r4_snapshot_extensions_and_r3_compat() {
    let host_r4 = LocalHostSummary {
        id: "mac-mini-m4".into(),
        label: "Mac mini M4".into(),
        os: LocalOs::Macos,
        enabled: true,
        pinned_spki_sha256: "ab".repeat(32),
        ssh_bootstrap_target: "mac".into(),
        state: LocalChannelState::Active,
        endpoints: vec![LocalEndpointSummary {
            id: "tb".into(),
            priority: 1,
            addr: "10.0.0.2:7443".into(),
            kind_hint: LocalLinkKind::Usb4Tb,
            runtime_kind: Some(LocalLinkKind::Usb4Tb),
            egress_interface: Some("以太网 4".into()),
            via_host: None,
            bind_local_ip: Some("10.0.0.1".into()),
            role: Some(LocalEndpointRole::Active),
            rtt_ms: Some(1),
        }],
        active_endpoint_id: Some("tb".into()),
        standby_endpoint_id: Some("lan".into()),
        rtt_ms: Some(1),
        os_version: Some("macOS 27.2.1".into()),
        sunshine: Some(LocalSunshineSummary {
            running: true,
            paired: true,
            version: Some("v2026.1128.53041".into()),
            encoder: Some("videotoolbox".into()),
            capture_backend: Some(CaptureBackend::Sck),
        }),
        stream: Some(LocalStreamSummary {
            state: LocalStreamState::Streaming,
            display_mode: Some(LocalStreamDisplayMode::Windowed),
            resolution: Some("2880x1800".into()),
            fps: Some(120),
            endpoint_id: Some("tb".into()),
            addr: Some("10.0.0.2".into()),
            moonlight_version: Some("6.2.0".into()),
            error: None,
        }),
    };
    let host_raw = encode_raw(&host_r4).unwrap();
    assert!(cbor_has_key(host_raw.as_bytes(), "os_version"));
    assert!(cbor_has_key(host_raw.as_bytes(), "sunshine"));
    assert!(cbor_has_key(host_raw.as_bytes(), "stream"));
    assert!(!cbor_has_key(host_raw.as_bytes(), "error"));
    assert_eq!(decode_raw::<LocalHostSummary>(&host_raw).unwrap(), host_r4);

    // 省略所有 R4 字段时，CBOR 中不含新 key（向后兼容 R3）。
    let host_r3 = LocalHostSummary {
        os_version: None,
        sunshine: None,
        stream: None,
        ..host_r4.clone()
    };
    let host_r3_raw = encode_raw(&host_r3).unwrap();
    for key in ["os_version", "sunshine", "stream"] {
        assert!(!cbor_has_key(host_r3_raw.as_bytes(), key));
    }
    assert_eq!(
        decode_raw::<LocalHostSummary>(&host_r3_raw).unwrap(),
        host_r3
    );

    // LocalDisplayState 带 label + inputs。
    let disp_r4 = LocalDisplayState {
        host_id: "master-windows".into(),
        hpd: true,
        ddc_capable: true,
        is_virtual: false,
        monitor_id: Some("main-4k".into()),
        edid_hash: Some(EdidHash::from("xmi27a1-66a124b6238499cd")),
        uuid: None,
        connector: Some("DISPLAY6".into()),
        active_video_owner: Some("ab".repeat(32)),
        owner_confidence: Some(LocalOwnerConfidence::High),
        vcp_readback: Some(LocalVcpReadback::ActiveOnly),
        label: Some("工位主屏 4K".into()),
        inputs: Some(vec![
            LocalDisplayInput {
                host_id: "master-windows".into(),
                port_label: "USB-C".into(),
                vcp_code: 0x60,
                vcp_value: 16,
                selected: false,
            },
            LocalDisplayInput {
                host_id: "mac-mini-m4".into(),
                port_label: "HDMI-1".into(),
                vcp_code: 0x60,
                vcp_value: 17,
                selected: true,
            },
        ]),
    };
    let disp_raw = encode_raw(&disp_r4).unwrap();
    assert!(cbor_has_key(disp_raw.as_bytes(), "label"));
    assert!(cbor_has_key(disp_raw.as_bytes(), "inputs"));
    assert_eq!(decode_raw::<LocalDisplayState>(&disp_raw).unwrap(), disp_r4);

    // LocalHealthEntry (agent) 带 hostname + os_version + outlets。
    let agent_health = LocalHealthEntry {
        id: "agent".into(),
        status: HealthStatus::Healthy,
        message: None,
        lease: None,
        hostname: Some("CKROG14AIR".into()),
        os_version: Some("Windows 11".into()),
        outlets: Some(LocalOutlets {
            tb: true,
            wired: false,
            wifi: true,
        }),
    };
    let health_raw = encode_raw(&agent_health).unwrap();
    for key in ["hostname", "os_version", "outlets"] {
        assert!(cbor_has_key(health_raw.as_bytes(), key));
    }
    assert_eq!(
        decode_raw::<LocalHealthEntry>(&health_raw).unwrap(),
        agent_health
    );

    // 整帧 StateSnapshot 往返。
    let snap = StateSnapshot {
        seq: 42,
        hosts: encode_raw(&SnapshotHosts {
            items: vec![host_r4],
        })
        .unwrap(),
        channels: encode_raw(&SnapshotChannels { items: vec![] }).unwrap(),
        displays: encode_raw(&SnapshotDisplays {
            items: vec![disp_r4],
        })
        .unwrap(),
        transfers: encode_raw(&SnapshotTransfers { items: vec![] }).unwrap(),
        health: encode_raw(&SnapshotHealth {
            items: vec![agent_health],
        })
        .unwrap(),
        clipboard: None,
        policies: None,
        events: None,
    };
    let frame = encode_frame(&LocalMessage::StateSnapshot(snap.clone())).unwrap();
    let decoded: LocalMessage = decode_payload(&frame[4..]).unwrap();
    assert_eq!(decoded, LocalMessage::StateSnapshot(snap));
}

#[test]
fn encoded_cbor_len_matches_encode_frame_payload_len() {
    use ws_proto::frame::encoded_cbor_len;

    let offer = Event {
        seq: 7,
        body: EventBody::ClipOffer(ClipOffer {
            offer_id: OfferId::from([0x11; 16]),
            origin: ClipboardOrigin::Macos,
            seq: 7,
            kind: ClipboardKind::File,
            mimes: vec!["application/octet-stream".into()],
            total_bytes: 4096,
            entries: vec![ClipEntry {
                name: "report.bin".into(),
                size: 4096,
                mtime: 42,
            }],
            image: None,
        }),
    };
    let offer_msg = ControlMessage::Event(offer.clone());
    assert_eq!(
        encoded_cbor_len(&offer_msg).unwrap(),
        encode_frame(&offer_msg).unwrap().len() - 4
    );
    assert_eq!(encoded_cbor_len(&offer).unwrap(), cbor(&offer).len());

    let owner = Event {
        seq: 8,
        body: EventBody::OwnerChanged(OwnerChanged {
            edid_hash: EdidHash::from("dell-u3223qe-deadbeef"),
            owner: Some("mac-mini-m4".into()),
        }),
    };
    assert_eq!(encoded_cbor_len(&owner).unwrap(), cbor(&owner).len());

    let resp = Response {
        request_id: RequestId::from([0x33; 16]),
        method: RpcMethod::DisplayList,
        outcome: Ok(RpcResult::DisplayList(DisplayListResult {
            displays: vec![sample_display()],
        })),
    };
    let resp_msg = ControlMessage::Response(resp.clone());
    assert_eq!(
        encoded_cbor_len(&resp_msg).unwrap(),
        encode_frame(&resp_msg).unwrap().len() - 4
    );
    assert_eq!(encoded_cbor_len(&resp).unwrap(), cbor(&resp).len());
}
