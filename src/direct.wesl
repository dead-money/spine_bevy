import bevy_render::view::View;

@group(0) @binding(0) var<uniform> view: View;
@group(1) @binding(0) var atlas: texture_2d<f32>;
@group(1) @binding(1) var atlas_sampler: sampler;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) light: vec4<f32>,
    @location(2) dark: vec4<f32>,
}

@vertex
fn vertex(
    @location(0) xy: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) light_argb: u32,
    @location(3) dark_argb: u32,
    @location(4) x: vec4<f32>,
    @location(5) y: vec4<f32>,
    @location(6) origin: vec4<f32>,
) -> VertexOutput {
    let light = unpack4x8unorm(light_argb).bgra;
    let dark = unpack4x8unorm(dark_argb).bgra;
    var out: VertexOutput;
    out.position = view.clip_from_world * (x * xy.x + y * xy.y + origin);
    out.uv = uv;
    out.light = vec4(light.rgb * light.a, light.a);
    out.dark = vec4(dark.rgb * light.a, dark.a);
    return out;
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    let sample = textureSample(atlas, atlas_sampler, in.uv);
    let rgb = ((sample.a - 1.0) * in.dark.a + 1.0 - sample.rgb) * in.dark.rgb
        + sample.rgb * in.light.rgb;
    return vec4(rgb, sample.a * in.light.a);
}
