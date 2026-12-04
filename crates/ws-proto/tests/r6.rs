//! R6 配置、文件剪贴板、配对帧与 ws-local 类型回归测试。

use ws_proto::clipboard::{FILES_MIME, MAX_AUTO_FETCH_FILES_BYTES, validate_offer};
use ws_proto::config::daemon::DaemonConfig;
use ws_proto::config::hosts::{HostClipboardConfig, HostsFile, Os};
use ws_proto::config::policies::PoliciesFile;
use ws_proto::error_code::ErrorCode;
use ws_proto::frame::{decode_payload, encode_frame};
use ws_proto::local::{
    LocalClipboardEntryKind, LocalClipboardFileOffer, LocalClipboardFileState,
    LocalClipboardSettingsParams, LocalClipboardState, LocalDiscoverResult, LocalDiscoveredDevice,
    LocalHostsPairCpaceParams, LocalHostsPairCpaceResult, LocalPairCpaceStatus,
    LocalPolicyActionSpec, LocalPolicyRuleSpec, LocalPolicyTrigger, LocalTrustPairOpenParams,
    LocalTrustPairOpenResult,
};
use ws_proto::wire::ids::OfferId;
use ws_proto::wire::pair::{PairMessage, PairReject, PairStart};
use ws_proto::wire::rpc::{
    ClipEntry, ClipOffer, ClipboardKind, ClipboardOfferResult, ClipboardOrigin, ClipboardPullParams,
};

fn file_offer() -> ClipOffer {
    ClipOffer {
        offer_id: OfferId::from([7; 16]),
        origin: ClipboardOrigin::Windows,
        seq: 1,
        kind: ClipboardKind::File,
        mimes: vec![FILES_MIME.to_owned()],
        total_bytes: 5,
        entries: vec![
            ClipEntry {
                name: "a.bin".into(),
                size: 2,
                mtime: 1_700_000_000_000,
            },
            ClipEntry {
                name: "b.bin".into(),
                size: 3,
                mtime: 1_700_000_000_001,
            },
        ],
        image: None,
    }
}

#[test]
fn file_offer_validation_and_offset_rules() {
    let offer = file_offer();
    assert!(validate_offer(&offer, ClipboardOrigin::Windows, 1).is_ok());
    assert!(
        ClipboardPullParams {
            offer_id: offer.offer_id,
            offset: Some(5),
        }
        .validate_for_offer(&offer)
        .is_ok()
    );
    assert!(
        ClipboardPullParams {
            offer_id: offer.offer_id,
            offset: Some(6),
        }
        .validate_for_offer(&offer)
        .is_err()
    );

    let mut bad = offer.clone();
    bad.total_bytes = 4;
    assert!(validate_offer(&bad, ClipboardOrigin::Windows, 1).is_err());
    bad = offer.clone();
    bad.image = Some(ws_proto::wire::rpc::ClipImageInfo { w: 1, h: 1 });
    assert!(validate_offer(&bad, ClipboardOrigin::Windows, 1).is_err());
    bad = offer.clone();
    bad.mimes = vec!["text/plain".into()];
    assert!(validate_offer(&bad, ClipboardOrigin::Windows, 1).is_err());

    let text = ClipOffer {
        kind: ClipboardKind::Text,
        mimes: vec![ws_proto::clipboard::TEXT_MIME.to_owned()],
        total_bytes: 1,
        entries: Vec::new(),
        image: None,
        ..offer
    };
    assert!(
        ClipboardPullParams {
            offer_id: text.offer_id,
            offset: Some(0),
        }
        .validate_for_offer(&text)
        .is_err()
    );
}

#[test]
fn clipboard_offer_result_offset_is_optional_and_omitted_when_none() {
    let none = ClipboardOfferResult {
        ticket: None,
        expires_in_s: None,
        offset: None,
    };
    let frame = encode_frame(&none).unwrap();
    assert_eq!(&frame[4..], &[0xa0]);
    assert_eq!(
        decode_payload::<ClipboardOfferResult>(&frame[4..]).unwrap(),
        none
    );
}

#[test]
fn pair_error_codes_and_messages_roundtrip() {
    for code in [ErrorCode::PairLocked, ErrorCode::PairWindowClosed] {
        let mut bytes = Vec::new();
        minicbor::Encoder::new(&mut bytes).encode(code).unwrap();
        let mut decoder = minicbor::Decoder::new(&bytes);
        assert_eq!(
            <ErrorCode as minicbor::Decode<'_, ()>>::decode(&mut decoder, &mut ()).unwrap(),
            code
        );
    }
    let message = PairMessage::Reject(PairReject {
        code: ErrorCode::PairLocked,
        message: "locked".into(),
        remaining_attempts: Some(0),
    });
    let frame = encode_frame(&message).unwrap();
    assert_eq!(decode_payload::<PairMessage>(&frame[4..]).unwrap(), message);
    let start = PairMessage::Start(PairStart {
        client_nonce: [9; 16],
    });
    let frame = encode_frame(&start).unwrap();
    assert_eq!(decode_payload::<PairMessage>(&frame[4..]).unwrap(), start);
}

#[test]
fn local_r6_types_roundtrip_with_optional_fields() {
    let discovered = LocalDiscoverResult {
        items: vec![LocalDiscoveredDevice {
            spki_prefix: "0123456789abcdef".into(),
            addrs: vec![ws_proto::local::LocalDiscoveredAddr {
                addr: "10.0.0.2:7443".into(),
                runtime_kind: ws_proto::local::LocalLinkKind::Wired,
                egress_interface: Some("en7".into()),
            }],
            new_addrs: Vec::new(),
            bound_host_id: None,
            bound_host_label: None,
        }],
        allowed_kinds: vec![
            ws_proto::local::LocalLinkKind::Usb4Tb,
            ws_proto::local::LocalLinkKind::Wired,
        ],
        scanned_at_ms: 123,
    };
    let frame = encode_frame(&discovered).unwrap();
    assert_eq!(
        decode_payload::<LocalDiscoverResult>(&frame[4..]).unwrap(),
        discovered
    );

    let rule = LocalPolicyRuleSpec {
        id: "lid-close".into(),
        trigger: LocalPolicyTrigger::MasterLidClosed,
        enabled: Some(true),
        match_vid_pid: None,
        coalesce_ms: Some(100),
        actions: vec![LocalPolicyActionSpec {
            r#type: ws_proto::local::LocalPolicyActionKind::DisplaySleep,
            monitor_id: None,
            target_host: None,
            host: Some("mac".into()),
            name: None,
            delivery: None,
        }],
    };
    let frame = encode_frame(&rule).unwrap();
    assert_eq!(
        decode_payload::<LocalPolicyRuleSpec>(&frame[4..]).unwrap(),
        rule
    );

    let pair = LocalHostsPairCpaceParams {
        spki_prefix: "0123456789abcdef".into(),
        addrs: vec!["10.0.0.2:7443".into()],
        code: "ABCD-EFGH".into(),
        label: None,
        host_id: None,
    };
    let frame = encode_frame(&pair).unwrap();
    assert_eq!(
        decode_payload::<LocalHostsPairCpaceParams>(&frame[4..]).unwrap(),
        pair
    );
    let rejected = LocalHostsPairCpaceResult {
        status: LocalPairCpaceStatus::Rejected,
        host: None,
        remaining_attempts: Some(2),
        code: Some(ErrorCode::PinRejected),
        message: Some("rejected".into()),
    };
    let frame = encode_frame(&rejected).unwrap();
    assert_eq!(
        decode_payload::<LocalHostsPairCpaceResult>(&frame[4..]).unwrap(),
        rejected
    );

    let opened = LocalTrustPairOpenResult {
        code: "ABCDEFGH".into(),
        ttl_s: 120,
        expires_at_ms: 1234,
        max_attempts: 3,
    };
    let frame = encode_frame(&opened).unwrap();
    assert_eq!(
        decode_payload::<LocalTrustPairOpenResult>(&frame[4..]).unwrap(),
        opened
    );
    assert_eq!(
        decode_payload::<LocalTrustPairOpenParams>(
            &encode_frame(&LocalTrustPairOpenParams { ttl_s: None }).unwrap()[4..]
        )
        .unwrap(),
        LocalTrustPairOpenParams { ttl_s: None }
    );

    let settings = LocalClipboardSettingsParams {
        host_id: "mac".into(),
        enabled: None,
        text: None,
        image: None,
        auto_fetch_files: Some(true),
    };
    let frame = encode_frame(&settings).unwrap();
    assert_eq!(
        decode_payload::<LocalClipboardSettingsParams>(&frame[4..]).unwrap(),
        settings
    );

    let pending = LocalClipboardFileOffer {
        offer_id: OfferId::from([8; 16]),
        direction: ws_proto::local::ClipboardDirection::Incoming,
        timestamp_ms: 1,
        total_bytes: 2,
        file_count: 1,
        display_name: "a.bin".into(),
        entries: vec![ws_proto::local::LocalClipboardFileEntry {
            name: "a.bin".into(),
            size: 2,
        }],
        state: LocalClipboardFileState::Pending,
        bytes_done: Some(0),
    };
    let state = LocalClipboardState {
        host_id: "mac".into(),
        enabled: true,
        text: true,
        image: true,
        supported: true,
        recent: vec![ws_proto::local::LocalClipboardEntry {
            kind: LocalClipboardEntryKind::File,
            direction: ws_proto::local::ClipboardDirection::Incoming,
            timestamp_ms: 1,
            total_bytes: 2,
            hash_prefix: None,
        }],
        auto_fetch_files: Some(true),
        pending_files: Some(vec![pending]),
    };
    let frame = encode_frame(&state).unwrap();
    assert_eq!(
        decode_payload::<LocalClipboardState>(&frame[4..]).unwrap(),
        state
    );
}

#[test]
fn host_clipboard_file_settings_defaults_and_validation() {
    let default = HostClipboardConfig::default();
    assert!(!default.auto_fetch_files);
    assert_eq!(default.auto_fetch_max_bytes, MAX_AUTO_FETCH_FILES_BYTES);
    let hosts = HostsFile::from_toml_str(
        r#"
[[hosts]]
id = "mac"
label = "Mac"
os = "macos"
enabled = true
pinned_spki_sha256 = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
ssh_bootstrap_target = ""
[hosts.clipboard]
auto_fetch_files = true
auto_fetch_max_bytes = 1
"#,
    )
    .unwrap();
    assert_eq!(hosts.hosts[0].clipboard.auto_fetch_max_bytes, 1);

    let linux = HostsFile::from_toml_str(
        r#"
[[hosts]]
id = "linux"
label = "Linux"
os = "linux"
enabled = true
pinned_spki_sha256 = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
ssh_bootstrap_target = ""
[hosts.clipboard]
auto_fetch_files = true
"#,
    );
    assert!(linux.is_err());
    for value in [0, 8_388_609] {
        let text = format!(
            r#"
[[hosts]]
id = "mac"
label = "Mac"
os = "macos"
enabled = true
pinned_spki_sha256 = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
ssh_bootstrap_target = ""
[hosts.clipboard]
auto_fetch_max_bytes = {value}
"#
        );
        assert!(HostsFile::from_toml_str(&text).is_err());
    }
    assert_eq!(Os::Macos, Os::Macos);
}

#[test]
fn daemon_allows_file_auto_fetch_and_policy_accepts_lid_trigger() {
    let daemon = DaemonConfig::from_toml_str(
        r#"
[network]
listen = ["127.0.0.1:7443"]
[clipboard]
auto_fetch_files = true
auto_fetch_max_bytes = 8388608
"#,
    )
    .unwrap();
    assert!(daemon.clipboard.auto_fetch_files);
    assert!(
        DaemonConfig::from_toml_str(
            r#"
[network]
listen = ["127.0.0.1:7443"]
[clipboard]
auto_fetch_max_bytes = 0
"#
        )
        .is_err()
    );
    let policies = PoliciesFile::from_toml_str(
        r#"
[[rules]]
id = "lid"
trigger = "master_lid_closed"
actions = [{ host = "mac", type = "display_wake" }]
"#,
    )
    .unwrap();
    assert_eq!(
        policies.rules[0].trigger,
        ws_proto::config::policies::Trigger::MasterLidClosed
    );
}
