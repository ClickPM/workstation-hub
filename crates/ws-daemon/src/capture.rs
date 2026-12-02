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
    pub display_id: Option<u32>,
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
                display_id: Some(id),
            })
}

fn physical_needs_restart_and_confirm(changed: bool, state: ConfirmState) -> bool {
    changed
        || state == ConfirmState::Dirty
        || matches!(
            state,
            ConfirmState::Confirmed(CaptureState {
                target: CaptureTarget::Virtual,
                ..
            })
        )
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
        let result = match target {
            CaptureTarget::Virtual => self.ensure_virtual(spec).await,
            CaptureTarget::Physical => self.ensure_physical().await,
        };
        *self
            .confirm_state
            .lock()
            .expect("capture confirm-state mutex poisoned") = match &result {
            Ok(state) => ConfirmState::Confirmed(*state),
            Err(_) => ConfirmState::Dirty,
        };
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
        sunshine::conf::record_owned_output_name(&self.sunshine.paths, &id.to_string())?;
        let changed = sunshine::conf::set_output_name(&self.sunshine.paths, Some(&id.to_string()))?;
        let state = CaptureState {
            target: CaptureTarget::Virtual,
            display_id: Some(id),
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

    async fn ensure_physical(&self) -> Result<CaptureState, CaptureError> {
        let previous_virtual = sunshine::conf::read_output_name(&self.sunshine.paths)?
            .and_then(|value| value.parse::<u32>().ok());
        let destroyed = mainloop::on_main(vdisplay::destroy).await?;
        if destroyed
            && let Some(id) = previous_virtual
            && !vdisplay::wait_online(id, false, Duration::from_secs(2)).await
        {
            return Err(CaptureError::StillOnline);
        }
        let main = CGMainDisplayID();
        let changed = sunshine::conf::set_output_name(&self.sunshine.paths, None)?;
        sunshine::conf::clear_owned_output_name(&self.sunshine.paths)?;
        let state = CaptureState {
            target: CaptureTarget::Physical,
            display_id: None,
        };
        let needs_confirm = {
            let confirm_state = self
                .confirm_state
                .lock()
                .expect("capture confirm-state mutex poisoned");
            physical_needs_restart_and_confirm(changed, *confirm_state)
        };
        if needs_confirm {
            let run = self.sunshine.restart_and_wait().await?;
            sunshine::log::confirm_selected_display(&run, main)
                .map_err(|e| CaptureError::Unconfirmed(format!("{e:?}")))?;
        }
        Ok(state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn virtual_state(id: u32) -> CaptureState {
        CaptureState {
            target: CaptureTarget::Virtual,
            display_id: Some(id),
        }
    }

    fn physical_state() -> CaptureState {
        CaptureState {
            target: CaptureTarget::Physical,
            display_id: None,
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
            ConfirmState::Confirmed(physical_state()),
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
        assert!(physical_needs_restart_and_confirm(
            true,
            ConfirmState::Unknown
        ));
        assert!(physical_needs_restart_and_confirm(
            false,
            ConfirmState::Confirmed(virtual_state(7))
        ));
        // 上次失败后即使 conf 已是目标状态（changed=false）也必须重新 restart+confirm。
        assert!(physical_needs_restart_and_confirm(
            false,
            ConfirmState::Dirty
        ));
        assert!(physical_needs_restart_and_confirm(
            true,
            ConfirmState::Dirty
        ));
        // 新进程 + output_name 已缺省 → 物理默认即主屏，保持 no-op。
        assert!(!physical_needs_restart_and_confirm(
            false,
            ConfirmState::Unknown
        ));
        assert!(!physical_needs_restart_and_confirm(
            false,
            ConfirmState::Confirmed(physical_state())
        ));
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
