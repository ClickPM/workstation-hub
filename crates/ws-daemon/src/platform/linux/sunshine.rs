//! Arch Linux Sunshine host 适配器。

use std::path::PathBuf;
use std::process::Command;

use crate::sunshine::creds::AdminCredentials;
use crate::sunshine::install::{InstallError, InstallInfo, InstallProvenance};
use crate::sunshine::{HostError, SunshineHost};

#[derive(Debug, Clone)]
pub struct LinuxSunshineHost {
    pub exe: PathBuf,
    pub unit: String,
}

impl Default for LinuxSunshineHost {
    fn default() -> Self {
        Self {
            exe: PathBuf::from("/usr/bin/sunshine"),
            unit: "app-dev.lizardbyte.app.Sunshine.service".to_owned(),
        }
    }
}

impl SunshineHost for LinuxSunshineHost {
    fn verify_install(&self) -> Result<InstallInfo, InstallError> {
        if !self.exe.exists() {
            return Err(InstallError::InvalidInstall(format!(
                "{} does not exist",
                self.exe.display()
            )));
        }
        let output = Command::new("/usr/bin/pacman")
            .env("LANG", "C")
            .arg("-Q")
            .arg("sunshine")
            .output()
            .map_err(|e| InstallError::InvalidInstall(format!("pacman query failed: {e}")))?;
        if !output.status.success() {
            return Err(InstallError::InvalidInstall(
                "pacman package sunshine is not installed".to_owned(),
            ));
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let package_version = text
            .split_whitespace()
            .nth(1)
            .ok_or_else(|| InstallError::InvalidInstall("unexpected pacman output".to_owned()))?
            .to_owned();
        let version = package_version
            .split_once('-')
            .map(|(v, _)| v)
            .unwrap_or(&package_version)
            .to_owned();
        Ok(InstallInfo {
            version,
            path: self.exe.clone(),
            provenance: InstallProvenance::PacmanPackage {
                package_version,
                origin_verified: false,
            },
        })
    }

    fn is_running(&self) -> bool {
        crate::platform::run_command_with_timeout(
            "/usr/bin/systemctl",
            &["--user", "is-active", "--quiet", &self.unit],
            crate::platform::PROBE_COMMAND_TIMEOUT,
        )
        .is_ok_and(|out| out.status.success())
    }

    fn set_credentials(&self, credentials: &AdminCredentials) -> Result<(), HostError> {
        crate::sunshine::creds::run_set_credentials(&self.exe, credentials)
    }

    fn restart(&self) -> Result<(), HostError> {
        let status = Command::new("/usr/bin/systemctl")
            .arg("--user")
            .arg("restart")
            .arg(&self.unit)
            .status()
            .map_err(|e| HostError::Command(format!("systemctl spawn failed: {e}")))?;
        if status.success() {
            Ok(())
        } else {
            Err(HostError::Command(format!(
                "systemctl --user restart exited with {status}"
            )))
        }
    }
}
