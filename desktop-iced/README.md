# desktop-iced（验证原型）

目标：验证「**打开文档 + wgpu 渲染**」在 iced 桌面端能不能跑通，并且**和 iced 共享同一个 wgpu 27 设备（零拷贝）**。
最小 UI，不做阅读器完整界面。（原 `desktop`（Dioxus/wry）保留不动。）

## 线程模型（重要）

**文档解析不在 UI 线程**：`ViewCore` 内部的 `DocumentSource` 不是 `Send`，不能跨线程搬运，
所以用一个常驻的「文档线程」持有 `ViewCore`，UI 通过 channel 发请求、收 `Arc<Page>`：

```text
UI 线程（iced）
  ├─ 打开文件 / 翻页 / 缩放 → WorkerCommand channel
  └─ Arc<Page> ← WorkerEvent channel ← 文档线程（读文件 / open_bytes / page() 解析）
       └─ Primitive::prepare：wgpu 渲染页面 → 纹理（12~24ms）
```

- 打开文档、翻页时的**解析**（本地实测 ~100ms/页）都在后台线程，UI 不会卡住；
- 旧页结果晚到会自动丢弃（按页码判断）。

**仍在 UI 线程的部分**：

| 工作 | 耗时 | 说明 |
|---|---|---|
| wgpu 渲染页面（`Primitive::prepare`） | 12~24 ms（热），首次 ~1 s | 首次是着色器编译，走驱动缓存后很快 |
| CPU 回退渲染（vello_cpu） | 50~400 ms | 含图片以外的降级页面才触发 |
| 文件对话框 | 取决用户操作 | 原生模态框，关闭后恢复 |

另外页面纹理的 DPI 现在**量化到 16 的桶**：拖动窗口改大小时不会每一帧都重渲染整页。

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
- 页面纹理只在「翻页 / 缩放 / 窗口尺寸变化 / 切换渲染后端」时重建，之后每帧只做一次纹理采样。

## 什么情况下会回退 CPU

回退判断在 `scene_supported_with(scene, &backend.capabilities())`（reader-view），**按 folio wgpu 后端声明的能力**判断：

| 绘制内容 | wgpu 后端 | 处理 |
|---|---|---|
| 纯色填充路径 / 描边 / 线性渐变 / 裁剪 / 文字轮廓 | ✅ | GPU |
| **图片** | ✅（`images: true`） | GPU |
| 径向渐变 | ❌ 会被压成纯色（降级） | 整页回退 CPU |
| 渐变填充的文字 | ❌ | 整页回退 CPU |
| 渐变描边 | ❌ | 整页回退 CPU |

> 注：Fixed IR 里没有混合模式字段（PDF 的 blend mode 在 IR 构建阶段就没有保留），所以
> 「混合模式」不是这里的实际缺口；真正的缺口只有径向渐变 / 非纯色文本或描边。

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

**含图片的页面也走 GPU**（Multiple.ofd 第 1 页 / 核酸检测发票，图片由 wgpu 后端绘制）：

![image gpu](shot_image_gpu.png)

![invoice gpu](shot_invoice_gpu.png)

## 实测（Multiple.ofd / 发票，窗口 1100×820）

| 页面 | 后端 | 尺寸 | 耗时 |
|---|---|---|---|
| Multiple 第 3 页 | GPU（零拷贝） | 778×1100 @94 DPI | **12~24 ms** |
| Multiple 第 3 页 | CPU（vello_cpu） | 778×1100 @94 DPI | **50~56 ms** |
| Multiple 第 1 页（含图片） | GPU（零拷贝） | 778×1100 @94 DPI | ~70 ms |
| 核酸检测发票（含 3 张图片） | GPU（零拷贝） | 1626×1084 @196 DPI | ~385 ms |

> 首次运行 GPU 会含着色器编译（~1 秒），之后走驱动缓存；数字来自 `dev` profile。
> 早期用 `WgpuRasterizer::rasterize`（带 `read_rgba`）测到的 2~3 秒主要是**回读开销**，
> 不是渲染本身——零拷贝后 GPU 比 CPU 快约 3 倍。

## 结论

1. ✅ **链路打通**：打开文档（按钮/命令行）→ folio wgpu 后端（共享 iced 设备）→ 自定义 shader 原语贴图，零回读；
2. ✅ wgpu 版本对齐问题解决（folio `gpu27` + reader-view `wgpu27`）；
3. ✅ 零拷贝下 GPU 渲染实测比 CPU 快约 3 倍；图片页面同样走 GPU；
4. ⚠️ 还剩径向渐变 / 渐变文字 / 渐变描边三类页面会整页回退 CPU——要消除回退需要 folio 的 wgpu 后端补这些绘制能力；
5. 下一步：tile 队列 + 滚动缩放（复用 `web_tiles` 思路，换成纹理缓存），再补完整 UI。
