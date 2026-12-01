//! display.list / display.read_vcp / display.set_vcp 处理器。
//!
//! 这些方法都是阻塞的（DDC/CI 总线事务）；调用方必须在 spawn_blocking 里执行。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ws_proto::wire::ids::EdidHash;
use ws_proto::wire::rpc::{ReadVcpParams, SetVcpParams, SetVcpResult};

use crate::display::{DdcBackend, DdcError, is_valid_edid_hash};

use super::RpcError;
use ws_proto::wire::rpc::{DisplayInfo, DisplayListResult};

/// 可注入时钟（测试用假钟）。
pub trait Clock: Send + Sync {
    fn now(&self) -> Instant;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

fn err(code: ws_proto::error_code::ErrorCode, message: impl Into<String>) -> RpcError {
    RpcError {
        code,
        message: message.into(),
    }
}

/// set_vcp 写入结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetVcpWrite {
    /// 实际写入了总线。
    Written,
    /// 目标值已生效，未写。
    AlreadyAtTarget,
}

/// set_vcp 内部结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetVcpOutcome {
    pub result: SetVcpResult,
    pub write: SetVcpWrite,
}

pub struct DisplayService {
    backend: Arc<dyn DdcBackend>,
    self_host_id: String,
    clock: Arc<dyn Clock>,
    last_switch: Mutex<HashMap<String, Instant>>,
}

impl DisplayService {
    pub fn new(backend: Arc<dyn DdcBackend>, self_host_id: impl Into<String>) -> Self {
        Self::with_clock(backend, self_host_id, Arc::new(SystemClock))
    }

    pub fn with_clock(
        backend: Arc<dyn DdcBackend>,
        self_host_id: impl Into<String>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            backend,
            self_host_id: self_host_id.into(),
            clock,
            last_switch: Mutex::new(HashMap::new()),
        }
    }

    fn invalid_hash() -> RpcError {
        err(
            ws_proto::error_code::ErrorCode::InvalidParams,
            "invalid edid_hash format",
        )
    }

    /// display.list：丢弃非本项目的虚拟屏（AirPlay/Sidecar）；无 edid_hash 的项保留。
    pub fn list(&self) -> Result<DisplayListResult, RpcError> {
        let displays = self.backend.list().map_err(RpcError::from)?;
        Ok(DisplayListResult {
            displays: displays
                .into_iter()
                .filter(|d| !(d.is_virtual && !d.ours))
                .map(|d| DisplayInfo {
                    edid_hash: d.edid_hash.map(EdidHash::new),
                    uuid: d.uuid,
                    connector: d.connector,
                    hpd: d.hpd.unwrap_or(false),
                    ddc_capable: d.ddc_capable,
                    is_virtual: d.is_virtual,
                })
                .collect(),
        })
    }

    /// display.read_vcp；格式非法时不触总线。
    pub fn read_vcp(&self, p: &ReadVcpParams) -> Result<ws_proto::wire::rpc::VcpValue, RpcError> {
        if !is_valid_edid_hash(p.edid_hash.as_str()) {
            return Err(Self::invalid_hash());
        }
        let value = self
            .backend
            .read_vcp(p.edid_hash.as_str(), p.code)
            .map_err(RpcError::from)?;
        Ok(ws_proto::wire::rpc::VcpValue {
            value: value.value,
            max: value.max,
        })
    }

    /// display.set_vcp：CAS + 冷却；整个调用持有 last_switch 锁串行化。
    /// 返回是否真正写入总线（Written）或目标值已生效（AlreadyAtTarget）。
    pub fn set_vcp(&self, p: &SetVcpParams) -> Result<SetVcpOutcome, RpcError> {
        use ws_proto::error_code::ErrorCode;
        let mut last_switch = self
            .last_switch
            .lock()
            .expect("display cooldown mutex poisoned");
        let hash = p.edid_hash.as_str();
        if !is_valid_edid_hash(hash) {
            return Err(Self::invalid_hash());
        }
        if p.expected_owner != self.self_host_id {
            return Err(err(
                ErrorCode::CasMismatch,
                "expected_owner does not match the current switch owner",
            ));
        }
        let cooldown = Duration::from_secs(u64::from(p.effective_switch_cooldown_s()));
        if let Some(last) = last_switch.get(hash) {
            let now = self.clock.now();
            let elapsed = now.checked_duration_since(*last).unwrap_or(Duration::ZERO);
            if elapsed < cooldown {
                let remaining_ms = (cooldown - elapsed).as_millis();
                return Err(err(
                    ErrorCode::CooldownActive,
                    format!("display switch cooldown active, {remaining_ms}ms remaining"),
                ));
            }
        }
        match self.backend.read_vcp(hash, p.code) {
            Ok(current) if current.value == p.value => {
                // 目标值已生效：直接成功，不写、不启动冷却。
                return Ok(SetVcpOutcome {
                    result: SetVcpResult {},
                    write: SetVcpWrite::AlreadyAtTarget,
                });
            }
            Ok(_) => {}
            Err(
                e @ (DdcError::NotFound
                | DdcError::Ambiguous
                | DdcError::NotCapable(_)
                | DdcError::Unavailable(_)),
            ) => {
                return Err(RpcError::from(e));
            }
            // 读回不可靠不得阻塞切换（E13）。
            Err(DdcError::UnsupportedVcp | DdcError::InvalidReply | DdcError::Io(_)) => {}
        }
        self.backend
            .write_vcp(hash, p.code, p.value)
            .map_err(RpcError::from)?;
        last_switch.insert(hash.to_owned(), self.clock.now());
        Ok(SetVcpOutcome {
            result: SetVcpResult {},
            write: SetVcpWrite::Written,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::{DisplayInfo, VcpValue};
    use std::sync::Mutex as StdMutex;

    const HASH: &str = "xmi27a1-9a5e19b758511d6b";

    struct FakeDdc {
        reads: StdMutex<Vec<(String, u8)>>,
        writes: StdMutex<Vec<(String, u8, u16)>>,
        current: StdMutex<u16>,
        read_error: StdMutex<Option<DdcError>>,
        write_error: StdMutex<Option<DdcError>>,
        displays: Vec<DisplayInfo>,
    }

    impl FakeDdc {
        fn new() -> Self {
            Self {
                reads: StdMutex::new(Vec::new()),
                writes: StdMutex::new(Vec::new()),
                current: StdMutex::new(17),
                read_error: StdMutex::new(None),
                write_error: StdMutex::new(None),
                displays: Vec::new(),
            }
        }

        fn read_count(&self) -> usize {
            self.reads.lock().unwrap().len()
        }

        fn write_count(&self) -> usize {
            self.writes.lock().unwrap().len()
        }

        fn set_read(&self, result: Result<VcpValue, DdcError>) {
            match result {
                Ok(v) => {
                    *self.current.lock().unwrap() = v.value;
                    *self.read_error.lock().unwrap() = None;
                }
                Err(e) => *self.read_error.lock().unwrap() = Some(e),
            }
        }
    }

    impl DdcBackend for FakeDdc {
        fn list(&self) -> Result<Vec<DisplayInfo>, DdcError> {
            Ok(self.displays.clone())
        }

        fn read_vcp(&self, edid_hash: &str, code: u8) -> Result<VcpValue, DdcError> {
            self.reads
                .lock()
                .unwrap()
                .push((edid_hash.to_owned(), code));
            if let Some(e) = self.read_error.lock().unwrap().clone() {
                return Err(e);
            }
            Ok(VcpValue {
                value: *self.current.lock().unwrap(),
                max: 22,
            })
        }

        fn write_vcp(&self, edid_hash: &str, code: u8, value: u16) -> Result<(), DdcError> {
            self.writes
                .lock()
                .unwrap()
                .push((edid_hash.to_owned(), code, value));
            if let Some(e) = self.write_error.lock().unwrap().clone() {
                return Err(e);
            }
            *self.current.lock().unwrap() = value;
            Ok(())
        }
    }

    struct FakeClock {
        base: Instant,
        offset: StdMutex<Duration>,
    }

    impl FakeClock {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                base: Instant::now(),
                offset: StdMutex::new(Duration::ZERO),
            })
        }

        fn advance(&self, delta: Duration) {
            *self.offset.lock().unwrap() += delta;
        }
    }

    impl Clock for FakeClock {
        fn now(&self) -> Instant {
            self.base + *self.offset.lock().unwrap()
        }
    }

    fn params(hash: &str, code: u8, value: u16, owner: &str) -> SetVcpParams {
        SetVcpParams {
            edid_hash: EdidHash::new(hash),
            code,
            value,
            expected_owner: owner.to_owned(),
            switch_cooldown_s: None,
        }
    }

    fn params_cooldown(
        hash: &str,
        code: u8,
        value: u16,
        owner: &str,
        cooldown: u32,
    ) -> SetVcpParams {
        SetVcpParams {
            switch_cooldown_s: Some(cooldown),
            ..params(hash, code, value, owner)
        }
    }

    fn read_params(hash: &str, code: u8) -> ReadVcpParams {
        ReadVcpParams {
            edid_hash: EdidHash::new(hash),
            code,
        }
    }

    fn fixture() -> (Arc<FakeDdc>, Arc<FakeClock>, DisplayService) {
        let ddc = Arc::new(FakeDdc::new());
        let clock = FakeClock::new();
        let service = DisplayService::with_clock(ddc.clone(), "host-a", clock.clone());
        (ddc, clock, service)
    }

    use ws_proto::error_code::ErrorCode;

    #[test]
    fn cas_mismatch_no_bus_access() {
        let (ddc, _clock, service) = fixture();
        let e = service
            .set_vcp(&params(HASH, 0x60, 17, "host-b"))
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::CasMismatch);
        assert_eq!(ddc.read_count(), 0);
        assert_eq!(ddc.write_count(), 0);
    }

    #[test]
    fn bad_edid_hash_no_bus_access() {
        let (ddc, _clock, service) = fixture();
        for hash in [
            "XMI27A1-9a5e19b758511d6b",
            "xmi27a1",
            "xmi27a1-9a5e19b758511d6Z",
        ] {
            let e = service
                .set_vcp(&params(hash, 0x60, 17, "host-a"))
                .unwrap_err();
            assert_eq!(e.code, ErrorCode::InvalidParams, "{hash}");
            let e = service.read_vcp(&read_params(hash, 0x10)).unwrap_err();
            assert_eq!(e.code, ErrorCode::InvalidParams, "{hash}");
        }
        assert_eq!(ddc.read_count(), 0);
        assert_eq!(ddc.write_count(), 0);
    }

    #[test]
    fn cooldown_blocks_and_expires() {
        let (ddc, clock, service) = fixture();
        // 当前值 17，写 15 → 第一次切换成功。
        service.set_vcp(&params(HASH, 0x60, 15, "host-a")).unwrap();
        assert_eq!(ddc.write_count(), 1);
        // 3 秒时缺省冷却（4 秒）仍拒绝，无额外总线写。
        clock.advance(Duration::from_secs(3));
        let e = service
            .set_vcp(&params(HASH, 0x60, 17, "host-a"))
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::CooldownActive);
        assert!(e.message.contains("ms remaining"), "{}", e.message);
        assert_eq!(ddc.write_count(), 1);
        // 4 秒整允许。
        clock.advance(Duration::from_secs(1));
        service.set_vcp(&params(HASH, 0x60, 17, "host-a")).unwrap();
        assert_eq!(ddc.write_count(), 2);
    }

    #[test]
    fn cooldown_from_current_request() {
        let (ddc, clock, service) = fixture();
        service.set_vcp(&params(HASH, 0x60, 15, "host-a")).unwrap();
        assert_eq!(ddc.write_count(), 1);
        // Some(1)：1 秒即允许。
        clock.advance(Duration::from_secs(1));
        service
            .set_vcp(&params_cooldown(HASH, 0x60, 17, "host-a", 1))
            .unwrap();
        assert_eq!(ddc.write_count(), 2);
        // Some(0)：无冷却，立即再写。
        service
            .set_vcp(&params_cooldown(HASH, 0x60, 15, "host-a", 0))
            .unwrap();
        assert_eq!(ddc.write_count(), 3);
    }

    #[test]
    fn same_value_no_write_no_cooldown() {
        let (ddc, _clock, service) = fixture();
        // 当前值已是 17。
        service.set_vcp(&params(HASH, 0x60, 17, "host-a")).unwrap();
        assert_eq!(ddc.write_count(), 0);
        // 冷却未启动：立即写一个不同值可以成功。
        service.set_vcp(&params(HASH, 0x60, 15, "host-a")).unwrap();
        assert_eq!(ddc.write_count(), 1);
    }

    #[test]
    fn unreliable_readback_still_writes() {
        let (ddc, _clock, service) = fixture();
        ddc.set_read(Err(DdcError::InvalidReply));
        service.set_vcp(&params(HASH, 0x60, 17, "host-a")).unwrap();
        assert_eq!(ddc.write_count(), 1);
    }

    #[test]
    fn not_capable_blocks_write() {
        let (ddc, _clock, service) = fixture();
        ddc.set_read(Err(DdcError::NotCapable("no path".to_owned())));
        let e = service
            .set_vcp(&params(HASH, 0x60, 17, "host-a"))
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::NotSupported);
        assert_eq!(ddc.write_count(), 0);
    }

    #[test]
    fn read_vcp_mapping() {
        let (ddc, _clock, service) = fixture();
        let out = service.read_vcp(&read_params(HASH, 0x10)).unwrap();
        assert_eq!(out.value, 17);
        assert_eq!(out.max, 22);
        ddc.set_read(Err(DdcError::NotFound));
        assert_eq!(
            service.read_vcp(&read_params(HASH, 0x10)).unwrap_err().code,
            ErrorCode::InvalidParams
        );
    }

    #[test]
    fn list_filters_foreign_virtual_and_maps_options() {
        let physical = DisplayInfo {
            platform_id: "cg:3".to_owned(),
            edid_hash: Some(HASH.to_owned()),
            uuid: Some("uuid-x".to_owned()),
            name: Some("Mi Monitor".to_owned()),
            connector: Some("HDMI".to_owned()),
            hpd: Some(true),
            is_main: Some(true),
            is_virtual: false,
            ours: false,
            ddc_capable: true,
            ddc_note: None,
        };
        let airplay = DisplayInfo {
            is_virtual: true,
            ours: false,
            ..physical.clone()
        };
        let ours_virtual = DisplayInfo {
            is_virtual: true,
            ours: true,
            hpd: None,
            edid_hash: None,
            uuid: None,
            connector: None,
            ..physical.clone()
        };
        let ddc = Arc::new(FakeDdc {
            displays: vec![physical, airplay, ours_virtual],
            ..FakeDdc::new()
        });
        let service = DisplayService::new(ddc, "host-a");
        let out = service.list().unwrap();
        assert_eq!(out.displays.len(), 2);
        assert!(!out.displays[0].is_virtual);
        assert_eq!(out.displays[0].edid_hash.as_ref().unwrap().as_str(), HASH);
        assert!(out.displays[0].hpd);
        assert!(out.displays[1].is_virtual);
        // hpd 缺省为 false；无 edid_hash/uuid/connector 的虚拟屏条目保留、字段省略。
        assert!(!out.displays[1].hpd);
        assert_eq!(out.displays[1].edid_hash, None);
        assert_eq!(out.displays[1].uuid, None);
        assert_eq!(out.displays[1].connector, None);
    }
}
