// Blit the page texture (Rgba8Unorm) produced by folio's wgpu backend into iced's target texture.
//
// The vertex shader builds a fullscreen quad from `vertex_index` and scales it by the uniform
// `texture pixels / widget physical pixels` so the mapping stays 1:1.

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
    // Two triangles covering the whole clip area (NDC: y points up)
    var positions = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(1.0, -1.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, 1.0),
    );
    // Matches the positions above (UV: v = 0 is the top of the texture)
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

// Target texture is unorm: output the sampled value as-is
@fragment
fn fs_unorm(input: VertexOutput) -> @location(0) vec4<f32> {
    return textureSample(page_texture, page_sampler, input.uv);
}

// Target texture is sRGB: the sampled value is already sRGB-encoded, decode to linear first
@fragment
fn fs_srgb(input: VertexOutput) -> @location(0) vec4<f32> {
    let sampled = textureSample(page_texture, page_sampler, input.uv);
    return vec4<f32>(srgb_to_linear(sampled.rgb), sampled.a);
}
