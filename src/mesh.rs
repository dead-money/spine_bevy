//! Turns each skeleton's render commands into child mesh entities.
//!
//! Each render command gets a reusable child and material. Direct 2D
//! children share a layout mesh; other children own their mesh.

use bevy::asset::RenderAssetUsages;
use bevy::camera::{primitives::Aabb, visibility::NoAutoAabb};
use bevy::mesh::{Indices, Mesh3d, PrimitiveTopology, VertexAttributeValues};
use bevy::pbr::MeshMaterial3d;
use bevy::prelude::*;
use bevy::render::batching::NoAutomaticBatching;
use bevy::sprite_render::MeshMaterial2d;

use spine_runtime::render::RenderCommand;

use crate::asset::SpineAtlasAsset;
use crate::components::{SpineRender2d, SpineRender3d, SpineSkeleton, SpineSkeletonState};
use crate::direct::{self, CommandIndex, SpineDirect2d};
use crate::material::{SpineBlendMode, SpineColors, SpineMaterial, SpineMaterial3d};

type ChildrenQuery<'w, 's> = Query<
    'w,
    's,
    (
        &'static mut Visibility,
        Option<(&'static mut Aabb, &'static mut CommandIndex)>,
    ),
>;

/// Local Z step per render command, so the transparent phases (sorted by z in
/// 2D, by camera distance in 3D) keep the runtime's back-to-front order.
const Z_OFFSET_PER_COMMAND: f32 = 0.001;

/// Writes each [`SpineRender2d`] skeleton's render commands into one child
/// `Mesh2d` + [`SpineMaterial`] per command. Children are spawned only when
/// the command count grows; extras are hidden. Skips paused skeletons and
/// those whose asset or atlas isn't loaded.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn build_spine_meshes(
    commands: Commands,
    query: Query<
        (Entity, &mut SpineSkeleton, Has<SpineDirect2d>),
        (With<SpineRender2d>, Without<SpineRender3d>),
    >,
    atlases: Res<Assets<SpineAtlasAsset>>,
    skeleton_assets: Res<Assets<crate::asset::SpineSkeletonAsset>>,
    meshes: ResMut<Assets<Mesh>>,
    materials: ResMut<Assets<SpineMaterial>>,
    children: ChildrenQuery,
    mut layout: Local<Option<Handle<Mesh>>>,
) {
    build_meshes(
        commands,
        query,
        atlases,
        skeleton_assets,
        meshes,
        materials,
        children,
        Some(&mut layout),
    );
}

/// [`build_spine_meshes`] for [`SpineRender3d`] skeletons: children carry
/// `Mesh3d` + [`SpineMaterial3d`]. Vertices are `(x, y, 0)` in the entity's
/// local space.
pub fn build_spine_meshes_3d(
    commands: Commands,
    query: Query<(Entity, &mut SpineSkeleton, Has<SpineDirect2d>), With<SpineRender3d>>,
    atlases: Res<Assets<SpineAtlasAsset>>,
    skeleton_assets: Res<Assets<crate::asset::SpineSkeletonAsset>>,
    meshes: ResMut<Assets<Mesh>>,
    materials: ResMut<Assets<SpineMaterial3d>>,
    children: ChildrenQuery,
) {
    build_meshes(
        commands,
        query,
        atlases,
        skeleton_assets,
        meshes,
        materials,
        children,
        None,
    );
}

// Only the material storage and child components depend on the camera type.
trait DrawMaterial: Asset + PartialEq + Sized {
    fn handles(state: &mut SpineSkeletonState) -> &mut Vec<Handle<Self>>;
    fn new(texture: Handle<Image>, colors: SpineColors, blend_mode: SpineBlendMode) -> Self;
    fn child(mesh: Handle<Mesh>, material: Handle<Self>) -> impl Bundle;
}

impl DrawMaterial for SpineMaterial {
    fn handles(state: &mut SpineSkeletonState) -> &mut Vec<Handle<Self>> {
        &mut state.materials
    }

    fn new(texture: Handle<Image>, colors: SpineColors, blend_mode: SpineBlendMode) -> Self {
        Self {
            texture,
            colors,
            blend_mode,
        }
    }

    fn child(mesh: Handle<Mesh>, material: Handle<Self>) -> impl Bundle {
        (Mesh2d(mesh), MeshMaterial2d(material))
    }
}

impl DrawMaterial for SpineMaterial3d {
    fn handles(state: &mut SpineSkeletonState) -> &mut Vec<Handle<Self>> {
        &mut state.materials_3d
    }

    fn new(texture: Handle<Image>, colors: SpineColors, blend_mode: SpineBlendMode) -> Self {
        Self {
            texture,
            colors,
            blend_mode,
        }
    }

    fn child(mesh: Handle<Mesh>, material: Handle<Self>) -> impl Bundle {
        (Mesh3d(mesh), MeshMaterial3d(material))
    }
}

#[allow(clippy::too_many_arguments)]
fn build_meshes<M: DrawMaterial>(
    mut commands: Commands,
    mut query: Query<
        (Entity, &mut SpineSkeleton, Has<SpineDirect2d>),
        impl bevy::ecs::query::QueryFilter,
    >,
    atlases: Res<Assets<SpineAtlasAsset>>,
    skeleton_assets: Res<Assets<crate::asset::SpineSkeletonAsset>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<M>>,
    mut children: ChildrenQuery,
    mut direct_layout: Option<&mut Option<Handle<Mesh>>>,
) {
    for (parent, mut sk, wants_direct) in &mut query {
        if sk.paused {
            continue;
        }
        let Some(skel_asset) = skeleton_assets.get(&sk.asset) else {
            continue;
        };
        let Some(atlas) = atlases.get(&skel_asset.atlas) else {
            continue;
        };
        let Some(state) = sk.state.as_mut() else {
            continue;
        };

        // Switching pipelines invalidates the old children's mesh components.
        let direct = wants_direct && direct_layout.is_some();
        let was_direct = direct_layout
            .as_deref()
            .and_then(Option::as_ref)
            .is_some_and(|layout| state.meshes.first() == Some(layout));
        if M::handles(state).len() != state.children.len()
            || (!state.children.is_empty() && was_direct != direct)
        {
            for child in state.children.drain(..) {
                commands.entity(child).try_despawn();
            }
            state.meshes.clear();
            state.materials.clear();
            state.materials_3d.clear();
        }

        let count = state.renderer.commands().len();
        for i in 0..count {
            let cmd = &state.renderer.commands()[i];
            let texture = atlas
                .pages
                .get(cmd.texture.0 as usize)
                .cloned()
                .unwrap_or_default();
            let material = M::new(texture, colors_from_command(cmd), cmd.blend_mode.into());
            if i == state.children.len() {
                let mesh =
                    if let Some(layout) = direct_layout.as_deref_mut().filter(|_| wants_direct) {
                        layout
                            .get_or_insert_with(|| meshes.add(layout_mesh()))
                            .clone()
                    } else {
                        let mut mesh = empty_mesh();
                        write_mesh_from_command(&mut mesh, cmd);
                        meshes.add(mesh)
                    };
                let material = materials.add(material);
                let mut child = commands.spawn((
                    M::child(mesh.clone(), material.clone()),
                    Transform::from_xyz(0.0, 0.0, i as f32 * Z_OFFSET_PER_COMMAND),
                    Visibility::Inherited,
                    ChildOf(parent),
                ));
                if direct {
                    child.insert((
                        CommandIndex(i),
                        direct::bounds(cmd),
                        NoAutoAabb,
                        NoAutomaticBatching,
                    ));
                }
                let child = child.id();
                state.meshes.push(mesh);
                M::handles(state).push(material);
                state.children.push(child);
                continue;
            }

            if let Ok((mut vis, draw)) = children.get_mut(state.children[i]) {
                vis.set_if_neq(Visibility::Inherited);
                if let Some((mut bounds, mut index)) = draw {
                    *bounds = direct::bounds(cmd);
                    index.set_changed();
                } else if !direct && let Some(mesh) = meshes.get_mut(&state.meshes[i]) {
                    write_mesh_from_command(mesh.into_inner(), cmd);
                }
            }
            // Bevy emits Modified on mutable dereference, forcing re-extraction.
            if let Some(mut current) = materials.get_mut(&M::handles(state)[i])
                && *current != material
            {
                *current = material;
            }
        }

        for &child in &state.children[count..] {
            if let Ok((mut vis, _)) = children.get_mut(child) {
                vis.set_if_neq(Visibility::Hidden);
            }
        }
    }
}

// Material2d needs an indexed mesh for pipeline specialization. The actual
// geometry and bounds come from the command, never this degenerate triangle.
fn layout_mesh() -> Mesh {
    empty_mesh()
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.; 3]])
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, vec![[0.; 2]])
        .with_inserted_indices(Indices::U16(vec![0; 3]))
}

fn empty_mesh() -> Mesh {
    // Must stay in main world; `RENDER_WORLD` alone drops the mesh after
    // extract and the next frame's `insert_attribute` then panics.
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
}

/// Premultiplies both colors by the light alpha, as the PMA shaders expect.
/// The runtime packs them straight, like spine-cpp.
fn colors_from_command(cmd: &RenderCommand) -> SpineColors {
    let light = unpack_argb(cmd.colors.first().copied().unwrap_or(0xffff_ffff));
    let dark = unpack_argb(cmd.dark_colors.first().copied().unwrap_or(0xff00_0000));
    let a = light.w;
    SpineColors {
        light: Vec4::new(light.x * a, light.y * a, light.z * a, a),
        dark: Vec4::new(dark.x * a, dark.y * a, dark.z * a, dark.w),
    }
}

/// Copies a command's positions, UVs and indices into `mesh`, reusing its
/// attribute buffers after the first call.
pub(crate) fn write_mesh_from_command(mesh: &mut Mesh, cmd: &RenderCommand) {
    let n = cmd.num_vertices();

    if let Some(VertexAttributeValues::Float32x3(buf)) =
        mesh.attribute_mut(Mesh::ATTRIBUTE_POSITION)
    {
        buf.clear();
        buf.extend((0..n).map(|i| [cmd.positions[i * 2], cmd.positions[i * 2 + 1], 0.0]));
    } else {
        let positions: Vec<[f32; 3]> = (0..n)
            .map(|i| [cmd.positions[i * 2], cmd.positions[i * 2 + 1], 0.0])
            .collect();
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    }

    if let Some(VertexAttributeValues::Float32x2(buf)) = mesh.attribute_mut(Mesh::ATTRIBUTE_UV_0) {
        buf.clear();
        buf.extend((0..n).map(|i| [cmd.uvs[i * 2], cmd.uvs[i * 2 + 1]]));
    } else {
        let uvs: Vec<[f32; 2]> = (0..n)
            .map(|i| [cmd.uvs[i * 2], cmd.uvs[i * 2 + 1]])
            .collect();
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    }

    if let Some(Indices::U16(buf)) = mesh.indices_mut() {
        buf.clear();
        buf.extend_from_slice(&cmd.indices);
    } else {
        mesh.insert_indices(Indices::U16(cmd.indices.clone()));
    }
}

/// Unpacks `0xAARRGGBB` into RGBA in `0..=1`. No alpha premultiplication.
pub(crate) fn unpack_argb(v: u32) -> Vec4 {
    let a = ((v >> 24) & 0xff) as f32 / 255.0;
    let r = ((v >> 16) & 0xff) as f32 / 255.0;
    let g = ((v >> 8) & 0xff) as f32 / 255.0;
    let b = (v & 0xff) as f32 / 255.0;
    Vec4::new(r, g, b, a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpacks_white_opaque() {
        assert_eq!(unpack_argb(0xffff_ffff), Vec4::splat(1.0));
    }

    #[test]
    fn unpacks_red_half_alpha_matches_runtime_pack() {
        // The runtime packs alpha 0.5 as 0x7f (truncated, like spine-cpp).
        let v = unpack_argb(0x7fff_0000);
        assert!((v.x - 1.0).abs() < 1e-6);
        assert!(v.y.abs() < 1e-6);
        assert!(v.z.abs() < 1e-6);
        assert!((v.w - 127.0 / 255.0).abs() < 1e-6);
    }
}
