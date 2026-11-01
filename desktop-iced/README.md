# desktop-iced（验证原型）

目标：验证「**打开文档 + wgpu 渲染**」在 iced 桌面端能不能跑通。最小 UI，不做阅读器完整界面。
（原 `desktop`（Dioxus/wry）保留不动。）

## 运行

```powershell
cargo run -p ofdbox-reader-desktop-iced -- <文档路径> [起始页码]
```

键盘操作：`←/PageUp` 上一页，`→/PageDown/Space/Enter` 下一页，`+/-` 缩放，`r` 重新打开。

调试：设置环境变量 `DI_RENDER_AGAIN=1` 会连续渲染两次，用来区分首次渲染（管线/着色器编译）和后续渲染的耗时。

## 实现

| 步骤 | 用的东西 |
|---|---|
| 打开文档 | `ViewCore::open_bytes`（ofdbox-reader-view） |
| 页面渲染 | `WgpuRasterizer::new()` + `Rasterizer::rasterize`（folio 的 **wgpu 后端**，整页 → RGBA） |
| 显示 | iced `image::Handle::from_rgba` + `image` widget |
| 状态 | 底部状态栏：文件名 / 页码 / 后端 / DPI / 分辨率 / 耗时 |

渲染是 **wgpu GPU 渲染 + 回读**：`WgpuRasterizer` 内部走 folio 的 wgpu 后端，
渲染到纹理后 `read_rgba` 拿回 CPU，再交给 iced 显示。

## 截图

![Multiple.ofd 第 1 页（含图片，CPU 回退）](screenshot.png)

![Multiple.ofd 第 2 页（纯 wgpu 后端）](shot_page2.png)

## 实测结果（`Multiple.ofd`，144 DPI，1191×1684）

| 页 | 对象数（Text+Path） | 后端 | 首次渲染 | 第二次渲染 |
|---|---|---|---|---|
| page 1 | 1691（含 1 张图片） | **CPU 回退** | 701 ms | — |
| page 2 | 1712 | **wgpu** | 2810 ms | 2209 ms |
| page 3 | 1613 | wgpu | 2504 ms | 1934 ms |
| page 4 | 471 | wgpu | 1451 ms | 948 ms |
| 发票（含 3 张图片） | 116 | CPU 回退 | 509 ms | — |

> 这些数字是 `dev` profile（依赖 opt-level 3、工作区 crate opt-level 1）下测的，release 会更快，
> 但相对关系已经很说明问题。

## 结论（重要）

1. **链路通了**：打开文档 → folio wgpu 后端渲染 → readback → iced 显示，翻页/缩放都可用；
2. **wgpu 后端目前是"逐对象 dispatch"**，文本/路径密集页上比 vello_cpu 慢 2~3 倍
   （page 2：wgpu 2.2 s vs page 1 的 CPU 0.7 s；耗时基本随对象数线性增长，约 0.5~0.6 ms/对象）。
   要发挥 GPU 优势，folio 的 wgpu 后端需要做**批处理**（合并 draw/dispatch、减少回读）；
3. **含图片/混合模式的页会整页回退到 CPU**（`scene_supported` 判定），所以当前 wgpu 后端
   覆盖不了真实文档的常见页面；
4. **wgpu 版本不一致**：iced 0.14 用 wgpu 27，`ofdbox-reader-view` 的 wgpu 后端用 wgpu 30，
   所以现在是"渲染 → 回读"而不是零拷贝。要做零拷贝（共享 iced 的 device、在 iced 的
   render pass 里直接画），需要先对齐两边 wgpu 版本，再按 `../../iced-demo` 的 `shader` 原语接入。

## 下一步（如果 iced 定案）

1. 对齐 wgpu 版本（27 或 30），把 `WgpuRasterizer::with_device_queue(iced_device, iced_queue)`
   接进 iced 的自定义 `shader` 原语，去掉 readback；
2. folio wgpu 后端补图片/混合模式 + 批处理优化（否则真机页面还是回退 CPU）；
3. 加 tile 队列 + 滚动/缩放（复用 web 端 `web_tiles` 的思路，换成 wgpu 纹理）；
4. 再补 UI（工具栏/侧栏/缩略图）。
