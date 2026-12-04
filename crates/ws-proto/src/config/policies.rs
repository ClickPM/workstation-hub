//! `policies.toml` Schema。

use super::{ConfigError, invalid, parse_and_validate};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// 策略触发器。
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Trigger {
    /// 主控 USB Hub 到达。
    MasterUsbArrived,
    /// 主控显示器关闭。
    MasterDisplayOff,
    /// 主控会话解锁。
    MasterSessionUnlocked,
    /// 主控会话锁定。
    MasterSessionLocked,
    /// 主控合盖（Win32 GUID_LIDSWITCH_STATE_CHANGE）。
    MasterLidClosed,
}

/// 策略中的投递语义。
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PolicyDelivery {
    /// 至少一次。
    AtLeastOnce,
    /// 至多一次。
    AtMostOnce,
}

/// 策略动作。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    /// 通过 DDC 切换显示器输入。
    DdcSwitch {
        /// 显示器 id。
        monitor_id: String,
        /// 目标主机 id。
        target_host: String,
    },
    /// 熄灭远端显示器。
    DisplaySleep {
        /// 目标主机 id。
        host: String,
    },
    /// 唤醒远端显示器。
    DisplayWake {
        /// 目标主机 id。
        host: String,
    },
    /// 执行自定义 hook。
    CustomHook {
        /// 目标主机 id。
        host: String,
        /// hook 名。
        name: String,
        /// 投递语义，必须是 `at_most_once`。
        delivery: PolicyDelivery,
    },
}

/// 一条策略规则。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// 全表唯一规则 id。
    pub id: String,
    /// 触发器。
    pub trigger: Trigger,
    /// 是否启用；省略时普通规则默认为启用，含 `display_sleep` 的规则默认禁用。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// USB 触发器的 VID/PID 匹配文本。
    #[serde(default)]
    pub match_vid_pid: Option<String>,
    /// 触发合并毫秒数。
    #[serde(default)]
    pub coalesce_ms: Option<u64>,
    /// 动作列表，不能为空。
    pub actions: Vec<Action>,
}

/// `policies.toml` 顶层结构。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PoliciesFile {
    /// 规则列表。
    #[serde(default)]
    pub rules: Vec<Rule>,
}

impl Rule {
    /// 计算规则有效启用状态：普通规则缺省启用；任何含 `display_sleep` 动作的规则缺省禁用。
    pub fn effective_enabled(&self) -> bool {
        self.enabled.unwrap_or_else(|| {
            !self
                .actions
                .iter()
                .any(|action| matches!(action, Action::DisplaySleep { .. }))
        })
    }
}

impl PoliciesFile {
    /// 解析并校验 TOML 文本。
    pub fn from_toml_str(input: &str) -> Result<Self, ConfigError> {
        parse_and_validate(input, Self::validate)
    }

    /// 序列化为 TOML 文本。
    pub fn to_toml_string(&self) -> Result<String, toml::ser::Error> {
        toml::to_string_pretty(self)
    }

    pub(crate) fn validate(&self) -> Vec<ConfigError> {
        let mut errors = Vec::new();
        let mut ids = HashSet::new();
        for (ri, rule) in self.rules.iter().enumerate() {
            let rp = format!("rules[{ri}]");
            if !ids.insert(rule.id.as_str()) {
                errors.push(invalid(format!("{rp}.id"), "duplicate rule id"));
            }
            if rule.actions.is_empty() {
                errors.push(invalid(format!("{rp}.actions"), "must not be empty"));
            }
            for (ai, action) in rule.actions.iter().enumerate() {
                if let Action::CustomHook { delivery, .. } = action
                    && *delivery != PolicyDelivery::AtMostOnce
                {
                    errors.push(invalid(
                        format!("{rp}.actions[{ai}].delivery"),
                        "custom_hook requires at_most_once",
                    ));
                }
            }
        }
        errors
    }
}
