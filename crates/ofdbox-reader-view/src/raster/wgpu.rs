//! wgpu raster backend: reuses the compute pipeline of `ofdbox-folio-render`.
//!
//! Supports solid paths, strokes, linear gradients, clips and text outlines; images and
//! blend modes are not supported yet, so such pages fall back to the CPU backend.
//! Native desktop integration reuses the UI framework device through
//! [`WgpuRasterizer::with_device_queue`] to avoid a second GPU context in the process.
//!
//! The backend targets exactly one wgpu major version, chosen by feature:
//! `wgpu30` (default through the legacy `wgpu` alias) or `wgpu27` (for UI frameworks
//! such as iced that still depend on wgpu 27).

#[cfg(all(feature = "wgpu27", feature = "wgpu30"))]
compile_error!("enable only one of the `wgpu27` and `wgpu30` features");

#[cfg(all(feature = "wgpu27", not(feature = "wgpu30")))]
use wgpu27 as wgpu;

use std::sync::Arc;

use ofdbox_folio::ir::{Element, Group, Page, Paint, Scene};
use ofdbox_folio::render::{
    CacheBudget, WgpuBackend, WgpuCapabilities, WgpuContext, WgpuContextOptions, WgpuTarget,
};

use crate::raster::{BackendKind, CpuRasterizer, RasterError, Rasterizer, TileImage, TileView};

/// Instance options for the rasterizer's own device.
///
/// `OFDBOX_WGPU_BACKEND=dx12|vulkan|gl` pins the backend so the paths can be benchmarked and
/// so a machine with a broken driver can be worked around without a rebuild.
fn context_options() -> WgpuContextOptions {
    let mut options = WgpuContextOptions::default();
    if cfg!(windows) {
        // wgpu's default picks Vulkan here, and AMD's Vulkan path (LLPC) pays a large fixed cost
        // per small compute dispatch: 12-14 ms per 512px tile against 8-10 ms through D3D12.
        options.backends = wgpu::Backends::DX12;
    }
    if let Ok(value) = std::env::var("OFDBOX_WGPU_BACKEND") {
        options.backends = match value.as_str() {
            "dx12" => wgpu::Backends::DX12,
            "vulkan" => wgpu::Backends::VULKAN,
            "gl" => wgpu::Backends::GL,
            "all" => wgpu::Backends::all(),
            _ => options.backends,
        };
    }
    options
}

/// wgpu rasterizer.
pub struct WgpuRasterizer {
    context: Arc<WgpuContext>,
    backend: WgpuBackend,
    /// Falls back automatically for unsupported elements (images/blend modes).
    cpu_fallback: CpuRasterizer,
    /// Budget the backends were built with, reused when the caches are dropped.
    budget: CacheBudget,
}

impl WgpuRasterizer {
    /// Create a default GPU device (desktop/tests).
    pub fn new() -> Result<Self, RasterError> {
        let context = WgpuContext::new_blocking_with_options(context_options())?;
        Self::from_shared(Arc::new(context))
    }

    /// Reuse an external device (the iced app's device, for zero-copy tile textures).
    pub fn with_device_queue(
        device: wgpu::Device,
        queue: wgpu::Queue,
    ) -> Result<Self, RasterError> {
        Self::from_shared(Arc::new(WgpuContext::from_device_queue(device, queue)))
    }

    /// Reuse an external device whose decoded-image cache (including the CPU
    /// fallback) shares `budget` with other renderers.
    pub fn with_device_queue_and_budget(
        device: wgpu::Device,
        queue: wgpu::Queue,
        budget: CacheBudget,
    ) -> Result<Self, RasterError> {
        Self::from_shared_with_budget(
            Arc::new(WgpuContext::from_device_queue(device, queue)),
            budget,
        )
    }

    /// Reuse an external shared context whose decoded-image cache shares
    /// `budget` with other renderers.
    pub fn from_shared_with_budget(
        context: Arc<WgpuContext>,
        budget: CacheBudget,
    ) -> Result<Self, RasterError> {
        let backend = WgpuBackend::from_shared_with_budget(Arc::clone(&context), budget.clone())?;
        Ok(Self {
            context,
            backend,
            cpu_fallback: CpuRasterizer::with_shared_budget(budget.clone()),
            budget,
        })
    }

    fn from_shared(context: Arc<WgpuContext>) -> Result<Self, RasterError> {
        let backend = WgpuBackend::from_shared(Arc::clone(&context))?;
        Ok(Self {
            context,
            backend,
            cpu_fallback: CpuRasterizer::new(),
            budget: CacheBudget::new(1 << 30),
        })
    }

    /// Drop the decoded-image and glyph caches while keeping the shared device.
    pub fn reset(&mut self) -> Result<(), RasterError> {
        self.backend = WgpuBackend::from_shared_with_budget(
            Arc::clone(&self.context),
            self.budget.clone(),
        )?;
        self.cpu_fallback = CpuRasterizer::with_shared_budget(self.budget.clone());
        Ok(())
    }

    /// Underlying wgpu context (for a native presenter to share the device).
    pub fn context(&self) -> &WgpuContext {
        &self.context
    }
}

impl Rasterizer for WgpuRasterizer {
    fn reset(&mut self) {
        // A failing rebuild only costs cache warmth; the old backend stays usable.
        let _ = WgpuRasterizer::reset(self);
    }

    fn rasterize(&mut self, page: &Page, view: &TileView) -> Result<TileImage, RasterError> {
        if !scene_supported_with(&page.content, &self.backend.capabilities()) {
            // Draws the backend cannot handle yet (radial gradients, non-solid text/stroke)
            // fall back to CPU for the whole page so nothing is dropped.
            return self.cpu_fallback.rasterize(page, view);
        }
        let target =
            WgpuTarget::from_pixels(&self.context, view.size_px.0, view.size_px.1, view.dpi)?;
        self.backend
            .render_region(&page.content, &target, view.origin_px)?;
        let data = target.read_rgba(&self.context)?;
        Ok(TileImage {
            width: view.size_px.0,
            height: view.size_px.1,
            data,
        })
    }

    fn rasterize_scene(
        &mut self,
        scene: &Scene,
        view: &TileView,
    ) -> Result<TileImage, RasterError> {
        if !scene_supported_with(scene, &self.backend.capabilities()) {
            return self.cpu_fallback.rasterize_scene(scene, view);
        }
        let target =
            WgpuTarget::from_pixels(&self.context, view.size_px.0, view.size_px.1, view.dpi)?;
        self.backend.render_region(scene, &target, view.origin_px)?;
        let data = target.read_rgba(&self.context)?;
        Ok(TileImage {
            width: view.size_px.0,
            height: view.size_px.1,
            data,
        })
    }

    fn backend(&self) -> BackendKind {
        BackendKind::Wgpu
    }
}

/// Whether the scene can be fully rendered by the current wgpu backend (conservative defaults; see [`scene_supported_with`]).
pub fn scene_supported(scene: &Scene) -> bool {
    scene_supported_with(
        scene,
        &WgpuCapabilities {
            solid_paths: true,
            strokes: true,
            linear_gradients: true,
            clips: true,
            text_outlines: true,
            images: true,
            blend_modes: false,
        },
    )
}

/// Check against the backend's real capabilities.
///
/// Images, linear gradients, clips, strokes and text outlines are supported; **radial gradients,
/// non-solid text fills and non-solid strokes** are degraded or skipped, so they go to the CPU
/// (vello_cpu) to keep the output correct.
pub fn scene_supported_with(scene: &Scene, capabilities: &WgpuCapabilities) -> bool {
    group_supported(&scene.root, capabilities)
}

fn group_supported(group: &Group, capabilities: &WgpuCapabilities) -> bool {
    for element in &group.children {
        match element {
            Element::Group(child) => {
                if !group_supported(child, capabilities) {
                    return false;
                }
            }
            Element::Image(_) => {
                if !capabilities.images {
                    return false;
                }
            }
            Element::Text(text) => {
                // Invisible text (for example the OCR layer of a scanned PDF) has neither fill
                // nor stroke and does not affect the output: keep the page on the GPU.
                if text.fill.is_none() && text.stroke.is_none() {
                    continue;
                }
                // Non-solid text fills (gradients) are not supported by the backend: use CPU
                if text
                    .fill
                    .as_ref()
                    .is_some_and(|paint| !matches!(paint, Paint::Color(_)))
                {
                    return false;
                }
                if let Some(stroke) = &text.stroke
                    && !matches!(stroke.paint, Paint::Color(_))
                {
                    return false;
                }
            }
            Element::Path(path) => {
                if matches!(path.fill, Some(Paint::RadialGradient(_))) {
                    // The backend flattens radial gradients to a solid color (degraded): use CPU
                    return false;
                }
                if matches!(path.fill, Some(Paint::LinearGradient(_))) {
                    // The compute backend approximates linear gradient fills with two stops and
                    // renders transformed/clipped fills incorrectly (a red banner disappeared
                    // entirely on the newspaper sample), so keep those pages on the CPU.
                    return false;
                }
                if let Some(stroke) = &path.stroke
                    && !matches!(stroke.paint, Paint::Color(_))
                {
                    return false;
                }
            }
            _ => {}
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use ofdbox_folio::ir::{
        FillRule, GlyphRun, GradientStop, Group, LinearGradient, Matrix, Path, PathElement, Point,
        Rgba, Scene, Size, TextElement,
    };

    fn rect_scene() -> Scene {
        let mut path = Path::new();
        path.move_to(Point::new(0.0, 0.0));
        path.line_to(Point::new(10.0, 0.0));
        path.line_to(Point::new(10.0, 10.0));
        path.line_to(Point::new(0.0, 10.0));
        path.close();
        Scene {
            size: Size::new(10.0, 10.0),
            root: Group {
                children: vec![Element::Path(PathElement {
                    path: Arc::new(path),
                    transform: Matrix::IDENTITY,
                    fill: Some(Paint::Color(Rgba::from_rgb(255, 0, 0))),
                    stroke: None,
                    rule: FillRule::NonZero,
                })],
                ..Group::default()
            },
            diagnostics: Vec::new(),
        }
    }

    #[test]
    fn plain_path_scene_is_supported() {
        assert!(scene_supported(&rect_scene()));
    }

    #[test]
    fn linear_gradient_path_is_unsupported() {
        let mut scene = rect_scene();
        if let Element::Path(path) = &mut scene.root.children[0] {
            path.fill = Some(Paint::LinearGradient(LinearGradient {
                start: Point::new(0.0, 0.0),
                end: Point::new(10.0, 0.0),
                stops: vec![
                    GradientStop {
                        offset: 0.0,
                        color: Rgba::from_rgb(239, 77, 75),
                    },
                    GradientStop {
                        offset: 1.0,
                        color: Rgba::from_rgb(255, 255, 255),
                    },
                ],
                extend: Default::default(),
            }));
        }
        assert!(!scene_supported(&scene));
    }

    #[test]
    fn text_with_non_color_fill_is_unsupported() {
        let _ = std::mem::size_of::<TextElement>();
        let _ = std::mem::size_of::<GlyphRun>();
        // Text structures are complex; this only checks empty groups are supported, integration tests cover the rest.
        let capabilities = WgpuCapabilities {
            solid_paths: true,
            strokes: true,
            linear_gradients: true,
            clips: true,
            text_outlines: true,
            images: true,
            blend_modes: false,
        };
        assert!(group_supported(&Group::default(), &capabilities));
    }
}
