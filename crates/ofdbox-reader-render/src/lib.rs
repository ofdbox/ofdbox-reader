//! 页面光栅化：把 `ofdbox_render::Scene` 转成 PNG 位图。
//!
//! 当前只实现 `vello_cpu` 后端，后续可在本 crate 内增加 GPU/Web 后端，
//! 上层阅读器不需要感知具体实现。

use base64::Engine as _;
use ofdbox_render::{Backend, BackendFrame, RasterTarget, RenderOptions, Scene, VelloCpuBackend};
use png::{BitDepth, ColorType, Encoder};
use thiserror::Error;

/// 页面渲染错误。
#[derive(Debug, Error)]
pub enum PageError {
    /// 场景绘制失败。
    #[error("场景渲染失败: {0}")]
    Render(#[from] ofdbox_render::RenderError),
    /// PNG 编码失败。
    #[error("PNG 编码失败: {0}")]
    Png(#[from] png::EncodingError),
}

/// 渲染完成的页面位图。
#[derive(Clone, Debug)]
pub struct RenderedPage {
    /// 像素宽度。
    pub width: u32,
    /// 像素高度。
    pub height: u32,
    /// PNG 编码后的数据。
    pub png: Vec<u8>,
}

impl RenderedPage {
    /// 转成可直接用于 `<img src>` 的 data URL。
    pub fn data_url(&self) -> String {
        let mut url = String::with_capacity(32 + self.png.len() * 4 / 3);
        url.push_str("data:image/png;base64,");
        base64::engine::general_purpose::STANDARD.encode_string(&self.png, &mut url);
        url
    }
}

/// 以指定 DPI 把场景光栅化并编码为 PNG。
pub fn render_scene(scene: &Scene, options: &RenderOptions) -> Result<RenderedPage, PageError> {
    let mut backend = VelloCpuBackend::new(options.clone());
    let mut target = RasterTarget::from_size(scene.size, options.dpi)?;

    {
        let mut frame = backend.begin_frame((), &mut target)?;
        frame.draw(scene)?;
        frame.finish()?;
    }

    let width = u32::from(target.width());
    let height = u32::from(target.height());
    let rgba = target.into_data();

    let mut png = Vec::new();
    {
        let mut encoder = Encoder::new(&mut png, width, height);
        encoder.set_color(ColorType::Rgba);
        encoder.set_depth(BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&rgba)?;
    }

    Ok(RenderedPage { width, height, png })
}
