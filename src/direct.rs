//! Stream command geometry through Bevy's existing Mesh2d material pass.

use std::ops::Range;

use bevy::{
    camera::primitives::Aabb,
    core_pipeline::core_2d::Transparent2d,
    ecs::{
        change_detection::Tick,
        system::{SystemParamItem, lifetimeless::SRes},
    },
    prelude::*,
    render::{
        Extract, ExtractSchedule, GpuResourceAppExt, Render, RenderApp, RenderSystems,
        render_phase::{
            AddRenderCommand, DrawFunctions, PhaseItem, RenderCommand, RenderCommandResult,
            SetItemPipeline, TrackedRenderPass, ViewSortedRenderPhases,
        },
        render_resource::{BufferUsages, IndexFormat, RawBufferVec},
        renderer::{RenderDevice, RenderQueue},
        sync_world::{MainEntity, MainEntityHashMap},
    },
    sprite_render::{
        MATERIAL_2D_BIND_GROUP_INDEX, RenderMesh2dInstances, SetMaterial2dBindGroup,
        SetMesh2dBindGroup, SetMesh2dViewBindGroup,
    },
};

use crate::SpineSkeleton;

/// Stream 2D geometry from the runtime instead of modifying a mesh asset
/// per command. The children share a layout mesh; their CPU mesh data does
/// not represent the pose. Ignored in 3D.
#[derive(Component, Default, Clone, Copy, Debug)]
pub struct SpineDirect2d;

/// Index in the parent's rendered commands. Marked changed on each new pose.
#[derive(Component)]
pub(crate) struct CommandIndex(pub(crate) usize);

pub(crate) fn bounds(command: &spine_runtime::render::RenderCommand) -> Aabb {
    let (left, right, bottom, top) = command.position_bounds().expect("nonempty render command");
    Aabb::from_min_max(Vec3::new(left, bottom, 0.), Vec3::new(right, top, 0.))
}

pub(crate) fn register(app: &mut App) {
    if let Some(render) = app.get_sub_app_mut(RenderApp) {
        render
            .init_gpu_resource::<Geometry>()
            .add_render_command::<Transparent2d, DirectDraw>()
            .add_systems(ExtractSchedule, extract)
            .add_systems(
                Render,
                prepare
                    .after(RenderSystems::Queue)
                    .before(RenderSystems::PhaseSort),
            );
    }
}

// Match the layout of a Mesh with POSITION and UV_0, in attribute ID order.
#[derive(Resource)]
struct Geometry {
    vertices: RawBufferVec<[f32; 5]>,
    indices: RawBufferVec<u32>,
    ranges: MainEntityHashMap<(Tick, Range<u32>)>,
}

impl Default for Geometry {
    fn default() -> Self {
        Self {
            vertices: RawBufferVec::new(BufferUsages::VERTEX),
            indices: RawBufferVec::new(BufferUsages::INDEX),
            ranges: default(),
        }
    }
}

#[allow(clippy::type_complexity)]
fn extract(
    children: Extract<Query<(Entity, Ref<CommandIndex>, &ChildOf, &ViewVisibility)>>,
    rigs: Extract<Query<&SpineSkeleton>>,
    mut geometry: ResMut<Geometry>,
) {
    // Transforms and materials are still Bevy's. A paused scene can move
    // without invalidating either geometry buffer.
    let visible = || children.iter().filter(|(_, _, _, vis)| vis.get());
    let mut count = 0;
    if visible().all(|(id, index, _, _)| {
        count += 1;
        geometry
            .ranges
            .get(&MainEntity::from(id))
            .is_some_and(|(tick, _)| *tick == index.last_changed())
    }) && count == geometry.ranges.len()
    {
        return;
    }
    let geometry = &mut *geometry;
    geometry.vertices.clear();
    geometry.indices.clear();
    geometry.ranges.clear();
    for (id, index, parent, _) in visible() {
        let Some(command) = rigs
            .get(parent.parent())
            .ok()
            .and_then(|rig| rig.state.as_ref())
            .and_then(|state| state.renderer.commands().get(index.0))
        else {
            continue;
        };
        let base = geometry.vertices.len() as u32;
        let start = geometry.indices.len() as u32;
        let positions = command.positions.as_chunks::<2>().0;
        let uvs = command.uvs.as_chunks::<2>().0;
        geometry.vertices.extend(
            positions
                .iter()
                .zip(uvs)
                .map(|(&[x, y], &[u, v])| [x, y, 0., u, v]),
        );
        geometry
            .indices
            .extend(command.indices.iter().map(|&i| base + u32::from(i)));
        geometry.ranges.insert(
            id.into(),
            (index.last_changed(), start..geometry.indices.len() as u32),
        );
    }
}

fn prepare(
    mut geometry: ResMut<Geometry>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    functions: Res<DrawFunctions<Transparent2d>>,
    instances: Res<RenderMesh2dInstances>,
    mut phases: ResMut<ViewSortedRenderPhases<Transparent2d>>,
) {
    if geometry.ranges.is_empty() {
        return;
    }
    if geometry.is_changed() {
        let geometry = geometry.bypass_change_detection();
        geometry.vertices.write_buffer(&device, &queue);
        geometry.indices.write_buffer(&device, &queue);
    }
    // Material2d queues retained entries keyed by the main-world entity.
    // Transform changes alone don't requeue a retained item in Bevy 0.20.
    // Refresh its sort key too. SpineMaterial has no depth bias.
    let draw = functions.read().id::<DirectDraw>();
    for phase in phases.values_mut() {
        for &id in geometry.ranges.keys() {
            if let Some(item) = phase.items.get_mut(&(Entity::PLACEHOLDER, id))
                && let Some(instance) = instances.get(&id)
            {
                item.draw_function = draw;
                item.sort_key.0 = instance.transforms.world_from_local.translation.z;
            }
        }
    }
}

type DirectDraw = (
    SetItemPipeline,
    SetMesh2dViewBindGroup<0>,
    SetMesh2dBindGroup<1>,
    SetMaterial2dBindGroup<MATERIAL_2D_BIND_GROUP_INDEX>,
    DrawGeometry,
);

struct DrawGeometry;

impl RenderCommand<Transparent2d> for DrawGeometry {
    type Param = SRes<Geometry>;
    type ViewQuery = ();
    type ItemQuery = ();

    fn render<'w>(
        item: &Transparent2d,
        _: (),
        _: Option<()>,
        geometry: SystemParamItem<'w, '_, Self::Param>,
        pass: &mut TrackedRenderPass<'w>,
    ) -> RenderCommandResult {
        let geometry = geometry.into_inner();
        let (Some((_, range)), Some(vertices), Some(indices)) = (
            geometry.ranges.get(&item.main_entity()),
            geometry.vertices.buffer(),
            geometry.indices.buffer(),
        ) else {
            return RenderCommandResult::Skip;
        };
        pass.set_vertex_buffer(0, vertices.slice(..));
        pass.set_index_buffer(indices.slice(..), IndexFormat::Uint32);
        pass.draw_indexed(range.clone(), 0, item.batch_range.clone());
        RenderCommandResult::Success
    }
}
