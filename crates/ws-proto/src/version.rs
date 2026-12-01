//! API revision 区间协商。

/// 当前实现支持的 API revision。
pub const API_REVISION: u32 = 1;

/// 当前实现兼容的最低 API revision。
pub const API_MIN_REVISION: u32 = 1;

/// 一端声明的 API revision 兼容区间。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RevisionRange {
    /// 本端当前实现的 revision。
    pub api_revision: u32,
    /// 本端兼容的最低 revision。
    pub api_min_revision: u32,
}

impl RevisionRange {
    /// 构造当前实现的兼容区间。
    pub fn current() -> Self {
        Self {
            api_revision: API_REVISION,
            api_min_revision: API_MIN_REVISION,
        }
    }
}

/// 两端 revision 区间不相交。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionMismatch {
    /// 本端区间。
    pub local: RevisionRange,
    /// 对端区间。
    pub peer: RevisionRange,
}

impl VersionMismatch {
    /// 返回应升级哪一侧以及所需最低 revision。
    pub fn upgrade_hint(&self) -> String {
        if self.local.api_revision < self.peer.api_min_revision {
            format!(
                "本端过旧，请升级 ws-agent / ws-daemon 至支持 api_revision ≥ {}",
                self.peer.api_min_revision
            )
        } else {
            format!(
                "对端过旧，请升级对端 ws-agent / ws-daemon 至支持 api_revision ≥ {}",
                self.local.api_min_revision
            )
        }
    }
}

impl core::fmt::Display for VersionMismatch {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "{}；本端区间 [{}, {}]，对端区间 [{}, {}]",
            self.upgrade_hint(),
            self.local.api_min_revision,
            self.local.api_revision,
            self.peer.api_min_revision,
            self.peer.api_revision
        )
    }
}

impl std::error::Error for VersionMismatch {}

/// 协商两端兼容的 revision；兼容结果为两边当前 revision 的较小值。
pub fn negotiate(local: RevisionRange, peer: RevisionRange) -> Result<u32, VersionMismatch> {
    if local.api_revision >= peer.api_min_revision && peer.api_revision >= local.api_min_revision {
        Ok(local.api_revision.min(peer.api_revision))
    } else {
        Err(VersionMismatch { local, peer })
    }
}
