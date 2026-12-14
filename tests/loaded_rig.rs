//! Exercise the render paths with small, loaded skeletons and no GPU.
use bevy::{asset::AssetPlugin, mesh::MeshPlugin, prelude::*};
use spine_bevy::{
    SpineAtlasAsset, SpineDirect2d, SpineMaterial, SpineMaterial3d, SpinePlugin, SpineRender3d,
    SpineSkeleton, SpineSkeletonAsset, SpineSkeletonState, SpineStateEvent,
};
use spine_runtime::{
    atlas::Atlas,
    load::{AtlasAttachmentLoader, SkeletonJson},
};

fn rig() -> (App, Entity) {
    rig_from_json(
        r#"{
        "bones": [{"name":"root"}],
        "slots": [{"name":"slot","bone":"root","attachment":"quad"}],
        "skins": [{"name":"default","attachments":{"slot":{"quad":{"width":8,"height":8}}}}],
        "animations": {"idle": {}}
    }"#,
    )
}

fn rig_from_json(json: &str) -> (App, Entity) {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        MeshPlugin,
        SpinePlugin,
    ));

    let atlas = Atlas::parse("page.png\nsize: 8,8\nquad\nbounds: 0,0,8,8\n").unwrap();
    let mut loader = AtlasAttachmentLoader::new(&atlas);
    let data = SkeletonJson::with_loader(&mut loader)
        .read_str(json)
        .unwrap();
    let world = app.world_mut();
    let atlas = world
        .resource_mut::<Assets<SpineAtlasAsset>>()
        .add(SpineAtlasAsset {
            atlas: atlas.into(),
            pages: vec![Handle::default()],
        });
    let asset = world
        .resource_mut::<Assets<SpineSkeletonAsset>>()
        .add(SpineSkeletonAsset {
            data: data.into(),
            atlas,
        });
    let entity = world.spawn(SpineSkeleton::new(asset)).id();
    (app, entity)
}

fn state(app: &App, entity: Entity) -> &SpineSkeletonState {
    app.world()
        .get::<SpineSkeleton>(entity)
        .unwrap()
        .state
        .as_ref()
        .unwrap()
}

fn modifications<A: Asset>(app: &mut App) -> usize {
    app.world_mut()
        .resource_mut::<Messages<AssetEvent<A>>>()
        .drain()
        .filter(|ev| matches!(ev, AssetEvent::Modified { .. }))
        .count()
}

#[test]
fn children_inherit_visibility_from_the_first_frame_and_survive_reuse() {
    let (mut app, entity) = rig();
    app.world_mut()
        .entity_mut(entity)
        .insert(Visibility::Hidden);
    app.update();
    let child = state(&app, entity).children[0];
    assert_eq!(
        app.world().get::<Visibility>(child),
        Some(&Visibility::Inherited)
    );
    let mesh = &app.world().get::<Mesh2d>(child).unwrap().0;
    assert_eq!(
        app.world()
            .resource::<Assets<Mesh>>()
            .get(mesh)
            .unwrap()
            .count_vertices(),
        4
    );

    for (alpha, expected) in [(0.0, Visibility::Hidden), (1.0, Visibility::Inherited)] {
        app.world_mut()
            .get_mut::<SpineSkeleton>(entity)
            .unwrap()
            .skeleton_mut()
            .unwrap()
            .slots[0]
            .posed
            .applied_mut()
            .color
            .a = alpha;
        app.update();
        assert_eq!(state(&app, entity).children, [child]);
        assert_eq!(app.world().get::<Visibility>(child), Some(&expected));
    }
}

#[test]
fn direct_batches_tints_but_keeps_blend_boundaries_and_restores_meshes() {
    let (mut app, entity) = rig_from_json(
        r#"{
        "bones": [{"name":"root"}],
        "slots": [
            {"name":"red","bone":"root","attachment":"quad","color":"ff0000ff"},
            {"name":"blue","bone":"root","attachment":"quad","color":"0000ffff"},
            {"name":"glow","bone":"root","attachment":"quad","blend":"additive"}
        ],
        "skins": [{"name":"default","attachments":{
            "red":{"quad":{"width":8,"height":8}},
            "blue":{"quad":{"x":8,"width":8,"height":8}},
            "glow":{"quad":{"width":8,"height":8}}
        }}]
    }"#,
    );
    app.world_mut().entity_mut(entity).insert(SpineDirect2d);
    app.update();
    let direct = state(&app, entity);
    assert!(direct.meshes.is_empty() && direct.materials.is_empty());
    assert_eq!(direct.children.len(), 2);
    let first = &direct.renderer.commands()[0];
    assert_eq!(first.num_vertices(), 8);
    assert_eq!((first.colors[0], first.colors[4]), (0xffff0000, 0xff0000ff));
    let children = direct.children.clone();
    let bounds = app
        .world()
        .get::<bevy::camera::primitives::Aabb>(children[0])
        .unwrap();
    assert_eq!(bounds.half_extents.x, 8.);
    app.update();
    assert_eq!(state(&app, entity).children, children);
    app.world_mut().entity_mut(entity).insert(SpineRender3d);
    app.update();
    assert_eq!(state(&app, entity).materials_3d.len(), 3);
    assert!(
        children
            .iter()
            .all(|&child| app.world().get_entity(child).is_err())
    );
    app.world_mut().entity_mut(entity).remove::<SpineRender3d>();
    app.update();
    assert_eq!(state(&app, entity).children.len(), 2);
    app.world_mut().entity_mut(entity).remove::<SpineDirect2d>();
    app.update();
    assert_eq!(state(&app, entity).materials.len(), 3);
}

#[test]
fn switching_pipelines_replaces_the_child_without_leaving_old_draws() {
    let (mut app, entity) = rig();
    app.update();
    let old = state(&app, entity).children[0];
    app.world_mut().entity_mut(entity).insert(SpineRender3d);
    app.update();
    let new = state(&app, entity).children[0];
    assert!(app.world().get_entity(old).is_err());
    assert!(app.world().get::<Mesh3d>(new).is_some());
    assert!(state(&app, entity).materials.is_empty());
    app.world_mut().entity_mut(entity).remove::<SpineRender3d>();
    app.update();
    assert!(app.world().get_entity(new).is_err());
    assert!(
        app.world()
            .get::<Mesh2d>(state(&app, entity).children[0])
            .is_some()
    );
}

#[test]
fn only_changed_materials_and_unpaused_meshes_are_modified() {
    for use_3d in [false, true] {
        let (mut app, entity) = rig();
        if use_3d {
            app.world_mut().entity_mut(entity).insert(SpineRender3d);
        }
        app.update();
        app.update();
        assert_eq!(modifications::<SpineMaterial>(&mut app), 0);
        assert_eq!(modifications::<SpineMaterial3d>(&mut app), 0);
        assert_eq!(modifications::<Mesh>(&mut app), 1);
        app.world_mut()
            .get_mut::<SpineSkeleton>(entity)
            .unwrap()
            .paused = true;
        app.update();
        assert_eq!(modifications::<Mesh>(&mut app), 0);
        {
            let mut sk = app.world_mut().get_mut::<SpineSkeleton>(entity).unwrap();
            sk.paused = false;
            sk.skeleton_mut().unwrap().color.a = 0.5;
        }
        app.update();
        assert_eq!(modifications::<Mesh>(&mut app), 1);
        assert_eq!(
            modifications::<SpineMaterial>(&mut app),
            usize::from(!use_3d)
        );
        assert_eq!(
            modifications::<SpineMaterial3d>(&mut app),
            usize::from(use_3d)
        );
    }
}

#[test]
fn lifecycle_events_are_delivered_once_even_when_paused() {
    let (mut app, entity) = rig();
    app.update();
    {
        let mut sk = app.world_mut().get_mut::<SpineSkeleton>(entity).unwrap();
        sk.paused = true;
        sk.play(0, "idle", false);
    }
    app.update();
    app.update();
    let events = app
        .world_mut()
        .resource_mut::<Messages<SpineStateEvent>>()
        .drain()
        .collect::<Vec<_>>();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].entity, entity);
    assert_eq!(
        events[0].event.kind,
        spine_runtime::animation::EventType::Start
    );
}
