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
    PipelineEvent, PipelineOptions, PipelinePriority, PipelineRequest, PipelineService,
};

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
    /// Opens a document with the pipeline's render backend (wgpu when available).
    pub fn open(path: impl AsRef<Path>) -> Result<Self, PreviewError> {
        let pipeline = PipelineService::open_path_with_backend(path, render_backend())
            .map_err(|error| PreviewError::Service(error.to_string()))?;
        Ok(Self {
            pipeline,
            pages: HashMap::new(),
        })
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
            .map_err(|error| match &error {
                ofdbox_folio::Error::Service(message) if message.contains("queue is full") => {
                    PreviewError::QueueFull
                }
                other => PreviewError::Service(other.to_string()),
            })?;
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

fn render_backend() -> ofdbox_folio::service::RenderBackend {
    // Previews run on the CPU backend on purpose. Creating the pipeline's wgpu backend inside a
    // UI process that already owns a device is unsafe in wgpu 27 debug builds: the default
    // `InstanceFlags` (debug assertions) enable VALIDATION, which makes the D3D12 backend enable
    // the D3D12 debug layer before device creation; on this machine that device creation
    // returned DXGI_ERROR_DEVICE_RESET (0x887A0007), the GPU reset lost iced's device and the
    // next present panicked with "Parent device is lost". Release builds (no validation flags)
    // are unaffected; `OFDBOX_PREVIEW_GPU` opts back into the wgpu backend for diagnosis.
    #[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
    if std::env::var_os("OFDBOX_PREVIEW_GPU").is_some() {
        return ofdbox_folio::service::RenderBackend::Wgpu;
    }
    ofdbox_folio::service::RenderBackend::Cpu
}
