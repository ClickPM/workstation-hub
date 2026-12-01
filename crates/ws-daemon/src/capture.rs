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

pub struct CaptureController<H: SunshineHost> {
    pub sunshine: Arc<Sunshine<H>>,
    pub op: tokio::sync::Mutex<()>,
    confirmed: Mutex<Option<CaptureState>>,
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

fn virtual_needs_restart_and_confirm(
    created: bool,
    changed: bool,
    confirmed: Option<CaptureState>,
    id: u32,
) -> bool {
    created
        || changed
        || confirmed
            != Some(CaptureState {
                target: CaptureTarget::Virtual,
                display_id: Some(id),
            })
}

fn physical_needs_restart_and_confirm(changed: bool, confirmed: Option<CaptureState>) -> bool {
    changed
        || matches!(
            confirmed,
            Some(CaptureState {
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
            confirmed: Mutex::new(None),
        }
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
        if result.is_err() {
            *self
                .confirmed
                .lock()
                .expect("capture confirmed mutex poisoned") = None;
        }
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
        let changed = sunshine::conf::set_output_name(&self.sunshine.paths, Some(&id.to_string()))?;
        let state = CaptureState {
            target: CaptureTarget::Virtual,
            display_id: Some(id),
        };
        let needs_confirm = {
            let confirmed = self
                .confirmed
                .lock()
                .expect("capture confirmed mutex poisoned");
            virtual_needs_restart_and_confirm(created, changed, *confirmed, id)
        };
        if needs_confirm {
            let run = self.sunshine.restart_and_wait().await?;
            sunshine::log::confirm_selected_display(&run, id)
                .map_err(|e| CaptureError::Unconfirmed(format!("{e:?}")))?;
            *self
                .confirmed
                .lock()
                .expect("capture confirmed mutex poisoned") = Some(state);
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
        let state = CaptureState {
            target: CaptureTarget::Physical,
            display_id: None,
        };
        let needs_confirm = {
            let confirmed = self
                .confirmed
                .lock()
                .expect("capture confirmed mutex poisoned");
            physical_needs_restart_and_confirm(changed, *confirmed)
        };
        if needs_confirm {
            let run = self.sunshine.restart_and_wait().await?;
            sunshine::log::confirm_selected_display(&run, main)
                .map_err(|e| CaptureError::Unconfirmed(format!("{e:?}")))?;
            *self
                .confirmed
                .lock()
                .expect("capture confirmed mutex poisoned") = Some(state);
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

    #[test]
    fn virtual_confirmation_decision() {
        assert!(virtual_needs_restart_and_confirm(
            true,
            false,
            Some(virtual_state(7)),
            7
        ));
        assert!(virtual_needs_restart_and_confirm(
            false,
            true,
            Some(virtual_state(7)),
            7
        ));
        assert!(virtual_needs_restart_and_confirm(false, false, None, 7));
        assert!(virtual_needs_restart_and_confirm(
            false,
            false,
            Some(virtual_state(8)),
            7
        ));
        assert!(virtual_needs_restart_and_confirm(
            false,
            false,
            Some(CaptureState {
                target: CaptureTarget::Physical,
                display_id: None,
            }),
            7
        ));
        assert!(!virtual_needs_restart_and_confirm(
            false,
            false,
            Some(virtual_state(7)),
            7
        ));
    }

    #[test]
    fn physical_confirmation_decision() {
        assert!(physical_needs_restart_and_confirm(true, None));
        assert!(physical_needs_restart_and_confirm(
            false,
            Some(virtual_state(7))
        ));
        assert!(!physical_needs_restart_and_confirm(false, None));
        assert!(!physical_needs_restart_and_confirm(
            false,
            Some(CaptureState {
                target: CaptureTarget::Physical,
                display_id: None,
            })
        ));
    }
}
