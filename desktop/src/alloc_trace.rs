//! Temporary large-allocation tracer for desktop memory diagnostics.
//!
//! Tracks allocations of at least 1 MiB with their backtrace, and periodically
//! prints the stacks with the most live bytes. Enable with `--features alloc-trace`.

use std::alloc::{GlobalAlloc, Layout, System};
use std::backtrace::Backtrace;
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

const TRACE_MIN: usize = 1024 * 1024;

const CLASSES: [usize; 8] = [
    64,
    256,
    1024,
    4096,
    16 * 1024,
    256 * 1024,
    4 * 1024 * 1024,
    usize::MAX,
];
static TOTAL_ALLOCATED: AtomicUsize = AtomicUsize::new(0);
static LIVE_COUNT: AtomicUsize = AtomicUsize::new(0);
static LIVE_BYTES: AtomicUsize = AtomicUsize::new(0);
static CLASS_COUNT: [AtomicUsize; 8] = [
    AtomicUsize::new(0),
    AtomicUsize::new(0),
    AtomicUsize::new(0),
    AtomicUsize::new(0),
    AtomicUsize::new(0),
    AtomicUsize::new(0),
    AtomicUsize::new(0),
    AtomicUsize::new(0),
];
static CLASS_BYTES: [AtomicUsize; 8] = [
    AtomicUsize::new(0),
    AtomicUsize::new(0),
    AtomicUsize::new(0),
    AtomicUsize::new(0),
    AtomicUsize::new(0),
    AtomicUsize::new(0),
    AtomicUsize::new(0),
    AtomicUsize::new(0),
];

#[derive(Default)]
struct Tracker {
    live: HashMap<usize, (usize, String)>,
    live_bytes: usize,
    by_stack: HashMap<String, (usize, usize)>,
}

static TRACKER: OnceLock<Mutex<Tracker>> = OnceLock::new();

thread_local! {
    static BUSY: Cell<bool> = const { Cell::new(false) };
}

struct Guard;

impl Guard {
    fn enter() -> Option<Self> {
        BUSY.with(|busy| {
            if busy.get() {
                None
            } else {
                busy.set(true);
                Some(Self)
            }
        })
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        BUSY.with(|busy| busy.set(false));
    }
}

fn tracker() -> &'static Mutex<Tracker> {
    TRACKER.get_or_init(|| Mutex::new(Tracker::default()))
}

fn class_of(size: usize) -> usize {
    CLASSES
        .iter()
        .position(|limit| size <= *limit)
        .unwrap_or(CLASSES.len() - 1)
}

fn count_alloc(size: usize) {
    TOTAL_ALLOCATED.fetch_add(size, Ordering::Relaxed);
    LIVE_COUNT.fetch_add(1, Ordering::Relaxed);
    LIVE_BYTES.fetch_add(size, Ordering::Relaxed);
    let class = class_of(size);
    CLASS_COUNT[class].fetch_add(1, Ordering::Relaxed);
    CLASS_BYTES[class].fetch_add(size, Ordering::Relaxed);
}

fn count_free(size: usize) {
    let _ = LIVE_COUNT.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
        Some(value.saturating_sub(1))
    });
    let _ = LIVE_BYTES.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
        Some(value.saturating_sub(size))
    });
    let class = class_of(size);
    let _ = CLASS_COUNT[class].fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
        Some(value.saturating_sub(1))
    });
    let _ = CLASS_BYTES[class].fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
        Some(value.saturating_sub(size))
    });
}

fn record(ptr: *mut u8, size: usize) {
    count_alloc(size);
    if size < TRACE_MIN {
        return;
    }
    let Some(_guard) = Guard::enter() else {
        return;
    };
    let stack = format!("{:#?}", Backtrace::force_capture());
    if let Ok(mut tracker) = tracker().lock() {
        tracker.live_bytes = tracker.live_bytes.saturating_add(size);
        tracker.live.insert(ptr as usize, (size, stack.clone()));
        let entry = tracker.by_stack.entry(stack).or_insert((0, 0));
        entry.0 += 1;
        entry.1 += size;
    }
}

fn forget(ptr: *mut u8, size: usize) {
    count_free(size);
    if size < TRACE_MIN {
        return;
    }
    let Some(_guard) = Guard::enter() else {
        return;
    };
    if let Ok(mut tracker) = tracker().lock() {
        if let Some((stored_size, stack)) = tracker.live.remove(&(ptr as usize)) {
            tracker.live_bytes = tracker.live_bytes.saturating_sub(stored_size);
            if let Some(entry) = tracker.by_stack.get_mut(&stack) {
                entry.0 = entry.0.saturating_sub(1);
                entry.1 = entry.1.saturating_sub(stored_size);
                if entry.0 == 0 {
                    tracker.by_stack.remove(&stack);
                }
            }
        }
    }
}

/// Global allocator that records large live allocations with their backtraces.
pub struct TrackingAlloc;

unsafe impl GlobalAlloc for TrackingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            record(ptr, layout.size());
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        forget(ptr, layout.size());
        unsafe { System.dealloc(ptr, layout) };
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() {
            record(ptr, layout.size());
        }
        ptr
    }
}

/// Starts a background reporter that prints the largest live allocation stacks.
pub fn start_reporter() {
    std::thread::Builder::new()
        .name("alloc-trace-reporter".to_owned())
        .spawn(|| {
            loop {
                std::thread::sleep(Duration::from_secs(5));
                let total = LIVE_BYTES.load(Ordering::Relaxed);
                let allocated = TOTAL_ALLOCATED.load(Ordering::Relaxed);
                let count = LIVE_COUNT.load(Ordering::Relaxed);
                eprintln!(
                    "[alloc] live={:.1}MB blocks={count} cumulative={:.1}MB",
                    total as f64 / (1024.0 * 1024.0),
                    allocated as f64 / (1024.0 * 1024.0)
                );
                for (index, limit) in CLASSES.iter().enumerate() {
                    let blocks = CLASS_COUNT[index].load(Ordering::Relaxed);
                    let bytes = CLASS_BYTES[index].load(Ordering::Relaxed);
                    if blocks > 0 {
                        eprintln!(
                            "[alloc] <= {:>9} bytes: blocks={blocks} live={:.1}MB",
                            if *limit == usize::MAX {
                                "max".to_owned()
                            } else {
                                limit.to_string()
                            },
                            bytes as f64 / (1024.0 * 1024.0)
                        );
                    }
                }
                let Ok(tracker) = tracker().lock() else {
                    continue;
                };
                let mut stacks: Vec<(&String, &(usize, usize))> = tracker.by_stack.iter().collect();
                stacks.sort_by_key(|(_, entry)| std::cmp::Reverse(entry.1));
                eprintln!(
                    "[alloc] live={:.1}MB blocks={} stacks={}",
                    tracker.live_bytes as f64 / (1024.0 * 1024.0),
                    tracker.live.len(),
                    tracker.by_stack.len()
                );
                for (stack, (count, bytes)) in stacks.into_iter().take(5) {
                    eprintln!(
                        "[alloc] {:.1}MB blocks={} stack={}",
                        *bytes as f64 / (1024.0 * 1024.0),
                        count,
                        stack.lines().take(8).collect::<Vec<_>>().join(" | ")
                    );
                }
            }
        })
        .expect("spawn allocation reporter");
}
