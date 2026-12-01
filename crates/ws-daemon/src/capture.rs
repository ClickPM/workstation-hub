//! macOS capture target orchestration: physical main display or owned virtual display.

use std::sync::Arc;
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

impl<H: SunshineHost> CaptureController<H> {
    pub fn new(sunshine: Arc<Sunshine<H>>) -> Self {
        Self {
            sunshine,
            op: tokio::sync::Mutex::new(()),
        }
    }

    /// 保证 capture target；同方向重复调用不重建、不写 conf、不重启。
    pub async fn ensure(
        &self,
        target: CaptureTarget,
        spec: vdisplay::VirtualDisplaySpec,
    ) -> Result<CaptureState, CaptureError> {
        let _op = self.op.lock().await;
        match target {
            CaptureTarget::Virtual => self.ensure_virtual(spec).await,
            CaptureTarget::Physical => self.ensure_physical().await,
        }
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
        if created || changed {
            let run = self.sunshine.restart_and_wait().await?;
            sunshine::log::confirm_selected_display(&run, id)
                .map_err(|e| CaptureError::Unconfirmed(format!("{e:?}")))?;
        }
        Ok(CaptureState {
            target: CaptureTarget::Virtual,
            display_id: Some(id),
        })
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
        if changed {
            let run = self.sunshine.restart_and_wait().await?;
            sunshine::log::confirm_selected_display(&run, main)
                .map_err(|e| CaptureError::Unconfirmed(format!("{e:?}")))?;
        }
        Ok(CaptureState {
            target: CaptureTarget::Physical,
            display_id: None,
        })
    }
}
