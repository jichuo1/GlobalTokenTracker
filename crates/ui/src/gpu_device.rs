//! One GPU device shared by every demand canvas on the UI thread.
//!
//! `windows-canvas` 0.101 exposes `device_factory` for exactly this: a page
//! with five charts used to hold five devices (~19MB and ~40 driver threads
//! each). The factory owns the coordinated replacement — upstream calls it at
//! surface creation *and* after device loss, so it has to notice a removed
//! device instead of handing the same dead one out again.

use std::cell::RefCell;

use windows_canvas::{Canvas, DrawContext, GpuDevice, Invalidator, Result};
use windows_reactor::View;

thread_local! {
    static SHARED: RefCell<Option<GpuDevice>> = const { RefCell::new(None) };
}

/// A 1×1 render target is the cheapest public probe: it fails once the device
/// has been removed.
fn device_is_dead(device: &GpuDevice) -> bool {
    windows_canvas::check_device_lost(&device.create_render_target(1, 1))
}

/// The UI thread's shared device — created on first use, replaced as soon as
/// the previous one reports itself removed.
pub fn shared_device() -> Result<GpuDevice> {
    SHARED.with(|slot| {
        let mut slot = slot.borrow_mut();
        if let Some(device) = slot.as_ref()
            && !device_is_dead(device)
        {
            return Ok(device.clone());
        }
        let device = GpuDevice::new_or_warp()?;
        *slot = Some(device.clone());
        Ok(device)
    })
}

/// A demand canvas drawing on the shared device.
pub fn shared_canvas(
    invalidator: &Invalidator,
    draw: impl Fn(&DrawContext<'_>) -> Result<()> + 'static,
) -> View {
    Canvas::invalidated(invalidator, draw)
        .device_factory(shared_device)
        .into()
}

/// An every-frame canvas drawing on the shared device.
pub fn shared_animated_canvas(draw: impl Fn(&DrawContext<'_>) -> Result<()> + 'static) -> View {
    Canvas::animated(draw).device_factory(shared_device).into()
}
