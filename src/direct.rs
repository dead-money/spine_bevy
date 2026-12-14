//! Direct 2D draws. The children carry bounds and ordering, not mesh assets.
//! All views share the same packed geometry and atlas bindings.

use std::ops::Range;

use bevy::{
    asset::{embedded_asset, load_embedded_asset},
    camera::{
        primitives::Aabb,
        visibility::{self, VisibilityClass},
    },
    core_pipeline::core_2d::Transparent2d,
    ecs::{
        change_detection::Tick,
        query::ROQueryItem,
        system::{SystemParamItem, lifetimeless::SRes},
    },
    math::FloatOrd,
    mesh::VertexBufferLayout,
    platform::collections::HashMap,
    prelude::*,
    render::{
        Extract, ExtractSchedule, GpuResourceAppExt, Render, RenderApp, RenderStartup,
        RenderSystems,
        render_asset::RenderAssets,
        render_phase::{
            AddRenderCommand, DrawFunctions, PhaseItem, PhaseItemExtraIndex, RenderCommand,
            RenderCommandResult, SetItemPipeline, TrackedRenderPass, ViewSortedRenderPhases,
        },
        render_resource::*,
        renderer::{RenderDevice, RenderQueue},
        sync_world::{MainEntity, MainEntityHashMap, SyncToRenderWorld},
        texture::GpuImage,
        view::{ExtractedView, RenderVisibleEntities},
    },
    sprite_render::{
        SetSpriteViewBindGroup, SpritePipeline, SpritePipelineKey, SpriteRenderPlugin,
        init_sprite_pipeline,
    },
};
use bytemuck::{Pod, Zeroable};

use crate::{
    SpineAtlasAsset, SpineBlendMode, SpineRender3d, SpineSet, SpineSkeleton, SpineSkeletonAsset,
    mesh,
};

/// Draw this skeleton directly in the transparent 2D phase. Adjacent slots
/// with the same atlas page and blend mode can share a draw across tint changes.
/// Requires Bevy's sprite renderer. [`SpineRender3d`] takes precedence.
#[derive(Component, Default, Clone, Copy, Debug)]
pub struct SpineDirect2d;

pub(crate) fn register(app: &mut App) {
    app.add_systems(Update, build_draws.in_set(SpineSet::BuildMeshes));
    if app.get_sub_app(RenderApp).is_none() || !app.is_plugin_added::<SpriteRenderPlugin>() {
        return;
    }
    embedded_asset!(app, "direct.wesl");
    app.sub_app_mut(RenderApp)
        .init_gpu_resource::<Geometry>()
        .init_gpu_resource::<AtlasBindings>()
        .init_gpu_resource::<SpecializedRenderPipelines<DirectPipeline>>()
        .add_render_command::<Transparent2d, DirectDraw>()
        .add_systems(RenderStartup, init_pipeline.after(init_sprite_pipeline))
        .add_systems(ExtractSchedule, extract)
        .add_systems(
            Render,
            (
                queue_draws.in_set(RenderSystems::Queue),
                upload.in_set(RenderSystems::PrepareResources),
                bind_pages.in_set(RenderSystems::PrepareBindGroups),
            ),
        );
}

#[derive(Component)]
#[require(VisibilityClass, SyncToRenderWorld)]
#[component(on_add = visibility::add_visibility_class::<Self>)]
struct Draw {
    command: usize,
    texture: Option<AssetId<Image>>,
}

#[allow(clippy::type_complexity)]
fn build_draws(
    mut commands: Commands,
    mut rigs: Query<(Entity, &mut SpineSkeleton), (With<SpineDirect2d>, Without<SpineRender3d>)>,
    skeletons: Res<Assets<SpineSkeletonAsset>>,
    atlases: Res<Assets<SpineAtlasAsset>>,
    mut children: Query<(&mut Draw, &mut Aabb, &mut Visibility)>,
) {
    for (parent, mut rig) in &mut rigs {
        if rig.paused {
            continue;
        }
        let Some(atlas) = skeletons
            .get(&rig.asset)
            .and_then(|a| atlases.get(&a.atlas))
        else {
            continue;
        };
        let Some(state) = rig.state.as_mut() else {
            continue;
        };
        if !state.meshes.is_empty() {
            mesh::clear_children(&mut commands, state);
        }
        let batches = state.renderer.commands();
        for (command, batch) in batches.iter().enumerate() {
            let (left, right, bottom, top) =
                batch.position_bounds().expect("nonempty render command");
            let bounds = Aabb::from_min_max(Vec3::new(left, bottom, 0.), Vec3::new(right, top, 0.));
            let draw = Draw {
                command,
                texture: atlas.pages.get(batch.texture.0 as usize).map(Handle::id),
            };
            if let Some(&child) = state.children.get(command) {
                let (mut current, mut aabb, mut visibility) =
                    children.get_mut(child).expect("direct draw child");
                *current = draw;
                *aabb = bounds;
                visibility.set_if_neq(Visibility::Inherited);
            } else {
                let child = commands
                    .spawn((
                        draw,
                        bounds,
                        Visibility::Inherited,
                        ChildOf(parent),
                        Transform::from_xyz(0., 0., command as f32 * mesh::Z_OFFSET_PER_COMMAND),
                    ))
                    .id();
                state.children.push(child);
            }
        }
        for &child in &state.children[batches.len()..] {
            if let Ok((_, _, mut visibility)) = children.get_mut(child) {
                visibility.set_if_neq(Visibility::Hidden);
            }
        }
    }
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Vertex {
    xy: [f32; 2],
    uv: [f32; 2],
    light: u32,
    dark: u32,
}

struct Batch {
    draw_tick: Tick,
    transform_tick: Tick,
    z: f32,
    texture: AssetId<Image>,
    blend: SpineBlendMode,
    indices: Range<u32>,
    instance: u32,
}

#[derive(Resource)]
struct Geometry {
    vertices: RawBufferVec<Vertex>,
    indices: RawBufferVec<u32>,
    transforms: RawBufferVec<[[f32; 4]; 3]>,
    batches: MainEntityHashMap<Batch>,
}

impl Default for Geometry {
    fn default() -> Self {
        Self {
            vertices: RawBufferVec::new(BufferUsages::VERTEX),
            indices: RawBufferVec::new(BufferUsages::INDEX),
            transforms: RawBufferVec::new(BufferUsages::VERTEX),
            batches: default(),
        }
    }
}

#[allow(clippy::type_complexity)]
fn extract(
    draws: Extract<
        Query<(
            Entity,
            Ref<Draw>,
            &ChildOf,
            Ref<GlobalTransform>,
            &ViewVisibility,
        )>,
    >,
    rigs: Extract<Query<&SpineSkeleton>>,
    mut geometry: ResMut<Geometry>,
) {
    // Keep the entire upload when a paused scene and its visible set are
    // unchanged. A count alone misses a swap between two equally sized rigs.
    let visible = || draws.iter().filter(|(_, _, _, _, v)| v.get());
    let mut count = 0;
    let unchanged = visible().all(|(entity, draw, _, transform, _)| {
        count += 1;
        geometry
            .batches
            .get(&MainEntity::from(entity))
            .is_some_and(|batch| {
                batch.draw_tick == draw.last_changed()
                    && batch.transform_tick == transform.last_changed()
            })
    });
    if unchanged && count == geometry.batches.len() {
        return;
    }
    let geo = &mut *geometry;
    geo.batches.clear();
    geo.vertices.clear();
    geo.indices.clear();
    geo.transforms.clear();
    for (entity, draw, parent, transform, _) in visible() {
        let Ok(rig) = rigs.get(parent.parent()) else {
            continue;
        };
        let Some(state) = &rig.state else { continue };
        let Some(texture) = draw.texture else {
            continue;
        };
        let Some(cmd) = state.renderer.commands().get(draw.command) else {
            continue;
        };
        if cmd.indices.is_empty() {
            continue;
        }
        let base = geo.vertices.len() as u32;
        let first = geo.indices.len() as u32;
        geo.vertices.extend((0..cmd.num_vertices()).map(|i| Vertex {
            xy: [cmd.positions[2 * i], cmd.positions[2 * i + 1]],
            uv: [cmd.uvs[2 * i], cmd.uvs[2 * i + 1]],
            light: cmd.colors[i],
            dark: cmd.dark_colors[i],
        }));
        geo.indices
            .extend(cmd.indices.iter().map(|&i| base + u32::from(i)));
        // Spine vertices have local z = 0, so omit the third column.
        let [x, y, _, origin] = transform.to_matrix().to_cols_array_2d();
        let instance = geo.transforms.push([x, y, origin]) as u32;
        geo.batches.insert(
            entity.into(),
            Batch {
                draw_tick: draw.last_changed(),
                transform_tick: transform.last_changed(),
                z: origin[2],
                texture,
                blend: cmd.blend_mode.into(),
                indices: first..geo.indices.len() as u32,
                instance,
            },
        );
    }
}

fn upload(mut geometry: ResMut<Geometry>, device: Res<RenderDevice>, queue: Res<RenderQueue>) {
    if geometry.is_changed() && !geometry.batches.is_empty() {
        let geo = geometry.bypass_change_detection();
        geo.vertices.write_buffer(&device, &queue);
        geo.indices.write_buffer(&device, &queue);
        geo.transforms.write_buffer(&device, &queue);
    }
}

#[derive(Resource)]
struct DirectPipeline(RenderPipelineDescriptor);

fn init_pipeline(mut commands: Commands, sprites: Res<SpritePipeline>, assets: Res<AssetServer>) {
    // Reuse Bevy's view and texture layouts, including the sprite depth state.
    let mut desc = sprites.specialize(SpritePipelineKey::from_target_format(
        TextureFormat::Rgba8UnormSrgb,
    ));
    desc.label = Some("spine_direct_2d".into());
    let shader = load_embedded_asset!(assets.as_ref(), "direct.wesl");
    desc.vertex.shader = shader.clone();
    desc.fragment.as_mut().unwrap().shader = shader;
    desc.vertex.buffers = vec![
        VertexBufferLayout::from_vertex_formats(
            VertexStepMode::Vertex,
            [
                VertexFormat::Float32x2,
                VertexFormat::Float32x2,
                VertexFormat::Uint32,
                VertexFormat::Uint32,
            ],
        ),
        VertexBufferLayout::from_vertex_formats(
            VertexStepMode::Instance,
            [VertexFormat::Float32x4; 3],
        )
        .offset_locations_by(4),
    ];
    commands.insert_resource(DirectPipeline(desc));
}

impl SpecializedRenderPipeline for DirectPipeline {
    type Key = (TextureFormat, u32, SpineBlendMode);
    fn specialize(&self, (format, samples, blend): Self::Key) -> RenderPipelineDescriptor {
        let mut desc = self.0.clone();
        desc.multisample.count = samples;
        let target = desc.fragment.as_mut().unwrap().targets[0].as_mut().unwrap();
        target.format = format;
        target.blend = Some(blend.blend_state());
        desc
    }
}

struct AtlasBinding {
    view: TextureViewId,
    sampler: SamplerId,
    group: BindGroup,
}

#[derive(Resource, Default)]
struct AtlasBindings(HashMap<AssetId<Image>, AtlasBinding>);

fn bind_pages(
    mut pages: ResMut<AtlasBindings>,
    images: Res<RenderAssets<GpuImage>>,
    geometry: Res<Geometry>,
    device: Res<RenderDevice>,
    pipeline: Res<DirectPipeline>,
    cache: Res<PipelineCache>,
) {
    pages.0.retain(|id, page| {
        images.get(*id).is_some_and(|image| {
            image.texture_view.id() == page.view && image.sampler.id() == page.sampler
        })
    });
    for batch in geometry.batches.values() {
        let Some(image) = images.get(batch.texture) else {
            continue;
        };
        pages
            .0
            .entry(batch.texture)
            .or_insert_with(|| AtlasBinding {
                view: image.texture_view.id(),
                sampler: image.sampler.id(),
                group: device.create_bind_group(
                    "spine_atlas",
                    &cache.get_bind_group_layout(&pipeline.0.layout[1]),
                    &BindGroupEntries::sequential((&image.texture_view, &image.sampler)),
                ),
            });
    }
}

fn queue_draws(
    geometry: Res<Geometry>,
    views: Query<(&ExtractedView, &RenderVisibleEntities, &Msaa)>,
    mut phases: ResMut<ViewSortedRenderPhases<Transparent2d>>,
    draws: Res<DrawFunctions<Transparent2d>>,
    pipeline: Res<DirectPipeline>,
    mut pipelines: ResMut<SpecializedRenderPipelines<DirectPipeline>>,
    cache: Res<PipelineCache>,
) {
    if geometry.batches.is_empty() {
        return;
    }
    let draw_function = draws.read().id::<DirectDraw>();
    for (view, visible, msaa) in &views {
        let Some(phase) = phases.get_mut(&view.retained_view_entity) else {
            continue;
        };
        let Some(children) = visible.get::<Draw>() else {
            continue;
        };
        for (&entity, &main) in children.iter_visible() {
            let Some(batch) = geometry.batches.get(&main) else {
                continue;
            };
            let key = (view.target_format, msaa.samples(), batch.blend);
            phase.add_transient(Transparent2d {
                draw_function,
                entity: (entity, main),
                pipeline: pipelines.specialize(&cache, &pipeline, key),
                sort_key: FloatOrd(batch.z),
                batch_range: 0..1,
                extra_index: PhaseItemExtraIndex::None,
                extracted_index: usize::MAX,
                indexed: true,
            });
        }
    }
}

type DirectDraw = (SetItemPipeline, SetSpriteViewBindGroup<0>, DrawBatch);
struct DrawBatch;

impl RenderCommand<Transparent2d> for DrawBatch {
    type Param = (SRes<Geometry>, SRes<AtlasBindings>);
    type ViewQuery = ();
    type ItemQuery = ();

    fn render<'w>(
        item: &Transparent2d,
        _: ROQueryItem<'w, '_, Self::ViewQuery>,
        _: Option<ROQueryItem<'w, '_, Self::ItemQuery>>,
        (geometry, pages): SystemParamItem<'w, '_, Self::Param>,
        pass: &mut TrackedRenderPass<'w>,
    ) -> RenderCommandResult {
        let geo = geometry.into_inner();
        let batch = &geo.batches[&item.main_entity()];
        let Some(page) = pages.into_inner().0.get(&batch.texture) else {
            return RenderCommandResult::Skip;
        };
        pass.set_bind_group(1, &page.group, &[]);
        pass.set_vertex_buffer(0, geo.vertices.buffer().unwrap().slice(..));
        pass.set_vertex_buffer(1, geo.transforms.buffer().unwrap().slice(..));
        pass.set_index_buffer(geo.indices.buffer().unwrap().slice(..), IndexFormat::Uint32);
        pass.draw_indexed(batch.indices.clone(), 0, batch.instance..batch.instance + 1);
        RenderCommandResult::Success
    }
}
