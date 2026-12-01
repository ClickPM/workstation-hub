//! Sunshine 安装来源与版本检查。永远不调用 codesign、不重签 Sunshine（规则 5）。

use std::cmp::Ordering;
use std::path::PathBuf;

use serde::Deserialize;
use thiserror::Error;

const PINS_JSON: &str = include_str!("../../../../pins/upstream.json");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedSunshine {
    pub version: String,
    pub channel: String,
    pub macos_team_id: String,
    pub macos_resign: bool,
}

#[derive(Deserialize)]
struct Pins {
    sunshine: PinsSunshine,
}

#[derive(Deserialize)]
struct PinsSunshine {
    version: String,
    channel: String,
    macos_team_id: String,
    macos_resign: bool,
}

/// 读取 pins/upstream.json 中的 Sunshine 钉版信息。
pub fn pinned() -> Result<PinnedSunshine, InstallError> {
    let pins: Pins =
        serde_json::from_str(PINS_JSON).map_err(|e| InstallError::Pins(e.to_string()))?;
    Ok(PinnedSunshine {
        version: pins.sunshine.version,
        channel: pins.sunshine.channel,
        macos_team_id: pins.sunshine.macos_team_id,
        macos_resign: pins.sunshine.macos_resign,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SunVersion {
    pub a: u64,
    pub b: u64,
    pub c: u64,
}

impl SunVersion {
    /// 接受 `v2026.1128.53041`、`2026.1128.53041`、`2026.1128.53041-1`。
    pub fn parse(value: &str) -> Option<Self> {
        let no_v = value.strip_prefix('v').unwrap_or(value);
        let core = no_v.split_once('-').map(|(core, _)| core).unwrap_or(no_v);
        let parts: Vec<_> = core.split('.').collect();
        if parts.len() != 3 {
            return None;
        }
        Some(Self {
            a: parts[0].parse().ok()?,
            b: parts[1].parse().ok()?,
            c: parts[2].parse().ok()?,
        })
    }
}

impl Ord for SunVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.a, self.b, self.c).cmp(&(other.a, other.b, other.c))
    }
}

impl PartialOrd for SunVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallProvenance {
    MacNotarized {
        team_id: String,
    },
    PacmanPackage {
        package_version: String,
        origin_verified: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallInfo {
    pub version: String,
    pub path: PathBuf,
    pub provenance: InstallProvenance,
}

#[derive(Debug, Error)]
pub enum InstallError {
    #[error("pins decode error: {0}")]
    Pins(String),
    #[error("Sunshine not installed or invalid: {0}")]
    InvalidInstall(String),
    #[error("Sunshine version too old: installed {installed}, pinned {pinned}")]
    TooOld { installed: String, pinned: String },
    #[error("unsupported Sunshine channel: {0}")]
    UnsupportedChannel(String),
    #[error("Sunshine version is unparsable: {0}")]
    UnparsableVersion(String),
}

/// 钉版 channel 目前只定义 prerelease；安装版本必须 >= pins。
pub fn check_version(installed: &str, pinned: &PinnedSunshine) -> Result<(), InstallError> {
    if pinned.channel != "prerelease" {
        return Err(InstallError::UnsupportedChannel(pinned.channel.clone()));
    }
    let installed_v = SunVersion::parse(installed)
        .ok_or_else(|| InstallError::UnparsableVersion(installed.to_owned()))?;
    let pinned_v = SunVersion::parse(&pinned.version)
        .ok_or_else(|| InstallError::UnparsableVersion(pinned.version.clone()))?;
    if installed_v >= pinned_v {
        Ok(())
    } else {
        Err(InstallError::TooOld {
            installed: installed.to_owned(),
            pinned: pinned.version.clone(),
        })
    }
}

/// 解析 spctl 输出：必须 accepted、Notarized Developer ID，且 Team ID 匹配。
pub fn parse_spctl(output: &str, expected_team: &str) -> Result<String, InstallError> {
    if !output.contains(": accepted") {
        return Err(InstallError::InvalidInstall(
            "spctl did not accept application".to_owned(),
        ));
    }
    if !output
        .lines()
        .any(|line| line.trim() == "source=Notarized Developer ID")
    {
        return Err(InstallError::InvalidInstall(
            "application is not a notarized Developer ID build".to_owned(),
        ));
    }
    let origin = output
        .lines()
        .find_map(|line| line.trim().strip_prefix("origin="))
        .ok_or_else(|| InstallError::InvalidInstall("spctl output lacks origin".to_owned()))?;
    let team = origin
        .rsplit_once('(')
        .and_then(|(_, rest)| rest.strip_suffix(')'))
        .ok_or_else(|| InstallError::InvalidInstall("spctl origin lacks team id".to_owned()))?;
    if team != expected_team {
        return Err(InstallError::InvalidInstall(
            "unexpected Developer ID team".to_owned(),
        ));
    }
    Ok(team.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_parse_forms() {
        assert_eq!(
            SunVersion::parse("v2026.1128.53041"),
            Some(SunVersion {
                a: 2026,
                b: 1128,
                c: 53041
            })
        );
        assert_eq!(
            SunVersion::parse("2026.1128.53041"),
            Some(SunVersion {
                a: 2026,
                b: 1128,
                c: 53041
            })
        );
        assert_eq!(
            SunVersion::parse("2026.1128.53041-1"),
            Some(SunVersion {
                a: 2026,
                b: 1128,
                c: 53041
            })
        );
        assert_eq!(SunVersion::parse("2026.1"), None);
        assert_eq!(SunVersion::parse("x.y.z"), None);
    }

    #[test]
    fn check_version_accepts_equal_or_newer() {
        let p = pinned().unwrap();
        assert_eq!(p.channel, "prerelease");
        check_version("2026.1128.53041", &p).unwrap();
        check_version("2026.1128.53042-1", &p).unwrap();
        assert!(matches!(
            check_version("2026.1128.53040", &p),
            Err(InstallError::TooOld { .. })
        ));
        let mut bad = p.clone();
        bad.channel = "stable".to_owned();
        assert!(matches!(
            check_version("2026.1128.53041", &bad),
            Err(InstallError::UnsupportedChannel(_))
        ));
    }

    #[test]
    fn spctl_accepted_rejected_and_team() {
        let good = "/Applications/Sunshine.app: accepted\nsource=Notarized Developer ID\norigin=Developer ID Application: LizardByte LLC (F8XQ7XCN2R)\n";
        assert_eq!(parse_spctl(good, "F8XQ7XCN2R").unwrap(), "F8XQ7XCN2R");
        assert!(parse_spctl(good, "AAAAAAAAAA").is_err());
        assert!(
            parse_spctl(
                "/x: rejected\nsource=Notarized Developer ID\norigin=x (F8XQ7XCN2R)",
                "F8XQ7XCN2R"
            )
            .is_err()
        );
        assert!(
            parse_spctl(
                "/x: accepted\nsource=Developer ID\norigin=x (F8XQ7XCN2R)",
                "F8XQ7XCN2R"
            )
            .is_err()
        );
    }
}
