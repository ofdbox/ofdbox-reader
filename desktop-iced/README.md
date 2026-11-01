# desktop-iced（验证原型）

目标：验证「**打开文档 + wgpu 渲染**」在 iced 桌面端能不能跑通，并且**和 iced 共享同一个 wgpu 27 设备（零拷贝）**。
最小 UI，不做阅读器完整界面。（原 `desktop`（Dioxus/wry）保留不动。）

## 运行

```powershell
cargo run -p ofdbox-reader-desktop-iced
```

启动后点左上角「**打开文件**」选择文档（`.ofd` / `.pdf` / `.docx`）。
也支持命令行直接传文件（方便调试）：`-- <文档路径> [起始页码]`。

工具栏：打开文件 / 上一页 / 下一页 / 放大 / 缩小 / **GPU 渲染开关**（打开 = GPU，关闭 = 强制 CPU）。
键盘：`←/PageUp` 上一页，`→/PageDown/Space/Enter` 下一页，`+/-` 缩放，`r` 重新打开。

## 渲染链路（零拷贝）

```text
iced 的 wgpu 27 device/queue
  └─ WgpuContext::from_device_queue(iced_device, iced_queue)   ← 与 iced 共享设备
       └─ WgpuBackend::render_region                            ← folio 的 wgpu compute 后端
            └─ WgpuTarget 纹理（Rgba8Unorm，页面渲染结果）
                 └─ iced 自定义 shader 原语：全屏四边形采样纹理，贴进 iced 的目标纹理
```

- 没有任何 CPU 回读（`read_rgba` 不再使用）；
- 页面纹理只在「翻页 / 缩放 / 窗口尺寸变化 / 切换渲染后端」时重建，之后每帧只做一次纹理采样；
- **后端选择**：
  - GPU（默认）：folio wgpu 后端；页面含图片/混合模式时自动回退 CPU；
  - CPU：强制 `vello_cpu` 渲染，再上传成纹理。

## 相关适配（folio 新增 wgpu27 支持）

folio 通过 feature 选择 wgpu 大版本：`gpu27` / `gpu30`（二选一，同时开会 compile_error）。
`ofdbox-reader-view` 同步支持：

```toml
# crates/ofdbox-reader-view/Cargo.toml
wgpu   = ["wgpu30"]                                    # 兼容别名
wgpu30 = ["ofdbox-folio/gpu30", "dep:wgpu"]
wgpu27 = ["ofdbox-folio/gpu27", "dep:wgpu27"]
```

`desktop-iced` 用 `features = ["wgpu27"]`，与 iced 0.14 的 wgpu 27 对齐。

## 截图

启动后（未打开文档）：

![empty](shot_empty.png)

GPU 渲染（Multiple.ofd 第 3 页，零拷贝）：

![gpu](shot_gpu.png)

切换成 CPU 渲染（同一页，vello_cpu）：

![cpu](shot_cpu.png)

GPU 模式下页面含图片时自动回退 CPU（第 1 页）：

![cpu fallback](shot_cpufallback.png)

## 实测（Multiple.ofd，窗口 1100×820，94 DPI，778×1100）

| 页 / 后端 | 说明 | 耗时 |
|---|---|---|
| page 3 · GPU | 零拷贝（着色器缓存已热） | **12~24 ms** |
| page 3 · CPU | vello_cpu | **50~56 ms** |
| page 2 · GPU | 零拷贝（首次运行含着色器编译） | 首次 ~1.1 s，热后 **16 ms** |
| page 1 · GPU | 含图片，回退 CPU | ~60 ms |

> 重要修正：之前用 `WgpuRasterizer::rasterize`（带 `read_rgba` 回读）测到的 2~3 秒主要是
> **回读开销**，不是渲染本身。零拷贝链路下 GPU 渲染比 vello_cpu 快约 3 倍；
> 首次运行的那 1 秒是 wgpu/D3D12 着色器编译，之后走驱动缓存。
> 数字来自 `dev` profile（依赖 opt-level 3）。

## 结论

1. ✅ **链路打通**：打开文档（按钮/命令行）→ folio wgpu 后端（共享 iced 设备）→ 自定义 shader 原语贴图，零回读；
2. ✅ wgpu 版本对齐问题解决（folio `gpu27` + reader-view `wgpu27`）；
3. ✅ 零拷贝下 GPU 渲染实测比 CPU 快约 3 倍；
4. ⚠️ 图片/混合模式页面仍会回退 CPU（folio wgpu 后端尚未覆盖），真实文档里很常见——需要 folio 侧补齐；
5. 下一步：tile 队列 + 滚动缩放（复用 `web_tiles` 思路，换成纹理缓存），再补完整 UI。
