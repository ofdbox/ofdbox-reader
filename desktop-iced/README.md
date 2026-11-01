# desktop-iced（验证原型）

目标：验证「**打开文档 + wgpu 渲染**」在 iced 桌面端能不能跑通，并且**和 iced 共享同一个 wgpu 27 设备（零拷贝）**。
最小 UI，不做阅读器完整界面。（原 `desktop`（Dioxus/wry）保留不动。）

## 运行

```powershell
cargo run -p ofdbox-reader-desktop-iced
```

启动后点左上角「**打开文件**」选择文档（`.ofd` / `.pdf` / `.docx`）。
也支持命令行直接传文件（方便调试）：`-- <文档路径> [起始页码]`。

工具栏：打开文件 / 上一页 / 下一页 / 放大 / 缩小；键盘同样可用：
`←/PageUp` 上一页，`→/PageDown/Space/Enter` 下一页，`+/-` 缩放，`r` 重新打开。

## 渲染链路（零拷贝）

```text
iced 的 wgpu 27 device/queue
  └─ WgpuContext::from_device_queue(iced_device, iced_queue)   ← 与 iced 共享设备
       └─ WgpuBackend::render_region                            ← folio 的 wgpu compute 后端
            └─ WgpuTarget 纹理（Rgba8Unorm，页面渲染结果）
                 └─ iced 自定义 shader 原语：全屏四边形采样纹理，贴进 iced 的目标纹理
```

- 没有任何 CPU 回读（`read_rgba` 不再使用）；
- 页面纹理只在「翻页 / 缩放 / 窗口尺寸变化」时重建，之后每帧只做一次纹理采样；
- wgpu 后端不支持的页面（含图片/混合模式）回退 `vello_cpu`，再上传成纹理（只回退一次）。

## 相关适配（folio 新增 wgpu27 支持）

folio 现在通过 feature 选择 wgpu 大版本：`gpu27` / `gpu30`（二选一，同时开会 compile_error）。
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

打开 `Multiple.ofd` 第 2 页（wgpu 后端，零拷贝）：

![opened](shot_opened.png)

wgpu 后端不支持的页面自动回退 CPU（第 1 页含图片）：

![cpu fallback](shot_cpufallback.png)

## 实测（Multiple.ofd，窗口 1100×820，适配 DPI ≈ 99）

| 页 | 后端 | 尺寸 | 耗时 |
|---|---|---|---|
| page 2 | **wgpu（零拷贝）** | 823×1163 | 1143 ms |
| page 1（含图片） | CPU 回退 | 823×1163 | 63 ms |

> 数字来自 `dev` profile。注意：**文本/路径密集页上 wgpu 后端仍然比 vello_cpu 慢很多**
> （逐对象 dispatch，约 0.5~0.7 ms/对象），零拷贝省掉的是「回读 + 上传」，不是渲染本身。

## 结论

1. ✅ **链路打通**：打开文档（按钮/命令行）→ folio wgpu 后端（共享 iced 设备）→ 自定义 shader 原语贴图，零回读；
2. ✅ wgpu 版本对齐问题解决（folio `gpu27` + reader-view `wgpu27`）；
3. ⚠️ folio 的 wgpu 后端本身在文本密集页上偏慢，且图片/混合模式页面会回退 CPU——要真正用它做阅读器主渲染器，需要 folio 侧做批处理 + 补图片支持；
4. 下一步：tile 队列 + 滚动缩放（复用 `web_tiles` 思路，换成纹理缓存），再补完整 UI。
