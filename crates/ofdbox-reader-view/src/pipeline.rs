//! Asynchronous whole-page previews through folio's render pipeline service.
//!
//! [`ViewCore`](crate::ViewCore) owns the interactive session and its tiled rendering.
//! This module adds a second, asynchronous path for *whole-page* images: low-resolution
//! placeholders while tiles render, and cheap prefetch. Rendering happens on folio's
//! pipeline worker with priorities and generation cancellation; frames arrive as
//! straight-alpha RGBA and are uploaded to a texture by the UI.
//!
//! The pipeline service currently renders the region starting at the page origin
//! (`RenderRegion::new((0.0, 0.0), dpi)`), so a request must describe the whole page:
//! `width`/`height` are the page size in device pixels at `dpi`.

use std::collections::HashMap;
use std::path::Path;

use ofdbox_folio::service::{
    PipelineEvent, PipelineFitRequest, PipelineOptions, PipelinePriority, PipelineRequest,
    PipelineService, SystemFontsFactory,
};

#[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
use std::sync::Arc;
#[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
use ofdbox_folio::render::WgpuTarget;
#[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
use ofdbox_folio::service::RenderBackend;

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

impl From<PreviewPriority> for PipelinePriority {
    fn from(value: PreviewPriority) -> Self {
        match value {
            PreviewPriority::Low => PipelinePriority::Low,
            PreviewPriority::Normal => PipelinePriority::Normal,
            PreviewPriority::High => PipelinePriority::High,
        }
    }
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
    /// The service failed to open the document or initialize its backend.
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
    pipeline: PipelineService,
    pages: HashMap<u64, usize>,
}

impl PagePreviewService {
    /// Opens a document and renders previews on the CPU backend.
    ///
    /// This is the fallback used when no shared wgpu context is available.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, PreviewError> {
        let pipeline = PipelineService::open_path_with_backend(path, RenderBackend::Cpu)
            .map_err(|error| PreviewError::Service(error.to_string()))?;
        Ok(Self {
            pipeline,
            pages: HashMap::new(),
        })
    }

    /// Opens a document and renders previews on an existing wgpu context.
    ///
    /// The caller passes the device/queue already used by the UI framework (for iced via
    /// `WgpuContext::from_device_queue`), so the pipeline never creates a second GPU device.
    #[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
    pub fn open_with_shared_context(
        path: impl AsRef<Path>,
        context: Arc<ofdbox_folio::render::WgpuContext>,
    ) -> Result<Self, PreviewError> {
        let pipeline = PipelineService::open_path_with_shared_context(
            path,
            Arc::new(SystemFontsFactory),
            RenderBackend::Wgpu,
            context,
        )
        .map_err(|error| PreviewError::Service(error.to_string()))?;
        Ok(Self {
            pipeline,
            pages: HashMap::new(),
        })
    }

    /// Queues a preview that renders into an existing texture (no readback).
    #[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
    pub fn request_to_target(
        &mut self,
        request: PreviewRequest,
        target: Arc<WgpuTarget>,
    ) -> Result<u64, PreviewError> {
        let id = self
            .pipeline
            .request_to_target(
                PipelineRequest {
                    page: request.page,
                    width: request.width,
                    height: request.height,
                    dpi: request.dpi,
                    origin_px: request.origin_px,
                },
                target,
                PipelineOptions {
                    priority: request.priority.into(),
                    generation: request.generation,
                },
            )
            .map_err(map_queue_error)?;
        self.pages.insert(id, request.page);
        Ok(id)
    }

    /// Queues a viewport tile rendered into an existing texture (no readback).
    #[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
    pub fn request_tile(
        &mut self,
        request: TileRequest,
        target: Arc<WgpuTarget>,
    ) -> Result<u64, PreviewError> {
        let id = self
            .pipeline
            .request_to_target(
                PipelineRequest {
                    page: request.page,
                    width: request.width,
                    height: request.height,
                    dpi: request.dpi,
                    origin_px: request.origin_px,
                },
                target,
                PipelineOptions {
                    priority: request.priority.into(),
                    generation: request.generation,
                },
            )
            .map_err(map_queue_error)?;
        self.pages.insert(id, request.page);
        Ok(id)
    }

    /// Queues a fit-to-target preview into an existing texture (no readback).
    ///
    /// folio scales the page to fit the target and centers it; the resulting
    /// [`PreviewEvent::Target`] reports the page origin and DPI inside the target.
    #[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
    pub fn request_fit_to_target(
        &mut self,
        request: PreviewFitRequest,
        target: Arc<WgpuTarget>,
    ) -> Result<u64, PreviewError> {
        let id = self
            .pipeline
            .request_fit_to_target(
                PipelineFitRequest {
                    page: request.page,
                    width: request.width,
                    height: request.height,
                },
                target,
                PipelineOptions {
                    priority: request.priority.into(),
                    generation: request.generation,
                },
            )
            .map_err(map_queue_error)?;
        self.pages.insert(id, request.page);
        Ok(id)
    }

    /// Queues a preview request.
    pub fn request(&mut self, request: PreviewRequest) -> Result<u64, PreviewError> {
        let id = self
            .pipeline
            .request_with_options(
                PipelineRequest {
                    page: request.page,
                    width: request.width,
                    height: request.height,
                    dpi: request.dpi,
                    origin_px: request.origin_px,
                },
                PipelineOptions {
                    priority: request.priority.into(),
                    generation: request.generation,
                },
            )
            .map_err(map_queue_error)?;
        self.pages.insert(id, request.page);
        Ok(id)
    }

    /// Cancels every queued request whose generation is lower than `generation`.
    pub fn cancel_before(&mut self, generation: u64) {
        self.pipeline.cancel_before(generation);
        self.pages.retain(|_, _| true);
    }

    /// Pops the next ready preview event without blocking.
    pub fn poll(&mut self) -> Option<PreviewEvent> {
        loop {
            match self.pipeline.try_recv()? {
                #[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
                PipelineEvent::Target {
                    request,
                    generation,
                    width,
                    height,
                    origin_px,
                    dpi,
                    target,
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
                PipelineEvent::Frame {
                    request,
                    generation,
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
                PipelineEvent::Error {
                    request,
                    generation,
                    message,
                    ..
                } => {
                    let page = self.pages.remove(&request).unwrap_or(0);
                    return Some(PreviewEvent::Error {
                        request,
                        generation,
                        page,
                        message,
                    });
                }
                // Page snapshots and "started" notifications are not interesting here.
                _ => continue,
            }
        }
    }
}

fn map_queue_error(error: ofdbox_folio::Error) -> PreviewError {
    match &error {
        ofdbox_folio::Error::Service(message) if message.contains("queue is full") => {
            PreviewError::QueueFull
        }
        other => PreviewError::Service(other.to_string()),
    }
}
