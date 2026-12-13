// Colors are a per-material uniform rather than vertex attributes: with
// default render options, every vertex of a RenderCommand shares them.

struct SpineColors {
    light: vec4<f32>,
    dark: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var<uniform> colors: SpineColors;
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var spine_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(2) var spine_sampler: sampler;

// Bevy 0.20's built-in Mesh2d and Mesh3d vertex shaders both emit UV0 at location 2.
@fragment
fn fragment(@location(2) uv: vec2<f32>) -> @location(0) vec4<f32> {
    let sample = textureSample(spine_texture, spine_sampler, uv);
    // Spine's two-color tint for PMA textures; both colors arrive
    // premultiplied by the light alpha.
    let a = sample.a * colors.light.a;
    let rgb = ((sample.a - 1.0) * colors.dark.a + 1.0 - sample.rgb) * colors.dark.rgb
        + sample.rgb * colors.light.rgb;
    return vec4<f32>(rgb, a);
}
