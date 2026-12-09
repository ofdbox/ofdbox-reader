//! wgpu adapter probe: lists every adapter wgpu can see and reports which one the renderer picks.
//!
//!   cargo run -p ofdbox-reader-engine --example gpu-probe

use std::time::Instant;

use ofdbox_folio::render::WgpuContext;

fn main() {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
        backends: wgpu::Backends::all(),
        ..Default::default()
    });

    println!("=== adapters ===");
    for adapter in instance.enumerate_adapters(wgpu::Backends::all()) {
        let info = adapter.get_info();
        println!(
            "backend={:?} type={:?} name={:?} driver={:?} driver_info={:?} vendor=0x{:x} device=0x{:x}",
            info.backend,
            info.device_type,
            info.name,
            info.driver,
            info.driver_info,
            info.vendor,
            info.device
        );
    }

    println!("\n=== default selection (what folio's WgpuContext uses) ===");
    let started = Instant::now();
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()));
    match adapter {
        Ok(adapter) => {
            let info = adapter.get_info();
            println!(
                "selected backend={:?} type={:?} name={:?} ({:.0} ms)",
                info.backend,
                info.device_type,
                info.name,
                started.elapsed().as_secs_f64() * 1000.0
            );
            println!("features: {:?}", adapter.features());
            let limits = adapter.limits();
            println!(
                "limits: max_texture_dimension_2d={} max_buffer_size={} max_compute_workgroups_per_dimension={}",
                limits.max_texture_dimension_2d,
                limits.max_buffer_size,
                limits.max_compute_workgroups_per_dimension
            );
        }
        Err(error) => println!("no default adapter: {error}"),
    }

    println!("\n=== high-performance selection ===");
    let high = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }));
    match high {
        Ok(adapter) => {
            let info = adapter.get_info();
            println!(
                "selected backend={:?} type={:?} name={:?}",
                info.backend, info.device_type, info.name
            );
        }
        Err(error) => println!("no high-performance adapter: {error}"),
    }

    println!("\n=== backend availability ===");
    for (name, backends) in [
        ("dx12", wgpu::Backends::DX12),
        ("vulkan", wgpu::Backends::VULKAN),
        ("gl", wgpu::Backends::GL),
    ] {
        let list: Vec<String> = instance
            .enumerate_adapters(backends)
            .iter()
            .map(|adapter| format!("{:?}", adapter.get_info().name))
            .collect();
        println!("{name}: {} adapter(s) {:?}", list.len(), list);
    }

    println!("\n=== folio WgpuContext::new_blocking ===");
    let started = Instant::now();
    match WgpuContext::new_blocking() {
        Ok(context) => {
            println!(
                "context ready in {:.0} ms",
                started.elapsed().as_secs_f64() * 1000.0
            );
            drop(context);
        }
        Err(error) => println!("context failed: {error}"),
    }
}
