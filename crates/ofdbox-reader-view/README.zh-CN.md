# ofdbox-reader-view（显示核心）

[English](README.md) | 简体中文

把「文档内容怎么显示」从 UI 框架里抽出来的第一阶段实现。外部 UI 只负责提供
可绘制区域和视图参数，核心输出「这一帧画哪些 tile、哪里脏了、overlay 是什么」。

## 分层

```
UI（iced 桌面应用；未来的 web / 移动端）
  │ set_viewport / set_zoom / set_mode / set_scroll / set_highlights
  ▼
ViewCore（纯逻辑，无 IO / 无 JS / 无 GPU 依赖）
  │ plan() → FramePlan { tiles, placements, overlays, dirty }
  ▼
Rasterizer（vello_cpu / wgpu）        TileCache（LRU）
  │ rasterize(page, TileView) → TileImage
  ▼
Presenter（wasm putImageData / 每 tile PNG URL / native wgpu 纹理）
```

## 已实现（M0–M4）

| 阶段 | 内容 | 状态 |
|---|---|---|
| M0 | `ViewCore`、显示模式/缩放数学、`DocumentLayout`、`TileGrid`、`FramePlan/DirtySet`、单元测试 | ✅ 36 tests |
| M1 | `ofdbox-folio-render::RenderRegion`（CPU 区域光栅）+ `CpuRasterizer` + `TileCache` LRU | ✅ 含像素级区域一致性测试 |
| M2 | `canvas2d Presenter`（wasm 编译通过）、overlay（搜索高亮/选区）、连续滚动/分页 tile 计划、缩略图、headless 帧合成 | ✅ 41 tests |
| M3 | `WgpuRasterizer`（复用 folio compute 后端、外部 Device/Queue、区域渲染、能力检测 + CPU 回退） | ✅ 在无 tao 的独立 workspace 验证：向量页 CPU/GPU 差异 0.165%（抗锯齿），图片页自动回退差异 0% |
| M4 | 桌面 `ofdbox://tile/{page}/{dpi}/{col}/{row}.png?g={gen}` 自定义协议 + `TileService` + `webview_tiles()` | ✅ desktop 编译通过；页面区 UI 换用待做 |

## 用法

```rust
use ofdbox_reader_view::{DisplayMode, TileSource, compose_png};

let mut source = TileSource::new(96 * 1024 * 1024);
source.open_bytes(bytes)?;
let core = source.core_mut();
core.set_viewport((1280.0, 900.0), 1.0);   // CSS 尺寸 + devicePixelRatio
core.set_mode(DisplayMode::FitWidth);
let frame = source.plan_frame()?;           // 缺失 tile 会在此光栅化
let png = compose_png(&frame.plan, source.cache_mut())?;
```

命令行验证（会生成帧图）：

```text
cargo run -p ofdbox-reader-view --example render_frame -- <doc.ofd> out.png [zoom]
```

自定义协议（桌面）：

```rust
// desktop/src/main.rs 已注册：
Config::new().with_custom_protocol("ofdbox", |_id, request| { ... })
// 打开文档后 desktop/src/tiles.rs 负责按 URL 返回 PNG
```

## 已知问题

1. **wgpu 大版本分裂**：桌面应用用 iced 0.14，锁在 wgpu 27，因此这里构建的是 `wgpu27`
   后端并与 iced 共享 device（零拷贝）。`wgpu30` feature 仍保留，供未来自建 device/窗口的
   外壳使用。
2. **wgpu 后端依赖 compute**：渲染管线是 compute 实现，需要 Vulkan/Metal/DX12（浏览器里是
   WebGPU）；没有 WebGL2 路径，`vello_cpu` 仍是回退后端，按场景由 `scene_supported_with`
   选择。
3. **wasm presenter 目前无人使用**：`present::canvas2d` 与 `canvas` feature 仍可在 wasm32
   编译，但自 2026-11 移除 Dioxus web 前端后没有调用方。
