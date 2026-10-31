use dioxus::prelude::*;

use ofdbox_reader_core::TextPosition;
use ofdbox_reader_view::{
    TILE_PX, TileKey, dpi_bucket, page_device_size, tile_range, tile_size, tile_uri_at,
};

use crate::ReaderHandle;
use crate::theme::{COLUMN_PAD, PAGE_GAP, STAGE_PAD};
use crate::use_reader::page_display_size;

/// 页面显示区域的 props。
#[derive(Props, Clone, PartialEq)]
pub struct PageStageProps {
    /// 阅读器状态，用于命中测试与选择。
    pub reader: ReaderHandle,
    /// 当前页图片（data URL）；tile 渲染时为空。
    pub url: Option<String>,
    /// 是否正在渲染。
    pub loading: bool,
    /// 错误文本。
    pub error: Option<String>,
    /// 是否显示空状态。
    pub empty: bool,
    /// 错误状态下的重试动作。
    #[props(default)]
    pub on_retry: Option<EventHandler<()>>,
}

/// 拖拽选择状态：锚点与当前焦点。
#[derive(Clone, Copy, PartialEq)]
struct Drag {
    anchor: TextPosition,
    focus: TextPosition,
}

/// 预取边距（CSS px）：可视区域外多取一圈 tile，滚动时不会先露出空白。
///
/// JS 侧跟踪滚动时也按同样的量级做量化（见 `track_scroll` 里的 96px），
/// 量化步长必须小于这个边距，否则快速滚动会看到未加载的空白条。
const TILE_PREFETCH: f64 = 256.0;

/// 一块 tile 在页面框里的位置（CSS px，相对页面左上角）。
#[derive(Clone, PartialEq, Debug)]
struct TileSpec {
    /// 缓存键（页/DPI/列/行）。
    tile: TileKey,
    /// Dioxus 列表 key。
    key: String,
    /// tile URL；Web 端 blob 还没就绪时为空（该 tile 先不渲染）。
    url: String,
    /// 左边距。
    left: f64,
    /// 上边距。
    top: f64,
    /// 宽。
    width: f64,
    /// 高。
    height: f64,
}

impl TileSpec {
    /// 绝对定位样式。
    ///
    /// 宽高各多铺 0.5px：非整数设备像素比下，相邻 tile 按小数像素定位会留下
    /// 发丝一样的缝；多出的部分被页面框的 `overflow: hidden` 裁掉。
    fn style(&self) -> String {
        format!(
            "left:{:.2}px;top:{:.2}px;width:{:.2}px;height:{:.2}px;",
            self.left,
            self.top,
            self.width + 0.5,
            self.height + 0.5
        )
    }
}

/// tile URL 的来源。
enum TileUrlSource<'a> {
    /// 桌面端：自定义协议（Windows 上是 `http://ofdbox.localhost/tile`）。
    Http(&'a str),
    /// Web 端：wasm 侧光栅化后的 blob URL。
    Blob,
}

/// 一次 tile 计算的公共参数。
struct TileContext<'a> {
    /// 水平滚动量（CSS px）。
    scroll_left: f64,
    /// 垂直滚动量（CSS px）。
    scroll_top: f64,
    /// 视口尺寸（CSS px，含内边距）。
    client: (f64, f64),
    /// 设备像素比。
    dpr: f64,
    /// 渲染 DPI（已量化成整数桶）。
    dpi: u32,
    /// tile URL 来源。
    url_source: TileUrlSource<'a>,
    /// 内容代数。
    generation: u64,
}

/// 一页在滚动内容里的位置与显示尺寸。
#[derive(Clone, Copy, Debug)]
struct PageBox {
    /// 页索引。
    page: usize,
    /// 页面尺寸（毫米）。
    mm: (f64, f64),
    /// 显示尺寸（CSS px）。
    size: (f64, f64),
    /// 上边界（滚动内容坐标，CSS px）。
    top: f64,
    /// 左边界（滚动内容坐标，CSS px）。
    left: f64,
}

/// 计算当前视图下每页的位置；单页视图只返回当前页。
fn page_boxes(
    page_sizes: &[(f64, f64)],
    zoom: f64,
    client: (f64, f64),
    continuous: bool,
    current: usize,
    page_size: (f64, f64),
    display: (f64, f64),
) -> Vec<PageBox> {
    let available = (client.0 - 2.0 * STAGE_PAD).max(0.0);
    if continuous {
        let mut boxes = Vec::with_capacity(page_sizes.len());
        let mut top = STAGE_PAD + COLUMN_PAD;
        for (index, page) in page_sizes.iter().copied().enumerate() {
            let size = page_display_size(zoom, page);
            let left = STAGE_PAD + ((available - size.0) / 2.0).max(0.0);
            boxes.push(PageBox {
                page: index,
                mm: page,
                size,
                top,
                left,
            });
            top += size.1 + PAGE_GAP;
        }
        boxes
    } else {
        let left = STAGE_PAD + ((available - display.0) / 2.0).max(0.0);
        vec![PageBox {
            page: current,
            mm: page_size,
            size: display,
            top: STAGE_PAD,
            left,
        }]
    }
}

/// 计算一页与「视口 + 预取边距」相交的 tile 网格。
///
/// 返回 `(页面设备像素尺寸, (col0, col1, row0, row1))`；与视口不相交时返回 `None`。
fn page_tile_grid(
    ctx: &TileContext<'_>,
    page_mm: (f64, f64),
    page_css: (f64, f64),
    page_top: f64,
    page_left: f64,
) -> Option<((u32, u32), (u32, u32, u32, u32))> {
    if page_css.0 <= 0.0 || page_css.1 <= 0.0 || ctx.dpr <= 0.0 {
        return None;
    }

    // 视口在页面局部坐标里的范围，再往外扩一圈预取边距。
    let x0 = ctx.scroll_left - page_left - TILE_PREFETCH;
    let x1 = ctx.scroll_left + ctx.client.0 - page_left + TILE_PREFETCH;
    let y0 = ctx.scroll_top - page_top - TILE_PREFETCH;
    let y1 = ctx.scroll_top + ctx.client.1 - page_top + TILE_PREFETCH;
    if x1 <= 0.0 || y1 <= 0.0 || x0 >= page_css.0 || y0 >= page_css.1 {
        return None;
    }

    let device = page_device_size(page_mm, f64::from(ctx.dpi));
    let px0 = (x0.max(0.0) * ctx.dpr).floor().max(0.0) as u32;
    let py0 = (y0.max(0.0) * ctx.dpr).floor().max(0.0) as u32;
    let px1 = (x1.min(page_css.0) * ctx.dpr).ceil().max(0.0) as u32;
    let py1 = (y1.min(page_css.1) * ctx.dpr).ceil().max(0.0) as u32;
    let range = tile_range(device, (px0, py0, px1, py1))?;
    Some((device, range))
}

/// 计算一页当前需要加载的 tile。
///
/// 只返回与「视口 + 预取边距」相交的 tile；位置是页面内的 CSS 坐标，页面框本身
/// 仍由浏览器布局并负责滚动，所以滚动时不需要重新定位已加载的 tile。
fn page_tiles(
    ctx: &TileContext<'_>,
    page: usize,
    page_mm: (f64, f64),
    page_css: (f64, f64),
    page_top: f64,
    page_left: f64,
) -> Vec<TileSpec> {
    let Some((device, (col0, col1, row0, row1))) =
        page_tile_grid(ctx, page_mm, page_css, page_top, page_left)
    else {
        return Vec::new();
    };

    let mut tiles = Vec::with_capacity(((col1 - col0 + 1) * (row1 - row0 + 1)) as usize);
    for row in row0..=row1 {
        for col in col0..=col1 {
            let (width, height) = tile_size(device, col, row);
            let tile = TileKey::new(page, ctx.dpi, col, row);
            let url = match ctx.url_source {
                TileUrlSource::Http(base) => tile_uri_at(base, &tile, ctx.generation),
                // blob 还没光栅化好时先跳过，等就绪后的重绘再补上。
                TileUrlSource::Blob => match crate::web_tiles::url(&tile) {
                    Some(url) => url,
                    None => continue,
                },
            };
            tiles.push(TileSpec {
                tile,
                key: format!("{page}/{}/{col}/{row}", ctx.dpi),
                url,
                left: f64::from(col * TILE_PX) / ctx.dpr,
                top: f64::from(row * TILE_PX) / ctx.dpr,
                width: f64::from(width) / ctx.dpr,
                height: f64::from(height) / ctx.dpr,
            });
        }
    }
    tiles
}

/// Web 端整页渲染的设备像素上限。
///
/// 每块 tile 都要重新遍历整页场景：实测（报纸页 171 DPI）35 块 tile 合计约
/// 600 ms，而整页只遍历一次约 110 ms。页面不算大时整页渲染反而快得多，
/// 只有放大到页面很大时才退回 tile（只画可视区域）。
const WEB_PAGE_PIXEL_LIMIT: u64 = 8_000_000;

/// 这一页在 Web 端是否适合整页渲染。
fn web_page_image_ok(page_mm: (f64, f64), dpi: u32) -> bool {
    let (width, height) = page_device_size(page_mm, f64::from(dpi));
    u64::from(width) * u64::from(height) <= WEB_PAGE_PIXEL_LIMIT
}

/// Web 端：把当前可见的页 / tile 规划成任务，按「离视口中心距离」排好序。
///
/// 排序是「远的在前、近的在后」：任务压栈后后进先出，所以出栈时最近的先光栅化。
fn plan_web_jobs(ctx: &TileContext<'_>, boxes: &[PageBox]) -> Vec<crate::web_tiles::Job> {
    use crate::web_tiles::Job;
    if !matches!(ctx.url_source, TileUrlSource::Blob) {
        return Vec::new();
    }
    let center_x = ctx.scroll_left + ctx.client.0 / 2.0;
    let center_y = ctx.scroll_top + ctx.client.1 / 2.0;
    let mut jobs: Vec<(f64, Job)> = Vec::new();
    for page in boxes {
        if web_page_image_ok(page.mm, ctx.dpi) {
            let cx = page.left + page.size.0 / 2.0;
            let cy = page.top + page.size.1 / 2.0;
            jobs.push((
                distance(cx, cy, center_x, center_y),
                Job::Page {
                    page: page.page as u32,
                    dpi: ctx.dpi,
                },
            ));
            continue;
        }
        let Some((_, (col0, col1, row0, row1))) =
            page_tile_grid(ctx, page.mm, page.size, page.top, page.left)
        else {
            continue;
        };
        for row in row0..=row1 {
            for col in col0..=col1 {
                let cx =
                    page.left + (f64::from(col * TILE_PX) + f64::from(TILE_PX) / 2.0) / ctx.dpr;
                let cy = page.top + (f64::from(row * TILE_PX) + f64::from(TILE_PX) / 2.0) / ctx.dpr;
                jobs.push((
                    distance(cx, cy, center_x, center_y),
                    Job::Tile(TileKey::new(page.page, ctx.dpi, col, row)),
                ));
            }
        }
    }
    jobs.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    jobs.into_iter().map(|(_, job)| job).collect()
}

fn distance(x: f64, y: f64, center_x: f64, center_y: f64) -> f64 {
    ((x - center_x).powi(2) + (y - center_y).powi(2)).sqrt()
}

/// 当前页尺寸（毫米）：优先用渲染结果，拿不到时退回页尺寸表。
fn effective_page_size(reader: ReaderHandle, current: usize) -> (f64, f64) {
    let (width, height) = (reader.page_size)();
    if width > 0.0 && height > 0.0 {
        return (width, height);
    }
    (reader.page_sizes)()
        .get(current)
        .copied()
        .filter(|(width, height)| *width > 0.0 && *height > 0.0)
        .unwrap_or((210.0, 297.0))
}

/// 测量页面区的可用尺寸与设备像素比，并在窗口尺寸变化时持续更新。
fn measure_stage(mut reader: ReaderHandle, mut dpr: Signal<Option<f64>>) {
    spawn(async move {
        let mut eval = document::eval(
            r#"const stage = document.querySelector('.stage');
if (!stage) { dioxus.send(''); } else {
  const report = () => {
    const style = getComputedStyle(stage);
    const padX = parseFloat(style.paddingLeft) + parseFloat(style.paddingRight);
    const padY = parseFloat(style.paddingTop) + parseFloat(style.paddingBottom);
    const width = stage.clientWidth - padX;
    const height = stage.clientHeight - padY;
    if (width > 0 && height > 0) {
      dioxus.send(`${width} ${height} ${window.devicePixelRatio || 1}`);
    }
  };
  report();
  new ResizeObserver(report).observe(stage);
}"#,
        );
        while let Ok(text) = eval.recv::<String>().await {
            let mut parts = text.split_whitespace();
            let (Some(width), Some(height)) = (parts.next(), parts.next()) else {
                continue;
            };
            if let (Ok(width), Ok(height)) = (width.parse::<f64>(), height.parse::<f64>()) {
                reader.set_stage_size((width, height));
            }
            if let Some(scale) = parts.next().and_then(|value| value.parse::<f64>().ok())
                && scale.is_finite()
                && scale > 0.0
            {
                dpr.set(Some(scale));
            }
        }
    });
}

/// 跟踪 `.stage` 的滚动量，顺序固定为 `(left, top)`。
///
/// 用长驻 eval 在 JS 侧监听滚动、rAF 合并后回传：tile 规划和连续视图的懒加载
/// 共用这一份滚动数据，不依赖 Dioxus 的事件序列化路径，也不会每个滚动事件都
/// 往 Rust 跑一次往返。
fn track_scroll(mut scroll: Signal<(f64, f64)>) {
    spawn(async move {
        let mut eval = document::eval(
            r#"const stage = document.querySelector('.stage');
if (!stage) { dioxus.send(''); } else {
  let lastTop = -1e9;
  let lastLeft = -1e9;
    const report = () => {
    const left = stage.scrollLeft;
    const top = stage.scrollTop;
    if (Math.abs(top - lastTop) < 96 && Math.abs(left - lastLeft) < 96) return;
    lastTop = top;
    lastLeft = left;
    dioxus.send(`${left} ${top}`);
  };
  stage.addEventListener('scroll', () => requestAnimationFrame(report), { passive: true });
  report();
}"#,
        );
        while let Ok(text) = eval.recv::<String>().await {
            let mut parts = text.split_whitespace();
            let (Some(left), Some(top)) = (parts.next(), parts.next()) else {
                continue;
            };
            if let (Ok(left), Ok(top)) = (left.parse::<f64>(), top.parse::<f64>()) {
                // 顺序必须与 `TileContext` 的 scroll_left/scroll_top 一致。
                scroll.set((left, top));
            }
        }
    });
}

/// 桌面端和移动端共用的页面显示区域。
#[component]
pub fn PageStage(props: PageStageProps) -> Element {
    let PageStageProps {
        reader,
        url,
        loading,
        error,
        empty,
        on_retry,
    } = props;

    let mut drag = use_signal(|| None::<Drag>);
    let dpr = use_signal(|| None::<f64>);
    let scroll = use_signal(|| (0.0_f64, 0.0_f64));
    // tile 光栅化的防死循环计数：同一视口下连续光栅化次数有上限。
    let tile_passes = use_hook(|| std::rc::Rc::new(std::cell::Cell::new(0u32)));
    let tile_pass_key =
        use_hook(|| std::rc::Rc::new(std::cell::Cell::new((0i64, 0i64, 0usize, 0i64))));
    use_hook(move || measure_stage(reader, dpr));
    use_hook(move || track_scroll(scroll));

    let count = (reader.page_count)();
    let current = (reader.current_page)();
    let loading_message = (reader.loading_message)();
    let page_size = effective_page_size(reader, current);
    let highlights = (reader.selection_rects)();
    let zoom = (reader.zoom)();
    let stage = (reader.stage_size)();
    let continuous = (reader.continuous)();
    let page_urls = (reader.page_urls)();
    let page_sizes = (reader.page_sizes)();
    let scroll_pos = scroll();
    let scale = dpr();

    // 页面区还没测量出来时先用百分比兜底，测到后再切到精确像素。
    let measured = stage.0 > 1.0 && stage.1 > 1.0;
    let display = page_display_size(zoom, page_size);
    let page_style = if measured {
        format!("width:{:.1}px;height:{:.1}px;", display.0, display.1)
    } else {
        "width:100%;".to_owned()
    };

    // 视口尺寸含 `.stage` 的内边距：滚动量是从内边距外沿算起的。
    let client = (stage.0 + 2.0 * STAGE_PAD, stage.1 + 2.0 * STAGE_PAD);

    // tile 渲染：桌面端走自定义协议，Web 端走 wasm 侧 blob。
    let tile_base = (reader.tile_base)();
    let web_tiles_on = (reader.web_tiles)();
    let generation = (reader.tile_generation)();
    // 读一下 blob 版本号，新 tile 就绪时触发重绘。
    let _blob_epoch = (reader.tile_blob_epoch)();
    let tiles_on = (tile_base.is_some() || web_tiles_on) && scale.is_some_and(|scale| scale > 0.0);
    let tile_ctx = scale.filter(|_| tiles_on).map(|dpr| TileContext {
        scroll_left: scroll_pos.0,
        scroll_top: scroll_pos.1,
        client,
        dpr,
        dpi: dpi_bucket(96.0 * zoom * dpr),
        url_source: match tile_base.as_deref() {
            Some(base) => TileUrlSource::Http(base),
            None => TileUrlSource::Blob,
        },
        generation,
    });

    // 每页在滚动内容里的位置：渲染和 Web 端 tile 光栅化共用这一份。
    let boxes = page_boxes(
        &page_sizes,
        zoom,
        client,
        continuous,
        current,
        page_size,
        display,
    );

    // Web 端：低倍率下整页渲染，放大后再退回 tile。
    let web_dpi = tile_ctx.as_ref().map(|ctx| ctx.dpi);
    let web_page_image = |page: usize, mm: (f64, f64)| -> Option<String> {
        match (web_tiles_on, web_dpi) {
            (true, Some(dpi)) if web_page_image_ok(mm, dpi) => {
                crate::web_tiles::page_url(page, dpi)
            }
            _ => None,
        }
    };

    // 单页视图里当前页的整页图 / tile。
    let single_page_image = boxes
        .first()
        .and_then(|page| web_page_image(page.page, page.mm));
    let single_tiles = match &tile_ctx {
        Some(ctx) if measured && count > 0 && single_page_image.is_none() => boxes
            .first()
            .map(|page| page_tiles(ctx, page.page, page.mm, page.size, page.top, page.left))
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let to_page = move |x: f64, y: f64| -> Option<(f64, f64)> {
        let (width, height) = display;
        let (page_width, page_height) = page_size;
        if width <= 0.0 || height <= 0.0 || page_width <= 0.0 || page_height <= 0.0 {
            return None;
        }
        Some((x / width * page_width, y / height * page_height))
    };

    let update_selection = move |state: Drag| {
        let mut reader = reader;
        if let Ok(text) = reader.selection_text_between(state.anchor, state.focus) {
            reader.selected_text.set(Some(text));
        }
        if let Ok(pages) = reader.selection_rects_between(state.anchor, state.focus) {
            let rects = pages
                .into_iter()
                .find(|(page, _)| *page == current)
                .map(|(_, rects)| rects)
                .unwrap_or_default();
            reader.selection_rects.set(rects);
        }
    };

    // 非 tile 模式：连续视图按滚动位置懒加载整页图片。
    use_effect(move || {
        let (_, top) = (scroll)();
        if (reader.loading_message)().is_some()
            || (reader.tile_base)().is_some()
            || !(reader.continuous)()
        {
            return;
        }
        let sizes = (reader.page_sizes)();
        let zoom = (reader.zoom)();
        let view = (reader.stage_size)().1 + 2.0 * STAGE_PAD;
        if view <= 0.0 || sizes.is_empty() {
            return;
        }
        // 按每页的实际显示高度累加，找出与视口相交的页（多取一页做预渲染）。
        let mut y = PAGE_GAP;
        let mut first = usize::MAX;
        let mut last = 0_usize;
        for (index, page) in sizes.iter().enumerate() {
            let (_, height) = page_display_size(zoom, *page);
            let page_top = y;
            let page_bottom = y + height;
            if page_bottom >= top - view && page_top <= top + view * 2.0 {
                if first == usize::MAX {
                    first = index;
                }
                last = index;
            }
            y = page_bottom + PAGE_GAP;
        }
        if first != usize::MAX {
            let mut reader = reader;
            reader.render_pages(first.saturating_sub(1), last + 1);
        }
    });

    // Web 端：把当前可见的 tile 交给 wasm 侧光栅化；有新图就递增版本号触发重绘。
    use_effect(move || {
        if !(reader.web_tiles)() || (reader.loading_message)().is_some() {
            return;
        }
        // 订阅 blob 版本号：每批光栅化完成后会重新进来处理剩下的 tile。
        let _ = (reader.tile_blob_epoch)();
        let Some(scale) = (dpr)().filter(|scale| *scale > 0.0) else {
            return;
        };
        let stage = (reader.stage_size)();
        if stage.0 <= 1.0 || stage.1 <= 1.0 {
            return;
        }
        let current = (reader.current_page)();
        let page_size = effective_page_size(reader, current);
        let zoom = (reader.zoom)();
        let continuous = (reader.continuous)();
        let page_sizes = (reader.page_sizes)();
        let (scroll_left, scroll_top) = (scroll)();
        let client = (stage.0 + 2.0 * STAGE_PAD, stage.1 + 2.0 * STAGE_PAD);
        let display = page_display_size(zoom, page_size);
        let boxes = page_boxes(
            &page_sizes,
            zoom,
            client,
            continuous,
            current,
            page_size,
            display,
        );
        let ctx = TileContext {
            scroll_left,
            scroll_top,
            client,
            dpr: scale,
            dpi: dpi_bucket(96.0 * zoom * scale),
            url_source: TileUrlSource::Blob,
            generation: (reader.tile_generation)(),
        };
        // 防死循环：同一视口（滚动/缩放/翻页没变）下连续光栅化超过上限就停手，
        // 避免「生成→淘汰→再生成」把主线程卡死。
        const MAX_TILE_PASSES: u32 = 512;
        let key = (
            (scroll_left * 2.0) as i64,
            (scroll_top * 2.0) as i64,
            current,
            (zoom * 1000.0) as i64,
        );
        if tile_pass_key.get() != key {
            tile_pass_key.set(key);
            tile_passes.set(0);
        }
        // 只把「当前可见计划」交给队列；真正光栅化由 step 一次做一个，
        // 出栈时先检查任务是否已经过期（滚动过程中大量任务会失效）。
        let jobs = plan_web_jobs(&ctx, &boxes);
        crate::web_tiles::set_plan(jobs, ctx.generation);
        if crate::web_tiles::step(ctx.generation) {
            let passes = tile_passes.get() + 1;
            tile_passes.set(passes);
            if passes <= MAX_TILE_PASSES {
                let mut reader = reader;
                reader.bump_tile_blobs();
            }
        } else {
            tile_passes.set(0);
        }
    });

    rsx! {
        div {
            class: "stage",
            if let Some(error) = error {
                div { class: "stage-card",
                    div { class: "stage-card-title", "这一页没能显示" }
                    div { class: "stage-card-message", "{error}" }
                    div { class: "stage-card-actions",
                        if let Some(retry) = on_retry {
                            button {
                                class: "stage-card-primary",
                                onclick: move |_| retry.call(()),
                                "重试"
                            }
                        }
                        button {
                            onclick: move |_| {
                                let mut reader = reader;
                                reader.error.set(None);
                            },
                            "关闭提示"
                        }
                    }
                }
            } else if let Some(message) = loading_message {
                // 文档/字体还在加载：用遮罩 + 转圈，避免先渲染出缺字的半成品。
                div { class: "loading-overlay",
                    div { class: "loading-card",
                        div { class: "loading-spinner" }
                        div { class: "loading-text", "{message}" }
                    }
                }
            } else if loading && !tiles_on {
                div { class: "stage-message", "正在渲染…" }
            } else if continuous && count > 0 {
                div { class: "page-column",
                    for page_box in boxes.iter() {
                        {
                            let index = page_box.page;
                            let (width, height) = page_box.size;
                            let style = format!("width:{width:.1}px;height:{height:.1}px;");
                            let page_url = page_urls.get(index).cloned().flatten();
                            let page_image = web_page_image(index, page_box.mm);
                            let specs = match &tile_ctx {
                                Some(ctx) if measured && page_image.is_none() => page_tiles(
                                    ctx,
                                    index,
                                    page_box.mm,
                                    page_box.size,
                                    page_box.top,
                                    page_box.left,
                                ),
                                _ => Vec::new(),
                            };
                            let class = if tiles_on {
                                "page-wrap page-stack tiled"
                            } else if page_url.is_some() {
                                "page-wrap page-stack"
                            } else {
                                "page-placeholder"
                            };
                            rsx! {
                                div {
                                    key: "{index}",
                                    id: "ofd-page-{index}",
                                    class: "{class}",
                                    style: "{style}",
                                    onpointerdown: move |_| {
                                        let mut reader = reader;
                                        if (reader.current_page)() != index {
                                            reader.go_to(index);
                                        }
                                    },
                                    if let Some(url) = page_image {
                                        img {
                                            class: "page",
                                            src: "{url}",
                                            alt: "document page",
                                            draggable: "false",
                                        }
                                    } else if tiles_on {
                                        for spec in specs.iter() {
                                            img {
                                                key: "{spec.key}",
                                                class: "page-tile",
                                                src: "{spec.url}",
                                                style: spec.style(),
                                                alt: "",
                                                draggable: "false",
                                            }
                                        }
                                    } else if let Some(url) = page_url {
                                        img {
                                            class: "page",
                                            src: "{url}",
                                            alt: "document page",
                                            draggable: "false",
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            } else if count > 0 {
                div {
                    class: if tiles_on { "page-wrap tiled" } else { "page-wrap" },
                    style: "{page_style}",
                    onpointerdown: move |event| {
                        let point = event.data.element_coordinates();
                        let Some((x, y)) = to_page(point.x, point.y) else {
                            return;
                        };
                        let mut reader = reader;
                        if let Ok(Some(position)) = reader.hit_test(current, x, y) {
                            let state = Drag {
                                anchor: position,
                                focus: position,
                            };
                            drag.set(Some(state));
                            update_selection(state);
                        }
                    },
                    onpointermove: move |event| {
                        let Some(state) = drag() else {
                            return;
                        };
                        let point = event.data.element_coordinates();
                        let mut reader = reader;
                        let (width, height) = display;
                        // 拖出图片上下边界：翻到相邻页并继续选择（跨页拖拽）。
                        if (point.y < 0.0 || point.y > height) && width > 0.0 {
                            let index = (reader.current_page)();
                            let count = (reader.page_count)();
                            let target = if point.y < 0.0 {
                                index.checked_sub(1)
                            } else if index + 1 < count {
                                Some(index + 1)
                            } else {
                                None
                            };
                            if let Some(target) = target {
                                reader.go_to(target);
                                let (page_width, page_height) = (reader.page_size)();
                                let x = (point.x / width * page_width)
                                    .clamp(0.0, (page_width - 0.1).max(0.0));
                                let y = if point.y < 0.0 {
                                    (page_height - 1.0).max(0.0)
                                } else {
                                    0.0
                                };
                                if let Ok(Some(focus)) = reader.hit_test(target, x, y) {
                                    let next = Drag { focus, ..state };
                                    drag.set(Some(next));
                                    if let Ok(text) =
                                        reader.selection_text_between(next.anchor, next.focus)
                                    {
                                        reader.selected_text.set(Some(text));
                                    }
                                    if let Ok(pages) =
                                        reader.selection_rects_between(next.anchor, next.focus)
                                    {
                                        let rects = pages
                                            .into_iter()
                                            .find(|(page, _)| *page == target)
                                            .map(|(_, rects)| rects)
                                            .unwrap_or_default();
                                        reader.selection_rects.set(rects);
                                    }
                                }
                                return;
                            }
                        }
                        // 靠近视口上下边缘时自动滚动页面容器。
                        if point.y < 24.0 || point.y > height - 24.0 {
                            let dy = if point.y < 24.0 { -80.0 } else { 80.0 };
                            spawn(async move {
                                let _ = document::eval(&format!(
                                    "const el = document.querySelector('.stage'); if (el) el.scrollTop += {dy};"
                                ))
                                .await;
                            });
                        }
                        let Some((x, y)) = to_page(point.x, point.y) else {
                            return;
                        };
                        let page = (reader.current_page)();
                        let Ok(Some(focus)) = reader.hit_test(page, x, y) else {
                            return;
                        };
                        let next = Drag { focus, ..state };
                        drag.set(Some(next));
                        update_selection(next);
                    },
                    onpointerup: move |_| drag.set(None),
                    onpointerleave: move |_| drag.set(None),
                    if let Some(url) = single_page_image {
                        img {
                            class: "page",
                            src: "{url}",
                            alt: "document page",
                            draggable: "false",
                        }
                    } else if tiles_on {
                        for spec in single_tiles.iter() {
                            img {
                                key: "{spec.key}",
                                class: "page-tile",
                                src: "{spec.url}",
                                style: spec.style(),
                                alt: "",
                                draggable: "false",
                            }
                        }
                    } else if let Some(url) = url {
                        img {
                            class: "page",
                            src: "{url}",
                            alt: "document page",
                            draggable: "false",
                        }
                    }
                    if !highlights.is_empty() && page_size.0 > 0.0 && page_size.1 > 0.0 {
                        div { class: "page-highlights",
                            for (index, rect) in highlights.iter().enumerate() {
                                {
                                    let left = rect.x / page_size.0 * 100.0;
                                    let top = rect.y / page_size.1 * 100.0;
                                    let width = rect.width / page_size.0 * 100.0;
                                    let height = rect.height / page_size.1 * 100.0;
                                    rsx! {
                                        div {
                                            key: "{index}",
                                            class: "page-highlight",
                                            style: "left:{left}%;top:{top}%;width:{width}%;height:{height}%;",
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            } else if empty {
                div { class: "stage-message", "打开一个 OFD、PDF 或 DOCX 文件开始阅读" }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx<'a>(base: &'a str) -> TileContext<'a> {
        TileContext {
            scroll_left: 0.0,
            scroll_top: 0.0,
            client: (800.0, 600.0),
            dpr: 1.0,
            dpi: 96,
            url_source: TileUrlSource::Http(base),
            generation: 3,
        }
    }

    #[test]
    fn tiles_cover_the_visible_part_of_a_page() {
        // A4 在 96 DPI 下是 794×1123 设备像素，视口只露出左上 800×600。
        let tiles = page_tiles(
            &ctx("ofdbox://tile"),
            0,
            (210.0, 297.0),
            (794.0, 1123.0),
            0.0,
            0.0,
        );
        // 512 一列/一行 → 2 列 × 2 行（预取边距让第二行也进来）。
        assert_eq!(tiles.len(), 4, "{tiles:?}");
        assert_eq!(tiles[0].key, "0/96/0/0");
        assert_eq!(tiles[0].url, "ofdbox://tile/0/96/0/0.png?g=3");
        assert_eq!((tiles[0].left, tiles[0].top), (0.0, 0.0));
        assert_eq!((tiles[0].width, tiles[0].height), (512.0, 512.0));
        // 最后一列的 tile 贴着页面右边缘，宽度是余量。
        let last = tiles
            .iter()
            .find(|tile| tile.key == "0/96/1/0")
            .expect("第二列");
        assert_eq!(last.left, 512.0);
        assert_eq!(last.width, 282.0);
    }

    #[test]
    fn offscreen_page_has_no_tiles() {
        let tiles = page_tiles(
            &ctx("ofdbox://tile"),
            0,
            (210.0, 297.0),
            (794.0, 1123.0),
            4000.0,
            0.0,
        );
        assert!(tiles.is_empty());
    }

    #[test]
    fn dpr_scales_tile_positions_and_urls() {
        let mut ctx = ctx("http://ofdbox.localhost/tile");
        ctx.dpr = 2.0;
        ctx.dpi = 192;
        let tiles = page_tiles(&ctx, 1, (210.0, 297.0), (794.0, 1123.0), 0.0, 0.0);
        let first = &tiles[0];
        assert_eq!(first.url, "http://ofdbox.localhost/tile/1/192/0/0.png?g=3");
        // 设备像素 512 / dpr 2 = 256 CSS px。
        assert_eq!((first.width, first.height), (256.0, 256.0));
        let second = tiles
            .iter()
            .find(|tile| tile.key == "1/192/1/0")
            .expect("第二列");
        assert_eq!(second.left, 256.0);
    }

    #[test]
    fn scroll_limits_tiles_to_the_visible_band() {
        let mut ctx = ctx("ofdbox://tile");
        // 纵向滚到第 3 行附近：只应包含后面的行，不应从第 0 行开始。
        // 回归用例：滚动量曾经被当成 (top, left) 传入，纵向一滚动整页就没有 tile。
        ctx.scroll_top = 1024.0;
        let tiles = page_tiles(&ctx, 0, (210.0, 297.0), (794.0, 1123.0), 0.0, 0.0);
        assert!(tiles.iter().any(|tile| tile.key == "0/96/0/2"), "{tiles:?}");
        assert!(
            !tiles.iter().any(|tile| tile.key == "0/96/0/0"),
            "{tiles:?}"
        );
    }

    #[test]
    fn horizontal_scroll_past_the_page_has_no_tiles() {
        // 横向滚过页面（含预取边距）后不应再取图；纵向滚动则仍要取（见上一个用例）。
        let mut ctx = ctx("ofdbox://tile");
        ctx.scroll_left = 5000.0;
        ctx.scroll_top = 0.0;
        let tiles = page_tiles(&ctx, 0, (210.0, 297.0), (794.0, 1123.0), 0.0, 0.0);
        assert!(tiles.is_empty(), "{tiles:?}");
    }
}
