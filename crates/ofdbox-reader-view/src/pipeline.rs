//! Asynchronous previews from plans produced by the document session.
//!
//! [`ViewCore`](crate::ViewCore) owns the interactive session and its tiled rendering.
//! This module adds an asynchronous path for whole-page images and viewport tiles:
//! low-resolution placeholders while tiles render, and cheap prefetch. It never opens
//! a document; callers pass the `Arc<RenderPlan>` produced by `ViewCore`'s session.

use std::collections::HashMap;
use std::sync::Arc;

use ofdbox_folio::render::CacheBudget;
use ofdbox_folio::render::RenderPlan;
use ofdbox_folio::service::RenderEvent;

use crate::plan_scheduler::PlanScheduler;

#[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
use ofdbox_folio::render::WgpuTarget;

/// Priority of a preview request.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PreviewPriority {
    /// Background prefetch (e.g. the next page).
    Low,
    /// Normal page load.
    #[default]
    Normal,
    /// The page the user is looking at.
    High,
}

/// A whole-page preview request.
#[derive(Clone, Copy, Debug)]
pub struct PreviewRequest {
    /// Page index.
    pub page: usize,
    /// Page width in device pixels at `dpi`.
    pub width: u32,
    /// Page height in device pixels at `dpi`.
    pub height: u32,
    /// Render DPI.
    pub dpi: f64,
    /// Tile origin in whole-page device pixels.
    pub origin_px: (f64, f64),
    /// Request priority.
    pub priority: PreviewPriority,
    /// Caller generation; older generations can be cancelled in bulk.
    pub generation: u64,
}

/// A fit-to-target preview request: folio scales and centers the page inside the target.
#[derive(Clone, Copy, Debug)]
pub struct PreviewFitRequest {
    /// Page index.
    pub page: usize,
    /// Target width in pixels.
    pub width: u32,
    /// Target height in pixels.
    pub height: u32,
    /// Request priority.
    pub priority: PreviewPriority,
    /// Caller generation; older generations can be cancelled in bulk.
    pub generation: u64,
}

/// A tile request rendered into a caller-provided target (viewport tiles).
#[derive(Clone, Copy, Debug)]
pub struct TileRequest {
    /// Page index.
    pub page: usize,
    /// Tile width in pixels.
    pub width: u32,
    /// Tile height in pixels.
    pub height: u32,
    /// Render DPI.
    pub dpi: f64,
    /// Tile origin in whole-page device pixels.
    pub origin_px: (f64, f64),
    /// Request priority.
    pub priority: PreviewPriority,
    /// Caller generation; older generations can be cancelled in bulk.
    pub generation: u64,
}

/// Errors returned when queueing a preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewError {
    /// The pipeline queue is full (admission control, not a blocking queue).
    QueueFull,
    /// The render service failed to initialize or process a request.
    Service(String),
}

impl std::fmt::Display for PreviewError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::QueueFull => formatter.write_str("preview queue is full"),
            Self::Service(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for PreviewError {}

/// One event produced by [`PagePreviewService`].
#[derive(Debug)]
pub enum PreviewEvent {
    /// A preview frame is ready.
    Frame {
        /// Pipeline request identifier.
        request: u64,
        /// Caller generation.
        generation: u64,
        /// Page index.
        page: usize,
        /// Frame width in pixels.
        width: u32,
        /// Frame height in pixels.
        height: u32,
        /// Straight-alpha RGBA pixels.
        rgba: Vec<u8>,
    },
    /// A whole-page preview was rendered into a caller-provided texture (no readback).
    #[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
    Target {
        /// Pipeline request identifier.
        request: u64,
        /// Caller generation.
        generation: u64,
        /// Page index.
        page: usize,
        /// Texture width in pixels.
        width: u32,
        /// Texture height in pixels.
        height: u32,
        /// Page origin inside the target in device pixels (fit mode centers the page).
        origin_px: (f64, f64),
        /// Render DPI used inside the target.
        dpi: f64,
        /// Rendered target (created on the shared wgpu context).
        target: Arc<WgpuTarget>,
    },
    /// A request failed.
    Error {
        /// Pipeline request identifier.
        request: u64,
        /// Caller generation.
        generation: u64,
        /// Page index.
        page: usize,
        /// Error message.
        message: String,
    },
}

/// Asynchronous whole-page preview renderer.
pub struct PagePreviewService {
    scheduler: PlanScheduler,
    pages: HashMap<u64, usize>,
}

impl PagePreviewService {
    /// Creates a preview service using the CPU renderer.
    pub fn new() -> Result<Self, PreviewError> {
        Ok(Self {
            scheduler: PlanScheduler::new()?,
            pages: HashMap::new(),
        })
    }

    /// Creates a preview service using the CPU renderer whose decoded-image
    /// cache shares `budget` with other renderers.
    pub fn new_with_budget(budget: CacheBudget) -> Result<Self, PreviewError> {
        Ok(Self {
            scheduler: PlanScheduler::new_with_budget(Some(budget))?,
            pages: HashMap::new(),
        })
    }

    /// Creates a preview service on an existing wgpu context.
    #[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
    pub fn new_with_shared_context(
        context: Arc<ofdbox_folio::render::WgpuContext>,
    ) -> Result<Self, PreviewError> {
        Ok(Self {
            scheduler: PlanScheduler::new_with_shared_context(context)?,
            pages: HashMap::new(),
        })
    }

    /// Creates a preview service on an existing wgpu context whose decoded-image
    /// cache shares `budget` with other renderers.
    #[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
    pub fn new_with_shared_context_and_budget(
        context: Arc<ofdbox_folio::render::WgpuContext>,
        budget: CacheBudget,
    ) -> Result<Self, PreviewError> {
        Ok(Self {
            scheduler: PlanScheduler::new_with_shared_context_and_budget(context, Some(budget))?,
            pages: HashMap::new(),
        })
    }

    /// Queues a preview that renders into an existing texture (no readback).
    #[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
    pub fn request_to_target(
        &mut self,
        request: PreviewRequest,
        plan: Arc<RenderPlan>,
        target: Arc<WgpuTarget>,
    ) -> Result<u64, PreviewError> {
        let id = self.scheduler.request_target(
            plan,
            request.width,
            request.height,
            request.dpi,
            request.origin_px,
            request.priority,
            request.generation,
            target,
        )?;
        self.pages.insert(id, request.page);
        Ok(id)
    }

    /// Queues a viewport tile rendered into an existing texture (no readback).
    #[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
    pub fn request_tile(
        &mut self,
        request: TileRequest,
        plan: Arc<RenderPlan>,
        target: Arc<WgpuTarget>,
    ) -> Result<u64, PreviewError> {
        let id = self.scheduler.request_target(
            plan,
            request.width,
            request.height,
            request.dpi,
            request.origin_px,
            request.priority,
            request.generation,
            target,
        )?;
        self.pages.insert(id, request.page);
        Ok(id)
    }

    /// Queues a fit-to-target preview into an existing texture (no readback).
    #[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
    pub fn request_fit_to_target(
        &mut self,
        request: PreviewFitRequest,
        plan: Arc<RenderPlan>,
        target: Arc<WgpuTarget>,
    ) -> Result<u64, PreviewError> {
        let id = self.scheduler.request_fit_target(
            plan,
            request.width,
            request.height,
            request.priority,
            request.generation,
            target,
        )?;
        self.pages.insert(id, request.page);
        Ok(id)
    }

    /// Queues a preview request rendered to RGBA.
    pub fn request(
        &mut self,
        request: PreviewRequest,
        plan: Arc<RenderPlan>,
    ) -> Result<u64, PreviewError> {
        let id = self.scheduler.request(
            plan,
            request.width,
            request.height,
            request.dpi,
            request.origin_px,
            request.priority,
            request.generation,
        )?;
        self.pages.insert(id, request.page);
        Ok(id)
    }

    /// Cancels every queued request whose generation is lower than `generation`.
    pub fn cancel_before(&mut self, generation: u64) {
        self.scheduler.cancel_before(generation);
    }

    /// Pops the next ready preview event without blocking.
    pub fn poll(&mut self) -> Option<PreviewEvent> {
        loop {
            let planned = self.scheduler.try_recv()?;
            let generation = planned.generation;
            match planned.event {
                RenderEvent::Started { .. } => continue,
                #[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
                RenderEvent::Target {
                    request,
                    width,
                    height,
                    origin_px,
                    dpi,
                    target,
                    ..
                } => {
                    let page = self.pages.remove(&request).unwrap_or(0);
                    return Some(PreviewEvent::Target {
                        request,
                        generation,
                        page,
                        width,
                        height,
                        origin_px,
                        dpi,
                        target,
                    });
                }
                RenderEvent::Frame {
                    request,
                    width,
                    height,
                    rgba,
                    ..
                } => {
                    let page = self.pages.remove(&request).unwrap_or(0);
                    return Some(PreviewEvent::Frame {
                        request,
                        generation,
                        page,
                        width,
                        height,
                        rgba,
                    });
                }
                RenderEvent::Error {
                    request, message, ..
                } => {
                    let page = self.pages.remove(&request).unwrap_or(0);
                    return Some(PreviewEvent::Error {
                        request,
                        generation,
                        page,
                        message,
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ofdbox_folio::ir::{Scene, Size};
    use ofdbox_folio::render::RenderPlan;
    use std::sync::Arc;

    #[test]
    fn renders_a_plan_without_opening_a_document() {
        let scene = Scene {
            size: Size::new(10.0, 10.0),
            ..Scene::default()
        };
        let plan = Arc::new(RenderPlan::from_scene(&scene));
        let mut service = PagePreviewService::new().expect("preview service");
        service
            .request(
                PreviewRequest {
                    page: 0,
                    width: 8,
                    height: 8,
                    dpi: 96.0,
                    origin_px: (0.0, 0.0),
                    priority: PreviewPriority::High,
                    generation: 7,
                },
                plan,
            )
            .expect("request");
        for _ in 0..200 {
            if let Some(PreviewEvent::Frame {
                generation,
                width,
                height,
                ..
            }) = service.poll()
            {
                assert_eq!(generation, 7);
                assert_eq!((width, height), (8, 8));
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("preview frame did not arrive");
    }
}
