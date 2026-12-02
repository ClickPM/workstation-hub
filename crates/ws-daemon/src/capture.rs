//! macOS capture target orchestration: physical main display or owned virtual display.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use objc2_core_graphics::CGMainDisplayID;
use thiserror::Error;

use crate::platform::macos::{mainloop, vdisplay};
use crate::sunshine::{self, Sunshine, SunshineHost};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureTarget {
    Physical,
    Virtual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureState {
    pub target: CaptureTarget,
    pub display_id: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConfirmState {
    /// 进程启动后尚未确认过任何状态。
    Unknown,
    Confirmed(CaptureState),
    /// 上一次 ensure 失败；即使 conf 已在目标状态也必须重新 restart+confirm。
    Dirty,
}

pub struct CaptureController<H: SunshineHost> {
    pub sunshine: Arc<Sunshine<H>>,
    pub op: tokio::sync::Mutex<()>,
    confirm_state: Mutex<ConfirmState>,
}

#[derive(Debug, Error)]
pub enum CaptureError {
    #[error(transparent)]
    Sunshine(#[from] sunshine::SunshineError),
    #[error(transparent)]
    Conf(#[from] sunshine::conf::ConfError),
    #[error(transparent)]
    MainLoop(#[from] mainloop::MainLoopError),
    #[error(transparent)]
    VirtualDisplay(#[from] vdisplay::VirtualDisplayError),
    #[error("virtual display became the main display")]
    BecameMain,
    #[error("virtual display did not come online")]
    NotOnline,
    #[error("virtual display did not go offline")]
    StillOnline,
    #[error("Sunshine display selection unconfirmed: {0}")]
    Unconfirmed(String),
}

/// 启动清理判定：当前 output_name 是本进程写入过、且对应虚拟屏已不在线时才清。
pub fn stale_owned_output_name(
    current: Option<&str>,
    recorded: Option<&str>,
    online: impl Fn(u32) -> bool,
) -> bool {
    let (Some(current), Some(recorded)) = (current, recorded) else {
        return false;
    };
    if current != recorded {
        return false;
    }
    let Ok(id) = current.parse::<u32>() else {
        return false;
    };
    !online(id)
}

fn virtual_needs_restart_and_confirm(
    created: bool,
    changed: bool,
    state: ConfirmState,
    id: u32,
) -> bool {
    created
        || changed
        || state
            != ConfirmState::Confirmed(CaptureState {
                target: CaptureTarget::Virtual,
                display_id: id,
            })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PhysicalConfirmAction {
    /// 已在当前主屏上确认且配置未改。
    AlreadyConfirmed,
    /// 配置未改但尚未确认当前主屏（首次请求或主屏编号变更）：先读日志确认，不符再重启。
    VerifyOrRestart,
    /// 配置有改、或前态为 Virtual / Dirty：必须重启并读回确认。
    RestartAndConfirm,
}

fn physical_confirm_action(changed: bool, state: ConfirmState, main: u32) -> PhysicalConfirmAction {
    if changed
        || state == ConfirmState::Dirty
        || matches!(
            state,
            ConfirmState::Confirmed(CaptureState {
                target: CaptureTarget::Virtual,
                ..
            })
        )
    {
        return PhysicalConfirmAction::RestartAndConfirm;
    }
    if state
        == ConfirmState::Confirmed(CaptureState {
            target: CaptureTarget::Physical,
            display_id: main,
        })
    {
        PhysicalConfirmAction::AlreadyConfirmed
    } else {
        PhysicalConfirmAction::VerifyOrRestart
    }
}

impl<H: SunshineHost> CaptureController<H> {
    pub fn new(sunshine: Arc<Sunshine<H>>) -> Self {
        Self {
            sunshine,
            op: tokio::sync::Mutex::new(()),
            confirm_state: Mutex::new(ConfirmState::Unknown),
        }
    }

    /// 已确认的采集状态；尚未确认或上次 ensure 失败（Dirty）时为 None。
    pub fn confirmed(&self) -> Option<CaptureState> {
        match *self
            .confirm_state
            .lock()
            .expect("capture confirm-state mutex poisoned")
        {
            ConfirmState::Confirmed(state) => Some(state),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn seed_confirmed_for_test(&self, state: CaptureState) {
        *self
            .confirm_state
            .lock()
            .expect("capture confirm-state mutex poisoned") = ConfirmState::Confirmed(state);
    }

    /// 保证 capture target；同方向重复调用不重建、不写 conf、不重启。
    pub async fn ensure(
        &self,
        target: CaptureTarget,
        spec: vdisplay::VirtualDisplaySpec,
    ) -> Result<CaptureState, CaptureError> {
        let _op = self.op.lock().await;
        let (result, next_state) = match target {
            CaptureTarget::Virtual => match self.ensure_virtual(spec).await {
                Ok(state) => (Ok(state), ConfirmState::Confirmed(state)),
                Err(err) => (Err(err), ConfirmState::Dirty),
            },
            CaptureTarget::Physical => match self.ensure_physical().await {
                Ok(state) => (Ok(state), ConfirmState::Confirmed(state)),
                Err((err, err_state)) => (Err(err), err_state),
            },
        };
        *self
            .confirm_state
            .lock()
            .expect("capture confirm-state mutex poisoned") = next_state;
        result
    }

    async fn ensure_virtual(
        &self,
        spec: vdisplay::VirtualDisplaySpec,
    ) -> Result<CaptureState, CaptureError> {
        let main_before = CGMainDisplayID();
        let (id, _uuid, created) =
            mainloop::on_main(move |mtm| vdisplay::ensure(mtm, spec)).await??;
        if CGMainDisplayID() != main_before || id == CGMainDisplayID() {
            let _ = mainloop::on_main(vdisplay::destroy).await;
            return Err(CaptureError::BecameMain);
        }
        if created && !vdisplay::wait_online(id, true, Duration::from_secs(2)).await {
            let _ = mainloop::on_main(vdisplay::destroy).await;
            return Err(CaptureError::NotOnline);
        }
        let paths = self.sunshine.paths.clone();
        let id_str = id.to_string();
        let changed = tokio::task::spawn_blocking(move || {
            sunshine::conf::record_owned_output_name(&paths, &id_str)?;
            sunshine::conf::set_output_name(&paths, Some(&id_str))
        })
        .await
        .map_err(|e| {
            CaptureError::Conf(sunshine::conf::ConfError::Io(std::io::Error::other(e)))
        })??;
        let state = CaptureState {
            target: CaptureTarget::Virtual,
            display_id: id,
        };
        let needs_confirm = {
            let confirm_state = self
                .confirm_state
                .lock()
                .expect("capture confirm-state mutex poisoned");
            virtual_needs_restart_and_confirm(created, changed, *confirm_state, id)
        };
        if needs_confirm {
            let run = self.sunshine.restart_and_wait().await?;
            sunshine::log::confirm_selected_display(&run, id)
                .map_err(|e| CaptureError::Unconfirmed(format!("{e:?}")))?;
        }
        Ok(state)
    }

    /// 验证或重启确认物理屏；失败时同时返回应写入的 ConfirmState（缺日志依据且未重启时
    /// 保持 Unknown，留给下一次请求继续走 VerifyOrRestart 而非直接重启）。
    async fn confirm_physical_selection(
        &self,
        action: PhysicalConfirmAction,
        main: u32,
    ) -> Result<(), (CaptureError, ConfirmState)> {
        match action {
            PhysicalConfirmAction::AlreadyConfirmed => Ok(()),
            PhysicalConfirmAction::VerifyOrRestart => {
                let Some(run) = self.sunshine.read_run().await else {
                    return Err((
                        CaptureError::Unconfirmed(
                            "current Sunshine run log unavailable".to_owned(),
                        ),
                        ConfirmState::Unknown,
                    ));
                };
                match sunshine::log::confirm_selected_display(&run, main) {
                    Ok(()) => Ok(()),
                    Err(sunshine::log::ConfirmError::OtherSelected(_)) => {
                        let run = self
                            .sunshine
                            .restart_and_wait()
                            .await
                            .map_err(|e| (CaptureError::from(e), ConfirmState::Dirty))?;
                        sunshine::log::confirm_selected_display(&run, main).map_err(|e| {
                            (
                                CaptureError::Unconfirmed(format!("{e:?}")),
                                ConfirmState::Dirty,
                            )
                        })
                    }
                    Err(other) => Err((
                        CaptureError::Unconfirmed(format!("{other:?}")),
                        ConfirmState::Unknown,
                    )),
                }
            }
            PhysicalConfirmAction::RestartAndConfirm => {
                let run = self
                    .sunshine
                    .restart_and_wait()
                    .await
                    .map_err(|e| (CaptureError::from(e), ConfirmState::Dirty))?;
                sunshine::log::confirm_selected_display(&run, main).map_err(|e| {
                    (
                        CaptureError::Unconfirmed(format!("{e:?}")),
                        ConfirmState::Dirty,
                    )
                })
            }
        }
    }

    async fn ensure_physical(&self) -> Result<CaptureState, (CaptureError, ConfirmState)> {
        let paths = self.sunshine.paths.clone();
        let previous_virtual =
            tokio::task::spawn_blocking(move || sunshine::conf::read_output_name(&paths))
                .await
                .map_err(|e| {
                    (
                        CaptureError::Conf(sunshine::conf::ConfError::Io(std::io::Error::other(e))),
                        ConfirmState::Dirty,
                    )
                })?
                .map_err(|e| (CaptureError::from(e), ConfirmState::Dirty))?
                .and_then(|value| value.parse::<u32>().ok());
        let destroyed = mainloop::on_main(vdisplay::destroy)
            .await
            .map_err(|e| (CaptureError::from(e), ConfirmState::Dirty))?;
        if destroyed
            && let Some(id) = previous_virtual
            && !vdisplay::wait_online(id, false, Duration::from_secs(2)).await
        {
            return Err((CaptureError::StillOnline, ConfirmState::Dirty));
        }
        let main = CGMainDisplayID();
        let paths = self.sunshine.paths.clone();
        let changed = tokio::task::spawn_blocking(move || {
            sunshine::conf::snapshot_original_output_name_if_present(&paths)?;
            let changed = sunshine::conf::set_output_name(&paths, None)?;
            sunshine::conf::clear_owned_output_name(&paths)?;
            Ok::<_, sunshine::conf::ConfError>(changed)
        })
        .await
        .map_err(|e| {
            (
                CaptureError::Conf(sunshine::conf::ConfError::Io(std::io::Error::other(e))),
                ConfirmState::Dirty,
            )
        })?
        .map_err(|e| (CaptureError::from(e), ConfirmState::Dirty))?;
        let state = CaptureState {
            target: CaptureTarget::Physical,
            display_id: main,
        };
        let action = {
            let confirm_state = self
                .confirm_state
                .lock()
                .expect("capture confirm-state mutex poisoned");
            physical_confirm_action(changed || destroyed, *confirm_state, main)
        };
        self.confirm_physical_selection(action, main).await?;
        Ok(state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn virtual_state(id: u32) -> CaptureState {
        CaptureState {
            target: CaptureTarget::Virtual,
            display_id: id,
        }
    }

    fn physical_state(id: u32) -> CaptureState {
        CaptureState {
            target: CaptureTarget::Physical,
            display_id: id,
        }
    }

    #[test]
    fn virtual_confirmation_decision() {
        assert!(virtual_needs_restart_and_confirm(
            true,
            false,
            ConfirmState::Confirmed(virtual_state(7)),
            7
        ));
        assert!(virtual_needs_restart_and_confirm(
            false,
            true,
            ConfirmState::Confirmed(virtual_state(7)),
            7
        ));
        assert!(virtual_needs_restart_and_confirm(
            false,
            false,
            ConfirmState::Unknown,
            7
        ));
        assert!(virtual_needs_restart_and_confirm(
            false,
            false,
            ConfirmState::Dirty,
            7
        ));
        assert!(virtual_needs_restart_and_confirm(
            false,
            false,
            ConfirmState::Confirmed(virtual_state(8)),
            7
        ));
        assert!(virtual_needs_restart_and_confirm(
            false,
            false,
            ConfirmState::Confirmed(physical_state(3)),
            7
        ));
        assert!(!virtual_needs_restart_and_confirm(
            false,
            false,
            ConfirmState::Confirmed(virtual_state(7)),
            7
        ));
    }

    #[test]
    fn physical_confirmation_decision() {
        assert_eq!(
            physical_confirm_action(true, ConfirmState::Unknown, 3),
            PhysicalConfirmAction::RestartAndConfirm
        );
        assert_eq!(
            physical_confirm_action(false, ConfirmState::Confirmed(virtual_state(7)), 3),
            PhysicalConfirmAction::RestartAndConfirm
        );
        // 上次失败后即使 conf 已是目标状态（changed=false）也必须重新 restart+confirm。
        assert_eq!(
            physical_confirm_action(false, ConfirmState::Dirty, 3),
            PhysicalConfirmAction::RestartAndConfirm
        );
        assert_eq!(
            physical_confirm_action(true, ConfirmState::Dirty, 3),
            PhysicalConfirmAction::RestartAndConfirm
        );
        // (review-2 #5) 首次请求（Unknown）或主屏编号变化后不得跳过确认：先读日志，不符再重启。
        assert_eq!(
            physical_confirm_action(false, ConfirmState::Unknown, 3),
            PhysicalConfirmAction::VerifyOrRestart
        );
        assert_eq!(
            physical_confirm_action(false, ConfirmState::Confirmed(physical_state(3)), 5),
            PhysicalConfirmAction::VerifyOrRestart
        );
        // 已确认同一物理主屏且 conf 未改 ⇒ 幂等跳过。
        assert_eq!(
            physical_confirm_action(false, ConfirmState::Confirmed(physical_state(3)), 3),
            PhysicalConfirmAction::AlreadyConfirmed
        );
    }

    fn log_with_selected(id: u32) -> String {
        format!(
            "[2026-12-01 01:00:00.000]: Info: Sunshine version: 2026.1128.53041 commit: abc\n\
             [2026-12-01 01:00:00.001]: Info: Currently available display devices:\n\
             [\n  {{\n    \"display_name\": \"3\"\n  }},\n  {{\n    \"display_name\": \"7\"\n  }}\n]\n\
             [2026-12-01 01:00:00.002]: Info: Configuring selected display ({id}) to stream\n\
             [2026-12-01 01:00:00.003]: Info: Starting main loop\n"
        )
    }

    struct RestartingHost {
        log_path: std::path::PathBuf,
        after_restart_id: u32,
        restarts: std::sync::atomic::AtomicUsize,
    }

    impl crate::sunshine::SunshineHost for RestartingHost {
        fn verify_install(
            &self,
        ) -> Result<crate::sunshine::install::InstallInfo, crate::sunshine::install::InstallError>
        {
            unimplemented!()
        }
        fn set_credentials(
            &self,
            _: &crate::sunshine::creds::AdminCredentials,
        ) -> Result<(), crate::sunshine::HostError> {
            unimplemented!()
        }
        fn restart(&self) -> Result<(), crate::sunshine::HostError> {
            self.restarts
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            // 原子替换以改变 inode，模拟 Sunshine 重启后新日志。
            crate::fsutil::atomic_write(
                &self.log_path,
                log_with_selected(self.after_restart_id).as_bytes(),
                0o600,
            )
            .map_err(|e| crate::sunshine::HostError::Process(e.to_string()))
        }
    }

    // (review-2 #5) 首次请求物理屏：日志里实际选中的是副屏 7 ⇒ 触发重启并确认主屏 3；
    // 日志里已选中主屏 3 ⇒ 直接确认、不重启。
    #[tokio::test]
    async fn verify_or_restart_checks_live_log_before_confirming() {
        let tmp = tempfile::tempdir().unwrap();
        let sc = tmp.path().join("sc");
        let ss = tmp.path().join("ss");
        std::fs::create_dir_all(&sc).unwrap();
        std::fs::create_dir_all(&ss).unwrap();
        let log_path = sc.join("sunshine.log");
        std::fs::write(&log_path, log_with_selected(7)).unwrap();
        let host = Arc::new(RestartingHost {
            log_path: log_path.clone(),
            after_restart_id: 3,
            restarts: std::sync::atomic::AtomicUsize::new(0),
        });
        let sunshine = Arc::new(crate::sunshine::Sunshine::new(
            crate::sunshine::SunshinePaths::with_dirs(sc, ss),
            Arc::clone(&host),
        ));
        let ctl = CaptureController::new(sunshine);

        // 1. 运行中 Sunshine 实际选中副屏 7（与主屏 3 不符）⇒ 必须重启并确认 3。
        ctl.confirm_physical_selection(PhysicalConfirmAction::VerifyOrRestart, 3)
            .await
            .unwrap();
        assert_eq!(host.restarts.load(std::sync::atomic::Ordering::SeqCst), 1);

        // 2. 现在日志已确认选中 3 ⇒ VerifyOrRestart 直接通过，不再重启。
        ctl.confirm_physical_selection(PhysicalConfirmAction::VerifyOrRestart, 3)
            .await
            .unwrap();
        assert_eq!(host.restarts.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    // (review-3 #3) 首次确认物理屏时，日志缺失（启动标记滚出 1 MiB）或缺少选择依据，
    // 不得重启 Sunshine，返回 Unconfirmed，且下一次重试继续走 VerifyOrRestart。
    #[tokio::test]
    async fn verify_or_restart_missing_log_returns_unconfirmed_without_restart() {
        let tmp = tempfile::tempdir().unwrap();
        let sc = tmp.path().join("sc");
        let ss = tmp.path().join("ss");
        std::fs::create_dir_all(&sc).unwrap();
        std::fs::create_dir_all(&ss).unwrap();
        let log_path = sc.join("sunshine.log");

        // 启动标记滚出末尾 1 MiB。
        let mut padded = log_with_selected(3);
        while padded.len() < (crate::sunshine::log::LOG_READ_CAP as usize) + 8192 {
            padded.push_str("[2026-12-01 02:00:00.000]: Info: streaming frame telemetry line\n");
        }
        std::fs::write(&log_path, padded).unwrap();

        let host = Arc::new(RestartingHost {
            log_path: log_path.clone(),
            after_restart_id: 3,
            restarts: std::sync::atomic::AtomicUsize::new(0),
        });
        let sunshine = Arc::new(crate::sunshine::Sunshine::new(
            crate::sunshine::SunshinePaths::with_dirs(sc, ss),
            Arc::clone(&host),
        ));
        let ctl = CaptureController::new(sunshine);

        let (err, next_state) = ctl
            .confirm_physical_selection(PhysicalConfirmAction::VerifyOrRestart, 3)
            .await
            .unwrap_err();
        assert!(
            matches!(err, CaptureError::Unconfirmed(_)),
            "missing log must return Unconfirmed, got {err:?}"
        );
        assert_eq!(
            next_state,
            ConfirmState::Unknown,
            "missing log must keep Unknown so retry still runs VerifyOrRestart"
        );
        assert_eq!(
            physical_confirm_action(false, next_state, 3),
            PhysicalConfirmAction::VerifyOrRestart
        );
        assert_eq!(
            host.restarts.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "missing log must not trigger Sunshine restart"
        );

        // 日志有启动标记但缺少 Configuring selected display 行 → 同样不重启、返回 Unconfirmed 并保持 Unknown。
        std::fs::write(
            &log_path,
            "[2026-12-01 01:00:00.000]: Info: Sunshine version: 2026.1128.53041 commit: abc\n\
             [2026-12-01 01:00:00.003]: Info: Starting main loop\n",
        )
        .unwrap();
        let (err, next_state) = ctl
            .confirm_physical_selection(PhysicalConfirmAction::VerifyOrRestart, 3)
            .await
            .unwrap_err();
        assert!(matches!(err, CaptureError::Unconfirmed(_)));
        assert_eq!(next_state, ConfirmState::Unknown);
        assert_eq!(host.restarts.load(std::sync::atomic::Ordering::SeqCst), 0);

        // 后续日志恢复有效证据 → 重试 VerifyOrRestart 直接确认通过、仍不重启。
        std::fs::write(&log_path, log_with_selected(3)).unwrap();
        ctl.confirm_physical_selection(PhysicalConfirmAction::VerifyOrRestart, 3)
            .await
            .unwrap();
        assert_eq!(host.restarts.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    // (review-4 #3) E2 日志样式：先试副屏 11、随后成功切回主屏 3 时，首次物理屏确认必须
    // 直接确认 3 且不重启；若最近一次选择发生捕获失败则走 Unknown 路径不重启；
    // 只有最近一次选择仍指向其他屏（7）时才重启。
    #[tokio::test]
    async fn verify_or_restart_uses_latest_selection_and_skips_restart_on_e2_fallback() {
        let tmp = tempfile::tempdir().unwrap();
        let sc = tmp.path().join("sc");
        let ss = tmp.path().join("ss");
        std::fs::create_dir_all(&sc).unwrap();
        std::fs::create_dir_all(&ss).unwrap();
        let log_path = sc.join("sunshine.log");
        let e2_log = "[2026-12-01 00:47:10.000]: Info: Sunshine version: 2026.1128.53041 commit: abc\n\
            [2026-12-01 00:47:10.001]: Info: Currently available display devices:\n\
            [\n  {\n    \"display_name\": \"3\"\n  }\n]\n\
            [2026-12-01 00:47:10.002]: Info: Starting main loop\n\
            [2026-12-01 00:47:16.100]: Info: Configuring selected display (11) to stream\n\
            [2026-12-01 00:47:17.100]: Info: Configuring selected display (11) to stream\n\
            [2026-12-01 00:47:23.753]: Info: Configuring selected display (3) to stream\n\
            [2026-12-01 00:47:23.800]: Info: SCCapture stream configured: 3840x2160 @ 60 fps\n";
        std::fs::write(&log_path, e2_log).unwrap();

        let host = Arc::new(RestartingHost {
            log_path: log_path.clone(),
            after_restart_id: 3,
            restarts: std::sync::atomic::AtomicUsize::new(0),
        });
        let sunshine = Arc::new(crate::sunshine::Sunshine::new(
            crate::sunshine::SunshinePaths::with_dirs(sc, ss),
            Arc::clone(&host),
        ));
        let ctl = CaptureController::new(sunshine);

        // 1. 先选 11、随后成功切回 3 ⇒ 不重启，直接确认为 3。
        ctl.confirm_physical_selection(PhysicalConfirmAction::VerifyOrRestart, 3)
            .await
            .unwrap();
        assert_eq!(
            host.restarts.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "E2 fallback to physical 3 must confirm without restarting Sunshine"
        );

        // 2. 最近一次选 3 但随后捕获失败（无法确认）⇒ 走 Unknown 路径，不重启。
        std::fs::write(
            &log_path,
            format!("{e2_log}[2026-12-01 00:48:00.000]: Error: Video setup failed.\n"),
        )
        .unwrap();
        let (err, next_state) = ctl
            .confirm_physical_selection(PhysicalConfirmAction::VerifyOrRestart, 3)
            .await
            .unwrap_err();
        assert!(matches!(err, CaptureError::Unconfirmed(_)));
        assert_eq!(next_state, ConfirmState::Unknown);
        assert_eq!(host.restarts.load(std::sync::atomic::Ordering::SeqCst), 0);

        // 3. 最近一次选择明确指向副屏 7 ⇒ 触发重启并确认 3。
        std::fs::write(
            &log_path,
            format!("{e2_log}[2026-12-01 00:49:00.000]: Info: Configuring selected display (7) to stream\n"),
        )
        .unwrap();
        ctl.confirm_physical_selection(PhysicalConfirmAction::VerifyOrRestart, 3)
            .await
            .unwrap();
        assert_eq!(host.restarts.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    // (review-5 #2) 枚举 3 → 选择 3 → Video setup failed. → 再次选择 3 且无后续结果：
    // 必须返回 Unconfirmed 并保持 Unknown，不触发重启；出现成功标记后直接确认且不重启。
    #[tokio::test]
    async fn verify_or_restart_same_display_retry_after_failure_does_not_confirm_or_restart() {
        let tmp = tempfile::tempdir().unwrap();
        let sc = tmp.path().join("sc");
        let ss = tmp.path().join("ss");
        std::fs::create_dir_all(&sc).unwrap();
        std::fs::create_dir_all(&ss).unwrap();
        let log_path = sc.join("sunshine.log");
        let retry_pending = "[2026-12-01 00:47:10.000]: Info: Sunshine version: 2026.1128.53041 commit: abc\n\
            [2026-12-01 00:47:10.001]: Info: Currently available display devices:\n\
            [\n  {\n    \"display_name\": \"3\"\n  }\n]\n\
            [2026-12-01 00:47:10.002]: Info: Starting main loop\n\
            [2026-12-01 00:47:16.100]: Info: Configuring selected display (3) to stream\n\
            [2026-12-01 00:47:16.200]: Error: Video setup failed.\n\
            [2026-12-01 00:47:17.100]: Info: Configuring selected display (3) to stream\n";
        std::fs::write(&log_path, retry_pending).unwrap();

        let host = Arc::new(RestartingHost {
            log_path: log_path.clone(),
            after_restart_id: 3,
            restarts: std::sync::atomic::AtomicUsize::new(0),
        });
        let sunshine = Arc::new(crate::sunshine::Sunshine::new(
            crate::sunshine::SunshinePaths::with_dirs(sc, ss),
            Arc::clone(&host),
        ));
        let ctl = CaptureController::new(sunshine);

        let (err, next_state) = ctl
            .confirm_physical_selection(PhysicalConfirmAction::VerifyOrRestart, 3)
            .await
            .unwrap_err();
        assert!(matches!(err, CaptureError::Unconfirmed(_)));
        assert_eq!(next_state, ConfirmState::Unknown);
        assert_eq!(host.restarts.load(std::sync::atomic::Ordering::SeqCst), 0);

        // 对照：重试后出现成功标记，直接确认且不重启。
        std::fs::write(
            &log_path,
            format!("{retry_pending}[2026-12-01 00:47:17.200]: Info: SCCapture stream configured: 3840x2160 @ 60 fps\n"),
        )
        .unwrap();
        ctl.confirm_physical_selection(PhysicalConfirmAction::VerifyOrRestart, 3)
            .await
            .unwrap();
        assert_eq!(host.restarts.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    struct DummyHost;
    impl crate::sunshine::SunshineHost for DummyHost {
        fn verify_install(
            &self,
        ) -> Result<crate::sunshine::install::InstallInfo, crate::sunshine::install::InstallError>
        {
            unimplemented!()
        }
        fn set_credentials(
            &self,
            _: &crate::sunshine::creds::AdminCredentials,
        ) -> Result<(), crate::sunshine::HostError> {
            unimplemented!()
        }
        fn restart(&self) -> Result<(), crate::sunshine::HostError> {
            unimplemented!()
        }
    }

    #[tokio::test]
    async fn failed_ensure_invalidates_confirmed_state() {
        let tmp = tempfile::tempdir().unwrap();
        let sunshine = Arc::new(crate::sunshine::Sunshine::new(
            crate::sunshine::SunshinePaths::with_dirs(tmp.path().join("sc"), tmp.path().join("ss")),
            Arc::new(DummyHost),
        ));
        let ctl = CaptureController::new(sunshine);
        ctl.seed_confirmed_for_test(virtual_state(7));
        assert_eq!(ctl.confirmed(), Some(virtual_state(7)));
        // 单测没有主线程 run loop：on_main 立即失败 ⇒ Dirty ⇒ confirmed 失效。
        let result = ctl.ensure(CaptureTarget::Virtual, Default::default()).await;
        assert!(result.is_err());
        assert_eq!(ctl.confirmed(), None);
    }

    #[test]
    fn stale_owned_output_name_decision_table() {
        let offline = |_| false;
        let online = |_| true;
        // 用户自己选的值、没有记录 ⇒ 不动。
        assert!(!stale_owned_output_name(Some("5"), None, offline));
        // 本项目写入且已下线 ⇒ 清。
        assert!(stale_owned_output_name(Some("7"), Some("7"), offline));
        // 本项目写入但仍在线 ⇒ 不动。
        assert!(!stale_owned_output_name(Some("7"), Some("7"), online));
        // 记录与当前值不符 ⇒ 不动。
        assert!(!stale_owned_output_name(Some("5"), Some("7"), offline));
        // 没有当前值 ⇒ 不动。
        assert!(!stale_owned_output_name(None, Some("7"), offline));
        assert!(!stale_owned_output_name(None, None, offline));
    }
}
