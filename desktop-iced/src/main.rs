//! desktop-iced：打开文档 + wgpu 渲染页面（验证原型，最小 UI）。
//!
//! 用法：
//! ```powershell
//! cargo run -p ofdbox-reader-desktop-iced -- <文档路径>
//! ```
//!
//! 验证点：
//! 1. `ofdbox-reader-view` 打开文档、拿到页面尺寸；
//! 2. folio 的 **wgpu 后端** 把整页渲染成 RGBA（GPU 渲染 + 回读）；
//! 3. iced 显示渲染结果，键盘翻页/缩放。
//!
//! 已知限制：iced 0.14 依赖 wgpu 27，而 `ofdbox-reader-view` 的 `wgpu` 后端依赖 wgpu 30，
//! 目前是**两个独立设备**（渲染后回读成 RGBA 交给 iced）。要做零拷贝（渲染进 iced 的
//! render pass / 共享 iced 的 device），需要先把两边的 wgpu 版本对齐。

use std::path::PathBuf;
use std::time::Instant;

use iced::keyboard;
use iced::widget::{column, container, image, text};
use iced::{ContentFit, Element, Length, Subscription};

use ofdbox_reader_view::raster::wgpu::{WgpuRasterizer, scene_supported};
use ofdbox_reader_view::{
    Rasterizer, TileKey, TileView, ViewCore, dpi_bucket, page_device_size,
};

const MIN_ZOOM: f64 = 0.5;
const MAX_ZOOM: f64 = 4.0;

fn main() -> iced::Result {
    let mut args = std::env::args().skip(1);
    let path = args.next().map(PathBuf::from);
    let start_page = args
        .next()
        .and_then(|value| value.parse::<usize>().ok())
        .map(|page| page.saturating_sub(1))
        .unwrap_or(0);

    iced::application(move || App::new(path.clone(), start_page), update, view)
        .title("OFDBox Reader · iced + wgpu 验证")
        .window_size((1100.0, 820.0))
        .subscription(subscription)
        .run()
}

struct App {
    path: Option<PathBuf>,
    core: Option<ViewCore>,
    rasterizer: Option<WgpuRasterizer>,
    page: usize,
    page_count: usize,
    zoom: f64,
    image: Option<image::Handle>,
    status: String,
}

#[derive(Debug, Clone)]
enum Message {
    PrevPage,
    NextPage,
    ZoomIn,
    ZoomOut,
    Reload,
    Key(keyboard::Event),
}

impl App {
    fn new(path: Option<PathBuf>, start_page: usize) -> Self {
        let mut app = Self {
            path,
            core: None,
            rasterizer: None,
            page: start_page,
            page_count: 0,
            zoom: 1.5,
            image: None,
            status: String::new(),
        };
        app.open();
        app
    }

    /// 打开文档（数据来自启动参数）。
    fn open(&mut self) {
        let Some(path) = self.path.clone() else {
            self.status = "用法：cargo run -p ofdbox-reader-desktop-iced -- <文档路径>".into();
            return;
        };
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.status = format!("读取失败 {path:?}：{error}");
                return;
            }
        };

        let mut core = ViewCore::new();
        match core.open_bytes(bytes) {
            Ok(count) => {
                self.core = Some(core);
                self.page_count = count;
                if self.page >= count {
                    self.page = 0;
                }
                self.image = None;
                self.render();
                // 调试：连渲两次，区分首渲（管线/shader 编译）与后续渲染耗时
                if std::env::var_os("DI_RENDER_AGAIN").is_some() {
                    self.render();
                }
            }
            Err(error) => self.status = format!("打开失败：{error}"),
        }
    }

    /// 用 folio 的 wgpu 后端渲染当前页，并交给 iced 显示。
    fn render(&mut self) {
        let Some(core) = self.core.as_mut() else {
            return;
        };
        let file_name = self
            .path
            .as_ref()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();

        if self.page >= self.page_count {
            self.status = format!("{file_name} · 没有更多页面");
            return;
        }

        let started = Instant::now();
        let page = match core.page(self.page) {
            Ok(page) => page,
            Err(error) => {
                self.status = format!("页面加载失败：{error}");
                return;
            }
        };

        let (width_mm, height_mm) = core.page_sizes()[self.page];
        let dpi = 96.0 * self.zoom;
        let (width_px, height_px) = page_device_size((width_mm, height_mm), dpi);
        let view = TileView {
            key: TileKey::new(self.page, dpi_bucket(dpi), 0, 0),
            size_px: (width_px, height_px),
            origin_px: (0.0, 0.0),
            dpi,
        };

        if self.rasterizer.is_none() {
            let init = Instant::now();
            self.rasterizer = WgpuRasterizer::new().ok();
            eprintln!("wgpu 设备初始化: {:.0} ms", init.elapsed().as_millis());
        }
        let Some(rasterizer) = self.rasterizer.as_mut() else {
            self.status = "无法初始化 wgpu 设备".into();
            return;
        };

        // wgpu 后端的支持范围（图片/混合模式会回退到 CPU）
        let backend = if scene_supported(&page.content) {
            "wgpu"
        } else {
            "CPU 回退"
        };

        match rasterizer.rasterize(&page, &view) {
            Ok(rendered) => {
                let width = rendered.width;
                let height = rendered.height;
                eprintln!(
                    "渲染第 {} 页: {backend} · {width}×{height} · {:.0} ms",
                    self.page + 1,
                    started.elapsed().as_millis()
                );
                self.image = Some(image::Handle::from_rgba(width, height, rendered.data));
                self.status = format!(
                    "{file_name} · 第 {}/{} 页 · {backend} · {dpi:.0} DPI · {width}×{height} px · {:.0} ms",
                    self.page + 1,
                    self.page_count,
                    started.elapsed().as_millis()
                );
            }
            Err(error) => self.status = format!("渲染失败：{error}"),
        }
    }
}

fn update(app: &mut App, message: Message) {
    match message {
        Message::PrevPage => {
            if app.page > 0 {
                app.page -= 1;
                app.render();
            }
        }
        Message::NextPage => {
            if app.page + 1 < app.page_count {
                app.page += 1;
                app.render();
            }
        }
        Message::ZoomIn => {
            app.zoom = (app.zoom * 1.25).clamp(MIN_ZOOM, MAX_ZOOM);
            app.render();
        }
        Message::ZoomOut => {
            app.zoom = (app.zoom / 1.25).clamp(MIN_ZOOM, MAX_ZOOM);
            app.render();
        }
        Message::Reload => app.open(),
        Message::Key(event) => {
            use keyboard::key::Named;
            if let keyboard::Event::KeyPressed { key, .. } = event {
                let key = key.as_ref();
                match key {
                    keyboard::Key::Named(Named::ArrowLeft | Named::PageUp) => {
                        update(app, Message::PrevPage)
                    }
                    keyboard::Key::Named(
                        Named::ArrowRight | Named::PageDown | Named::Space | Named::Enter,
                    ) => update(app, Message::NextPage),
                    keyboard::Key::Character(character)
                        if matches!(character, "+" | "=") =>
                    {
                        update(app, Message::ZoomIn)
                    }
                    keyboard::Key::Character(character) if character == "-" => {
                        update(app, Message::ZoomOut)
                    }
                    keyboard::Key::Character(character) if character == "r" => {
                        update(app, Message::Reload)
                    }
                    _ => {}
                }
            }
        }
    }
}

fn subscription(_app: &App) -> Subscription<Message> {
    keyboard::listen().map(Message::Key)
}

fn view(app: &App) -> Element<'_, Message> {
    let content: Element<'_, Message> = match &app.image {
        Some(handle) => image(handle.clone())
            .content_fit(ContentFit::Contain)
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
        None => text(&app.status).size(16).into(),
    };

    column![
        container(content)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(8),
        container(text(&app.status).size(13)).padding(6),
    ]
    .into()
}
