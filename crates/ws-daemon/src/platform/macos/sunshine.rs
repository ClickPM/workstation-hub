//! macOS Sunshine.app host 适配器；官方 Notarized 安装，绝不重签。

use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use crate::sunshine::creds::AdminCredentials;
use crate::sunshine::install::{InstallError, InstallInfo, InstallProvenance, parse_spctl};
use crate::sunshine::{HostError, SunshineHost};

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProcessIdentity {
    pid: i32,
    exe: String,
    start_sec: u64,
    start_usec: u64,
}

fn proc_start_time(pid: i32) -> Option<(u64, u64)> {
    let mut info: libc::proc_bsdinfo = unsafe {
        // SAFETY: proc_bsdinfo 是 C POD 结构体，全零初始化有效。
        std::mem::zeroed()
    };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: info 缓冲区对 size 字节可写且对齐；proc_pidinfo 只写入最多 size 字节。
    let ret = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size,
        )
    };
    if ret < size {
        return None;
    }
    Some((info.pbi_start_tvsec, info.pbi_start_tvusec))
}

fn process_identity(pid: i32) -> Option<ProcessIdentity> {
    let before = proc_start_time(pid)?;
    let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: buf 对 PROC_PIDPATHINFO_MAXSIZE 字节可写；proc_pidpath 不越界并返回长度或错误。
    let len = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    if len <= 0 {
        return None;
    }
    // 读路径后再核对一次启动时间，确保路径与启动时间属于同一个进程实例。
    let after = proc_start_time(pid)?;
    if before != after {
        return None;
    }
    buf.truncate(len as usize);
    Some(ProcessIdentity {
        pid,
        exe: String::from_utf8_lossy(&buf).into_owned(),
        start_sec: before.0,
        start_usec: before.1,
    })
}

/// 终止已匹配身份的进程；返回是否发送过 SIGKILL。
fn terminate_matching_processes(
    targets: &[ProcessIdentity],
    timeout: Duration,
    poll_interval: Duration,
    mut inspect: impl FnMut(i32) -> Option<ProcessIdentity>,
    mut send_signal: impl FnMut(i32, libc::c_int),
) -> bool {
    if targets.is_empty() {
        return false;
    }
    for target in targets {
        if inspect(target.pid).as_ref() == Some(target) {
            send_signal(target.pid, libc::SIGTERM);
        }
    }
    let deadline = Instant::now() + timeout;
    loop {
        let alive: Vec<&ProcessIdentity> = targets
            .iter()
            .filter(|t| inspect(t.pid).as_ref() == Some(*t))
            .collect();
        if alive.is_empty() {
            return false;
        }
        if Instant::now() >= deadline {
            let mut killed = false;
            for t in alive {
                if inspect(t.pid).as_ref() == Some(t) {
                    send_signal(t.pid, libc::SIGKILL);
                    killed = true;
                }
            }
            return killed;
        }
        std::thread::sleep(poll_interval);
    }
}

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

    fn running_processes(&self) -> Vec<ProcessIdentity> {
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
            if let Some(ident) = process_identity(pid)
                && ident.exe == exe
            {
                out.push(ident);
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

    fn is_running(&self) -> bool {
        !self.running_processes().is_empty()
    }

    fn set_credentials(&self, credentials: &AdminCredentials) -> Result<(), HostError> {
        crate::sunshine::creds::run_set_credentials(&self.exe(), credentials)
    }

    fn restart(&self) -> Result<(), HostError> {
        let targets = self.running_processes();
        let killed = terminate_matching_processes(
            &targets,
            Duration::from_secs(10),
            Duration::from_millis(100),
            process_identity,
            |pid, sig| {
                // SAFETY: 每次发送信号前已核对进程路径与启动时间匹配目标 Sunshine 实例；无内存安全前置条件。
                unsafe { libc::kill(pid, sig) };
            },
        );
        if killed {
            std::thread::sleep(Duration::from_secs(2));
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

#[cfg(test)]
mod tests {
    use super::*;

    fn target(pid: i32) -> ProcessIdentity {
        ProcessIdentity {
            pid,
            exe: "/Applications/Sunshine.app/Contents/MacOS/Sunshine".to_owned(),
            start_sec: 1_700_000_000,
            start_usec: 123_456,
        }
    }

    // (review-2 #10) PID 在 SIGTERM 之前就被复用 ⇒ 任何信号都不发。
    #[test]
    fn pid_reused_before_sigterm_sends_no_signal() {
        let orig = target(4242);
        let reused = ProcessIdentity {
            pid: 4242,
            exe: "/usr/bin/other".to_owned(),
            start_sec: 1_700_000_005,
            start_usec: 1,
        };
        let mut signals = Vec::new();
        let killed = terminate_matching_processes(
            std::slice::from_ref(&orig),
            Duration::from_millis(20),
            Duration::from_millis(5),
            |_| Some(reused.clone()),
            |pid, sig| signals.push((pid, sig)),
        );
        assert!(!killed);
        assert!(
            signals.is_empty(),
            "reused PID must receive no signals, got {signals:?}"
        );
    }

    // (review-2 #10) PID 在 SIGTERM 之后被同路径新进程或别的进程复用 ⇒ 视为原进程已退出，不发 SIGKILL。
    #[test]
    fn pid_reused_after_sigterm_sends_no_sigkill() {
        let orig = target(4243);
        let reused_same_exe_new_start = ProcessIdentity {
            pid: 4243,
            exe: orig.exe.clone(),
            start_sec: orig.start_sec + 1,
            start_usec: 0,
        };
        let mut calls = 0usize;
        let mut signals = Vec::new();
        let killed = terminate_matching_processes(
            std::slice::from_ref(&orig),
            Duration::from_millis(20),
            Duration::from_millis(5),
            |_| {
                calls += 1;
                if calls == 1 {
                    Some(orig.clone())
                } else {
                    Some(reused_same_exe_new_start.clone())
                }
            },
            |pid, sig| signals.push((pid, sig)),
        );
        assert!(!killed);
        assert_eq!(
            signals,
            vec![(4243, libc::SIGTERM)],
            "reused PID after SIGTERM must not receive SIGKILL"
        );
    }

    #[test]
    fn same_process_past_deadline_receives_sigkill() {
        let orig = target(4244);
        let mut signals = Vec::new();
        let killed = terminate_matching_processes(
            std::slice::from_ref(&orig),
            Duration::from_millis(15),
            Duration::from_millis(5),
            |_| Some(orig.clone()),
            |pid, sig| signals.push((pid, sig)),
        );
        assert!(killed);
        assert_eq!(signals, vec![(4244, libc::SIGTERM), (4244, libc::SIGKILL)]);
    }

    #[test]
    fn process_identity_reads_current_process_stably() {
        let pid = std::process::id() as i32;
        let a = process_identity(pid).expect("current process identity must be readable");
        let b = process_identity(pid).expect("current process identity must be readable");
        assert_eq!(a, b);
        assert!(!a.exe.is_empty());
        assert!(a.start_sec > 0);
    }
}
