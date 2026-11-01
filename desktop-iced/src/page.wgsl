// 把 folio wgpu 后端渲染出来的页面纹理（Rgba8Unorm）贴到 iced 的目标纹理上。
//
// 顶点着色器用内置 vertex_index 生成一个全屏矩形，再按 uniform 里的
// 「纹理像素 / 控件物理像素」缩放，保证 1:1 像素。

struct Globals {
    scale: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> globals: Globals;

@group(0) @binding(1)
var page_texture: texture_2d<f32>;

@group(0) @binding(2)
var page_sampler: sampler;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VertexOutput {
    // 覆盖整个裁剪区的两个三角形（NDC：y 向上）
    var positions = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(1.0, -1.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, 1.0),
    );
    // 与顶点一一对应（UV：v = 0 在纹理顶部）
    var uvs = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 0.0),
    );

    var output: VertexOutput;
    output.position = vec4<f32>(positions[index] * globals.scale.xy, 0.0, 1.0);
    output.uv = uvs[index];
    return output;
}

fn srgb_to_linear(channel: vec3<f32>) -> vec3<f32> {
    let low = channel / 12.92;
    let high = pow((channel + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(high, low, channel <= vec3<f32>(0.04045));
}

// 目标纹理是 unorm：直接原样输出
@fragment
fn fs_unorm(input: VertexOutput) -> @location(0) vec4<f32> {
    return textureSample(page_texture, page_sampler, input.uv);
}

// 目标纹理是 sRGB：采样值本身已是 sRGB 编码，先解码成线性再交给硬件编码
@fragment
fn fs_srgb(input: VertexOutput) -> @location(0) vec4<f32> {
    let sampled = textureSample(page_texture, page_sampler, input.uv);
    return vec4<f32>(srgb_to_linear(sampled.rgb), sampled.a);
}
