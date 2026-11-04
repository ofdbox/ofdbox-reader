//! Diagnostic helper: create folio wgpu contexts and report the results.
//!
//! Usage: `cargo run --example wgpu_device_test --features wgpu27 [count]`
//! Useful with `WGPU_BACKEND` / `WGPU_VALIDATION` / `WGPU_DEBUG` to reproduce backend
//! initialization failures without starting a window.

fn main() {
    let count = std::env::args()
        .nth(1)
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(1);
    let mut contexts = Vec::new();
    for index in 0..count {
        match ofdbox_folio::render::WgpuContext::new_blocking() {
            Ok(context) => {
                println!(
                    "device {index}: ok (features={:?})",
                    context.device().features()
                );
                contexts.push(context);
            }
            Err(error) => {
                println!("device {index}: failed: {error}");
                std::process::exit(1);
            }
        }
    }
    println!("created {count} device(s)");
}
