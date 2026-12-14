//! Exercise both render paths with a real, single-quad skeleton and no GPU.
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
        .read_str(
            r#"{
        "bones": [{"name":"root"}],
        "slots": [{"name":"slot","bone":"root","attachment":"quad"}],
        "skins": [{"name":"default","attachments":{"slot":{"quad":{"width":8,"height":8}}}}],
        "animations": {"idle": {}}
    }"#,
        )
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
fn streamed_rigs_share_the_layout_but_keep_independent_bounds() {
    use bevy::camera::primitives::Aabb;

    let (mut app, first) = rig();
    let asset = app
        .world()
        .get::<SpineSkeleton>(first)
        .unwrap()
        .asset
        .clone();
    app.world_mut().entity_mut(first).insert(SpineDirect2d);
    let second = app
        .world_mut()
        .spawn((SpineSkeleton::new(asset), SpineDirect2d))
        .id();
    app.update();
    let child = state(&app, first).children[0];
    let other = state(&app, second).children[0];
    assert_eq!(state(&app, first).meshes, state(&app, second).meshes);
    app.world_mut()
        .get_mut::<SpineSkeleton>(first)
        .unwrap()
        .skeleton_mut()
        .unwrap()
        .x = 16.;
    app.update();
    assert_eq!(modifications::<Mesh>(&mut app), 0);
    assert_eq!(state(&app, first).children, [child]);
    assert_eq!(app.world().get::<Aabb>(child).unwrap().center.x, 16.);
    assert_eq!(app.world().get::<Aabb>(other).unwrap().center.x, 0.);

    app.world_mut().entity_mut(first).remove::<SpineDirect2d>();
    app.world_mut().entity_mut(second).insert(SpineRender3d);
    app.update();
    assert!(app.world().get_entity(child).is_err());
    assert!(app.world().get_entity(other).is_err());
    let mesh = &state(&app, first).meshes[0];
    assert_eq!(
        app.world()
            .resource::<Assets<Mesh>>()
            .get(mesh)
            .unwrap()
            .count_vertices(),
        4
    );
    assert!(
        app.world()
            .get::<Mesh3d>(state(&app, second).children[0])
            .is_some()
    );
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
