# ofdbox-reader-view（显示核心）

[English](README.md) | 简体中文

把「文档内容怎么显示」从 UI 框架里抽出来的第一阶段实现。外部 UI 只负责提供
可绘制区域和视图参数，核心输出「这一帧画哪些 tile、哪里脏了、overlay 是什么」。

## 分层

```
UI（web / desktop-webview / 未来 native）
  │ set_viewport / set_zoom / set_mode / set_scroll / set_highlights
  ▼
ViewCore（纯逻辑，无 IO / 无 JS / 无 GPU 依赖）
  │ plan() → FramePlan { tiles, placements, overlays, dirty }
  ▼
Rasterizer（vello_cpu / wgpu）        TileCache（LRU）
  │ rasterize(page, TileView) → TileImage
  ▼
Presenter（canvas2d / 桌面自定义协议 / 未来 native 纹理）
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

1. **wgpu 30 与 dioxus-desktop（tao/webview2）的 windows crate 版本冲突**：
   tao 依赖 `windows ^0.61`，wgpu-hal 30 的 dx12 后端需要 `windows ^0.62`，
   而 `gpu-allocator` 的 `>=0.53,<=0.62` 在同一个 workspace lock 里会统一到
   0.61，导致 wgpu-hal 的 dx12 代码类型不匹配而编译失败。
   - 已用不含 tao 的独立 workspace 验证 wgpu 区域光栅：向量页与 CPU 差异
     0.165%（仅抗锯齿），含图片页自动 CPU 回退差异 0%。
   - 阶段一（web/桌面 webview）保持 vello_cpu；阶段二 native（winit，无 tao）
     可直接启用 wgpu，或临时把 `gpu-allocator` patch 到固定 `windows = "0.62"`
     的 vendored 版本。
2. **Web 的 wgpu 后端 = WebGPU-only**：现有 compute 管线依赖 WebGPU，
   WebGL2 不支持 compute，因此 web 端保持 vello_cpu 基线、wgpu 渐进增强。
3. **UI 接线尚未完成**：PageStage 仍是 `<img data:...>`；下一步把页面区换成
   `webview_tiles(&plan)` 拼接的 `<img>`（桌面协议图）或 `Canvas2dPresenter`。
