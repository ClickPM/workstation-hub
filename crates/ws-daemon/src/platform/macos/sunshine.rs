//! macOS Sunshine.app host 适配器；官方 Notarized 安装，绝不重签。

use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use crate::sunshine::creds::AdminCredentials;
use crate::sunshine::install::{InstallError, InstallInfo, InstallProvenance, parse_spctl};
use crate::sunshine::{HostError, SunshineHost};

#[derive(Debug, Clone)]
pub struct MacSunshineHost {
    pub app: PathBuf,
}

impl Default for MacSunshineHost {
    fn default() -> Self {
        Self {
            app: PathBuf::from("/Applications/Sunshine.app"),
        }
    }
}

impl MacSunshineHost {
    fn exe(&self) -> PathBuf {
        self.app.join("Contents/MacOS/Sunshine")
    }

    fn plist_value(&self, key: &str) -> Result<String, InstallError> {
        let plist = self.app.join("Contents/Info.plist");
        let output = Command::new("/usr/bin/plutil")
            .arg("-extract")
            .arg(key)
            .arg("raw")
            .arg("-o")
            .arg("-")
            .arg(&plist)
            .output()
            .map_err(|e| InstallError::InvalidInstall(format!("plutil failed: {e}")))?;
        if !output.status.success() {
            return Err(InstallError::InvalidInstall(format!(
                "plutil could not read {key}"
            )));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }

    fn running_pids(&self) -> Vec<i32> {
        let exe = self.exe().to_string_lossy().into_owned();
        // SAFETY: proc_listallpids 允许空指针查询所需数量，不访问调用方内存。
        let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        if count <= 0 {
            return Vec::new();
        }
        let capacity = count as usize + 16;
        let mut pids = vec![0i32; capacity];
        let bytes = (pids.len() * std::mem::size_of::<i32>()) as i32;
        // SAFETY: pids 缓冲区对返回长度可写且对齐；proc_listallpids 只写入最多 bytes 字节。
        let written = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
        if written <= 0 {
            return Vec::new();
        }
        let n = (written as usize).min(pids.len());
        let mut out = Vec::new();
        for pid in pids.into_iter().take(n).filter(|pid| *pid > 0) {
            let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
            // SAFETY: buf 对 PROC_PIDPATHINFO_MAXSIZE 字节可写；proc_pidpath 不越界并返回长度或错误。
            let len = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
            if len <= 0 {
                continue;
            }
            buf.truncate(len as usize);
            if String::from_utf8_lossy(&buf) == exe {
                out.push(pid);
            }
        }
        out
    }
}

impl SunshineHost for MacSunshineHost {
    fn verify_install(&self) -> Result<InstallInfo, InstallError> {
        if !self.app.exists() || !self.exe().exists() {
            return Err(InstallError::InvalidInstall(
                "Sunshine.app is not installed".to_owned(),
            ));
        }
        let identifier = self.plist_value("CFBundleIdentifier")?;
        if identifier != "dev.lizardbyte.app.Sunshine" {
            return Err(InstallError::InvalidInstall(
                "unexpected CFBundleIdentifier".to_owned(),
            ));
        }
        let version = self.plist_value("CFBundleShortVersionString")?;
        let output = Command::new("/usr/sbin/spctl")
            .arg("-a")
            .arg("-vv")
            .arg(&self.app)
            .output()
            .map_err(|e| InstallError::InvalidInstall(format!("spctl failed: {e}")))?;
        if !output.status.success() {
            return Err(InstallError::InvalidInstall(
                "spctl rejected Sunshine.app".to_owned(),
            ));
        }
        let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
        text.push_str(&String::from_utf8_lossy(&output.stderr));
        let pins = crate::sunshine::install::pinned()?;
        let team_id = parse_spctl(&text, &pins.macos_team_id)?;
        Ok(InstallInfo {
            version,
            path: self.app.clone(),
            provenance: InstallProvenance::MacNotarized { team_id },
        })
    }

    fn set_credentials(&self, credentials: &AdminCredentials) -> Result<(), HostError> {
        crate::sunshine::creds::run_set_credentials(&self.exe(), credentials)
    }

    fn restart(&self) -> Result<(), HostError> {
        let pids = self.running_pids();
        if !pids.is_empty() {
            for pid in &pids {
                // SAFETY: kill 只向已枚举为本 app 可执行文件的进程发送 SIGTERM；无内存安全前置条件。
                unsafe { libc::kill(*pid, libc::SIGTERM) };
            }
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let alive: Vec<i32> = pids
                    .iter()
                    .copied()
                    .filter(|pid| {
                        // SAFETY: kill(pid, 0) 只执行存在性 / 权限检查，不发送信号，无内存安全前置条件。
                        let result = unsafe { libc::kill(*pid, 0) };
                        result == 0
                    })
                    .collect();
                if alive.is_empty() {
                    break;
                }
                if Instant::now() >= deadline {
                    for pid in &alive {
                        // SAFETY: 只对 10 秒内仍未退出的 Sunshine 进程发送 SIGKILL；无内存安全前置条件。
                        unsafe { libc::kill(*pid, libc::SIGKILL) };
                    }
                    std::thread::sleep(Duration::from_secs(2));
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        let mut last = String::new();
        for attempt in 0..5 {
            let output = Command::new("/usr/bin/open")
                .arg("-g")
                .arg(&self.app)
                .output()
                .map_err(|e| HostError::Command(format!("open spawn failed: {e}")))?;
            if output.status.success() {
                return Ok(());
            }
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            last = format!("open exited with {}: {stderr}", output.status);
            if attempt + 1 < 5 {
                std::thread::sleep(Duration::from_millis(200));
            }
        }
        Err(HostError::Command(last))
    }
}
