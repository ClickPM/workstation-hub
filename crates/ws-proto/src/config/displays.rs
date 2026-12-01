//! `displays.toml` Schema。

use super::{ConfigError, invalid, parse_and_validate};
use crate::wire::ids::EdidHash;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

fn default_switch_cooldown_s() -> u32 {
    crate::wire::rpc::DEFAULT_SWITCH_COOLDOWN_S
}

/// 显示器接入模式。
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MonitorMode {
    /// 主控独占。
    MasterAttached,
    /// 服务端独占。
    ServerAttached,
    /// 多输入共享。
    SharedMultiInput,
}

/// VCP 读回可靠性。
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VcpReadback {
    /// 仅本机是当前输入源时读回可靠。
    ActiveOnly,
    /// 读回不可靠，不参与 owner 推导。
    Unreliable,
}

/// 切走输入后 HPD 行为。
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HpdOnSwitchAway {
    /// HPD 保持。
    Kept,
    /// HPD 掉线。
    Dropped,
}

/// 一个显示器输入与主机的映射。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct InputConfig {
    /// 该输入连接的主机 id。
    pub host_id: String,
    /// 显示器外壳或 OSD 的输入名。
    pub port_label: String,
    /// 输入选择 VCP code。
    pub vcp_code: u8,
    /// 该输入对应 VCP value。
    pub vcp_value: u16,
    /// 该输入的读回可靠性。
    pub vcp_readback: VcpReadback,
    /// 切走后 HPD 行为。
    pub hpd_on_switch_away: HpdOnSwitchAway,
}

/// 一台显示器。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MonitorConfig {
    /// 全表唯一显示器 id。
    pub id: String,
    /// 显示名。
    pub label: String,
    /// 接入模式。
    pub mode: MonitorMode,
    /// EDID 文本标识；与线协议 `EdidHash` 同值。
    pub edid_hash: EdidHash,
    /// 内置 USB Hub 的 VID/PID 文本。
    #[serde(default)]
    pub usb_hub_vid_pid: Option<String>,
    /// 信号丢失时是否自动扫描输入。
    #[serde(default)]
    pub auto_input_scan: bool,
    /// 输入切换冷却秒数。
    #[serde(default = "default_switch_cooldown_s")]
    pub switch_cooldown_s: u32,
    /// 输入映射。
    pub inputs: Vec<InputConfig>,
}

/// `displays.toml` 顶层结构。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DisplaysFile {
    /// 显示器列表。
    #[serde(default)]
    pub monitors: Vec<MonitorConfig>,
}

impl DisplaysFile {
    /// 解析并校验 TOML 文本。
    pub fn from_toml_str(input: &str) -> Result<Self, ConfigError> {
        parse_and_validate(input, Self::validate)
    }

    pub(crate) fn validate(&self) -> Vec<ConfigError> {
        let mut errors = Vec::new();
        let mut monitor_ids = HashSet::new();
        for (mi, monitor) in self.monitors.iter().enumerate() {
            let mp = format!("monitors[{mi}]");
            if !monitor_ids.insert(monitor.id.as_str()) {
                errors.push(invalid(format!("{mp}.id"), "duplicate monitor id"));
            }
            let mut host_ids = HashSet::new();
            for (ii, input) in monitor.inputs.iter().enumerate() {
                if !host_ids.insert(input.host_id.as_str()) {
                    errors.push(invalid(
                        format!("{mp}.inputs[{ii}].host_id"),
                        "duplicate host_id in monitor",
                    ));
                }
            }
        }
        errors
    }
}
