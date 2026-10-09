import bevy_pbr::render::{
    mesh_functions,
    forward_io::VertexOutput,
    view_transformations::position_world_to_clip,
};

// 3D version of `spine.wesl`: same fragment math, bevy_pbr vertex plumbing.

struct SpineColors {
    light: vec4<f32>,
    dark: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var<uniform> colors: SpineColors;
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var spine_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(2) var spine_sampler: sampler;

struct Vertex {
    @builtin(instance_index) instance_index: u32,
    @location(0) position: vec3<f32>,
    @location(2) uv: vec2<f32>,
};

@vertex
fn vertex(v: Vertex) -> VertexOutput {
    var out: VertexOutput;
    let world_from_local = mesh_functions::get_world_from_local(v.instance_index);
    out.world_position = mesh_functions::mesh_position_local_to_world(
        world_from_local, vec4<f32>(v.position, 1.0));
    out.position = position_world_to_clip(out.world_position.xyz);
    out.world_normal = vec3<f32>(0.0, 0.0, 1.0);
    out.uv = v.uv;
    return out;
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    let sample = textureSample(spine_texture, spine_sampler, in.uv);
    // Spine's two-color tint for PMA textures; both colors arrive
    // premultiplied by the light alpha.
    let a = sample.a * colors.light.a;
    let rgb = ((sample.a - 1.0) * colors.dark.a + 1.0 - sample.rgb) * colors.dark.rgb
        + sample.rgb * colors.light.rgb;
    return vec4<f32>(rgb, a);
}
