//! Plan-only render scheduling for the reader.
//!
//! This owns no `Document`: callers pass an [`Arc<RenderPlan>`] produced by the
//! document session. folio only rasterizes the plan.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

#[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
use ofdbox_folio::render::WgpuTarget;
use ofdbox_folio::render::{CacheBudget, PageSnapshot, RenderPlan, WgpuContext};
use ofdbox_folio::service::{RenderBackend, RenderEvent, RenderRequest, RenderService};

use crate::pipeline::{PreviewError, PreviewPriority};

/// One scheduler event with its caller generation.
pub(crate) struct PlanEvent {
    pub(crate) event: RenderEvent,
    pub(crate) generation: u64,
}

#[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
type TargetOption = Option<Arc<WgpuTarget>>;
#[cfg(not(any(feature = "wgpu27", feature = "wgpu30")))]
type TargetOption = ();

fn no_target() -> TargetOption {
    #[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
    {
        None
    }
    #[cfg(not(any(feature = "wgpu27", feature = "wgpu30")))]
    {
        ()
    }
}

struct Pending {
    plan: Arc<RenderPlan>,
    width: u32,
    height: u32,
    dpi: f64,
    origin_px: (f64, f64),
    fit: bool,
    priority: PreviewPriority,
    generation: u64,
    seq: u64,
    render_id: Option<u64>,
    #[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
    target: Option<Arc<WgpuTarget>>,
}

/// Schedules render jobs from already parsed plans.
pub(crate) struct PlanScheduler {
    renderer: RenderService,
    pending: HashMap<u64, Pending>,
    by_render: HashMap<u64, u64>,
    queued: Vec<u64>,
    active: usize,
    max_in_flight: usize,
    max_pending: usize,
    floor: u64,
    next: u64,
    events: VecDeque<PlanEvent>,
}

impl PlanScheduler {
    pub(crate) fn new() -> Result<Self, PreviewError> {
        Self::new_with_budget(None)
    }

    pub(crate) fn new_with_budget(budget: Option<CacheBudget>) -> Result<Self, PreviewError> {
        let renderer = RenderService::new_with_backend_and_budget(RenderBackend::Cpu, budget)
            .map_err(|error| PreviewError::Service(error.to_string()))?;
        Ok(Self::with_renderer(renderer))
    }

    #[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
    pub(crate) fn new_with_shared_context(context: Arc<WgpuContext>) -> Result<Self, PreviewError> {
        Self::new_with_shared_context_and_budget(context, None)
    }

    #[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
    pub(crate) fn new_with_shared_context_and_budget(
        context: Arc<WgpuContext>,
        budget: Option<CacheBudget>,
    ) -> Result<Self, PreviewError> {
        Ok(Self::with_renderer(
            RenderService::new_with_shared_context_and_budget(RenderBackend::Wgpu, context, budget)
                .map_err(|error| PreviewError::Service(error.to_string()))?,
        ))
    }

    fn with_renderer(renderer: RenderService) -> Self {
        Self {
            renderer,
            pending: HashMap::new(),
            by_render: HashMap::new(),
            queued: Vec::new(),
            active: 0,
            max_in_flight: 2,
            max_pending: 32,
            floor: 0,
            next: 1,
            events: VecDeque::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn request(
        &mut self,
        plan: Arc<RenderPlan>,
        width: u32,
        height: u32,
        dpi: f64,
        origin_px: (f64, f64),
        priority: PreviewPriority,
        generation: u64,
    ) -> Result<u64, PreviewError> {
        self.enqueue(
            plan,
            width,
            height,
            dpi,
            origin_px,
            false,
            priority,
            generation,
            no_target(),
        )
    }

    #[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn request_target(
        &mut self,
        plan: Arc<RenderPlan>,
        width: u32,
        height: u32,
        dpi: f64,
        origin_px: (f64, f64),
        priority: PreviewPriority,
        generation: u64,
        target: Arc<WgpuTarget>,
    ) -> Result<u64, PreviewError> {
        self.enqueue(
            plan,
            width,
            height,
            dpi,
            origin_px,
            false,
            priority,
            generation,
            Some(target),
        )
    }

    #[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
    pub(crate) fn request_fit_target(
        &mut self,
        plan: Arc<RenderPlan>,
        width: u32,
        height: u32,
        priority: PreviewPriority,
        generation: u64,
        target: Arc<WgpuTarget>,
    ) -> Result<u64, PreviewError> {
        self.enqueue(
            plan,
            width,
            height,
            0.0,
            (0.0, 0.0),
            true,
            priority,
            generation,
            Some(target),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn enqueue(
        &mut self,
        plan: Arc<RenderPlan>,
        width: u32,
        height: u32,
        dpi: f64,
        origin_px: (f64, f64),
        fit: bool,
        priority: PreviewPriority,
        generation: u64,
        target: TargetOption,
    ) -> Result<u64, PreviewError> {
        if width == 0 || height == 0 {
            return Err(PreviewError::Service("target is empty".to_owned()));
        }
        if self.pending.len() >= self.max_pending {
            return Err(PreviewError::QueueFull);
        }
        let id = self.next;
        self.next += 1;
        self.pending.insert(
            id,
            Pending {
                plan,
                width,
                height,
                dpi,
                origin_px,
                fit,
                priority,
                generation,
                seq: id,
                render_id: None,
                #[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
                target: target.clone(),
            },
        );
        #[cfg(not(any(feature = "wgpu27", feature = "wgpu30")))]
        let _ = target;
        self.queued.push(id);
        self.pump();
        Ok(id)
    }

    fn pump(&mut self) {
        while self.active < self.max_in_flight {
            let Some(index) = self
                .queued
                .iter()
                .enumerate()
                .max_by_key(|(_, id)| {
                    self.pending.get(id).map_or((0_u8, 0_u64), |pending| {
                        (rank(pending.priority), pending.seq)
                    })
                })
                .map(|(index, _)| index)
            else {
                break;
            };
            let id = self.queued.remove(index);
            let Some(pending) = self.pending.get_mut(&id) else {
                continue;
            };
            let (dpi, origin_px) = if pending.fit {
                let page = pending.plan.size;
                let dpi = (f64::from(pending.width) / page.width * 25.4)
                    .min(f64::from(pending.height) / page.height * 25.4)
                    .max(0.01);
                let page_width = page.width / 25.4 * dpi;
                let page_height = page.height / 25.4 * dpi;
                (
                    dpi,
                    (
                        (f64::from(pending.width) - page_width) * 0.5,
                        (f64::from(pending.height) - page_height) * 0.5,
                    ),
                )
            } else {
                (pending.dpi, pending.origin_px)
            };
            let request = RenderRequest {
                snapshot: Arc::new(PageSnapshot::from_plan(Arc::clone(&pending.plan))),
                width: pending.width,
                height: pending.height,
                dpi,
                origin_px,
            };
            #[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
            let render_id = if let Some(target) = pending.target.take() {
                self.renderer.request_to_target(request, target)
            } else {
                self.renderer.request(request)
            };
            #[cfg(not(any(feature = "wgpu27", feature = "wgpu30")))]
            let render_id = self.renderer.request(request);
            pending.render_id = Some(render_id);
            self.by_render.insert(render_id, id);
            self.active += 1;
        }
    }

    pub(crate) fn cancel_before(&mut self, generation: u64) {
        self.floor = self.floor.max(generation);
        self.queued.retain(|id| {
            self.pending
                .get(id)
                .is_some_and(|pending| pending.generation >= generation)
        });
        self.pending
            .retain(|_, pending| pending.render_id.is_some() || pending.generation >= generation);
    }

    pub(crate) fn try_recv(&mut self) -> Option<PlanEvent> {
        self.pump();
        while let Some(event) = self.renderer.try_recv() {
            let render_id = match &event {
                RenderEvent::Started { request }
                | RenderEvent::Frame { request, .. }
                | RenderEvent::Error { request, .. } => *request,
                #[cfg(any(feature = "wgpu27", feature = "wgpu30"))]
                RenderEvent::Target { request, .. } => *request,
            };
            let Some(id) = self.by_render.get(&render_id).copied() else {
                continue;
            };
            let generation = self
                .pending
                .get(&id)
                .map_or(0, |pending| pending.generation);
            let stale = generation < self.floor;
            if stale {
                self.pending.remove(&id);
                self.by_render.remove(&render_id);
                self.active = self.active.saturating_sub(1);
                continue;
            }
            match event {
                RenderEvent::Started { .. } => {}
                _ => {
                    self.pending.remove(&id);
                    self.by_render.remove(&render_id);
                    self.active = self.active.saturating_sub(1);
                }
            }
            self.events.push_back(PlanEvent { event, generation });
        }
        self.events.pop_front()
    }
}

fn rank(priority: PreviewPriority) -> u8 {
    match priority {
        PreviewPriority::Low => 0,
        PreviewPriority::Normal => 1,
        PreviewPriority::High => 2,
    }
}
