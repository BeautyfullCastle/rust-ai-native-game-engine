//! The view side of the `HullYard` sample: the session, the camera and the
//! render list. Bodies are read and styled like the 3D yard's (see
//! [`crate::yard3d_view`]). No GPU code here; the `hulls` binary owns the window.

use std::time::Duration;

use orr_bridge::{Bridge, BridgeConfig, InProc, PlayHost};
use orr_render::{Lighting, OrbitCamera, RenderList3D};
use orr_session::{PlayConfig, PlaySession};
use orr_sim::PlayerSlot;
use orr_view::{RenderItem3, ViewConfig, ViewWorld3};

use crate::hull_yard_game::{build_id, HullYard, TICK_RATE};
use crate::yard3d_view::{fill_list, yard_lighting, YardExtractor};

const SESSION_SEED: u64 = 42;

/// The camera that frames the drop area.
pub fn hull_yard_camera() -> OrbitCamera {
    OrbitCamera::new([0.0, 0.0, 0.0], 0.55, 0.68, 19.0)
}

fn lighting() -> Lighting {
    Lighting { shadow_radius: 16.0, ..yard_lighting() }
}

/// A local one player session of `HullYard` and the view world that shows it.
pub struct HullYardRun {
    bridge: InProc<HullYard, PlayHost<HullYard>>,
    view: ViewWorld3<YardExtractor>,
    items: Vec<RenderItem3>,
    list: RenderList3D,
}

impl Default for HullYardRun {
    fn default() -> Self {
        let mut cfg = PlayConfig::new(1, SESSION_SEED, TICK_RATE);
        cfg.build_id = build_id();
        let host = PlayHost::new(PlaySession::<HullYard>::new(cfg, ()), PlayerSlot(0));
        Self {
            bridge: InProc::new(host, BridgeConfig::default()),
            view: ViewWorld3::new(YardExtractor, ViewConfig::default()),
            items: Vec::new(),
            list: RenderList3D::new(),
        }
    }
}

impl HullYardRun {
    /// Advances by `dt` and returns what to draw.
    pub fn frame(&mut self, dt: Duration) -> &RenderList3D {
        self.bridge.update(dt);
        let update = self.bridge.poll_view();
        self.view.update_from_bridge(dt.as_secs_f32().min(0.1), &update);
        self.items.clear();
        self.view.render_items(&mut self.items);
        self.list.clear();
        self.list.lighting = lighting();
        fill_list(&self.items, &mut self.list);
        &self.list
    }

    /// Advances by exactly one sim tick, so frame N is the same on every run.
    pub fn fixed_frame(&mut self) -> &RenderList3D {
        self.frame(Duration::from_nanos(1_000_000_000u64.div_ceil(u64::from(TICK_RATE))))
    }

    /// The tick the sim has reached.
    pub fn tick(&self) -> u64 {
        self.bridge.snapshot().map_or(0, |s| s.tick())
    }
}
