// Blit one page tile from folio's wgpu backend into iced's target texture.
//
// Each tile is a quad positioned by a per-tile NDC rect written from the host;
// tile textures are sampled 1:1, no CPU readback.

struct Globals {
    /// NDC rect of the tile: (left, top, right, bottom).
    rect: vec4<f32>,
    /// Texture sub-rect to sample: (u0, v0, u1, v1). Tiles use the full texture.
    uv_rect: vec4<f32>,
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
    // Quad corners in [0, 1] with y pointing down (texture space).
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 0.0),
    );
    let corner = corners[index];

    var output: VertexOutput;
    output.position = vec4<f32>(mix(globals.rect.xy, globals.rect.zw, corner), 0.0, 1.0);
    output.uv = mix(globals.uv_rect.xy, globals.uv_rect.zw, corner);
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
