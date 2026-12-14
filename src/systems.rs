//! The plugin's systems, their [`SpineSet`]s, and the event messages.
//! [`SpinePlugin`](crate::SpinePlugin) schedules all of them; they are
//! public for apps that order their own systems against them.

use std::sync::Arc;

use bevy::camera::{
    primitives::Aabb,
    visibility::{NoCpuCulling, NoFrustumCulling, RenderLayers, VisibilityRange},
};
use bevy::prelude::*;

use spine_runtime::animation::{
    AnimationState, AnimationStateData, Event as SpineEvent, state::StateEvent,
};
use spine_runtime::render::SkeletonRenderer;
use spine_runtime::skeleton::{Physics, Skeleton};

use crate::asset::SpineSkeletonAsset;
use crate::components::{
    SpinePoseCache, SpineRender2d, SpineRender3d, SpineSkeleton, SpineSkeletonState,
};

/// The plugin's system sets, chained in this order in `Update`.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SpineSet {
    /// Inserts [`SpineRender2d`] on skeletons with no render-mode marker.
    EnsureMarkers,
    /// Builds [`SpineSkeletonState`] once the asset has loaded.
    Init,
    /// Advances and applies animations, updates world transforms, renders.
    Tick,
    /// Writes the frame's render commands into meshes and materials.
    BuildMeshes,
    /// Forwards events as [`SpineStateEvent`] and [`SpineKeyframeEvent`]
    /// messages.
    Events,
}

/// Inserted by [`initialize_spine_skeletons`] once a skeleton's runtime state
/// exists.
#[derive(Component, Debug, Clone, Copy)]
pub struct SpineInitialized;

/// Builds the [`Skeleton`] and [`AnimationState`] for each uninitialized
/// [`SpineSkeleton`] whose asset has loaded, applies the pending animation
/// and skin (logging failures), and inserts [`SpineInitialized`].
pub fn initialize_spine_skeletons(
    mut commands: Commands,
    mut query: Query<(Entity, &mut SpineSkeleton), Without<SpineInitialized>>,
    assets: Res<Assets<SpineSkeletonAsset>>,
) {
    for (entity, mut sk) in &mut query {
        let Some(asset) = assets.get(&sk.asset) else {
            continue;
        };

        let data = Arc::clone(&asset.data);
        let mut skeleton = Skeleton::new(Arc::clone(&data));
        skeleton.update_world_transform(Physics::None);

        let state_data = Arc::new(AnimationStateData::new(Arc::clone(&data)));
        let mut animation_state = AnimationState::new(state_data);

        if let Some(pending) = sk.pending_animation.take()
            && let Err(err) =
                animation_state.set_animation_by_name(pending.track, &pending.name, pending.looping)
        {
            warn!(
                "spine_bevy: pending animation {:?} on track {} failed: {err:?}",
                pending.name, pending.track
            );
        }

        if let Some(skin) = sk.pending_skin.take() {
            if let Err(err) = skeleton.set_skin_by_name(&skin) {
                warn!("spine_bevy: pending skin {skin:?} failed: {err:?}");
            } else {
                skeleton.setup_pose_slots();
            }
        }

        sk.state = Some(SpineSkeletonState {
            skeleton,
            animation_state,
            renderer: SkeletonRenderer::new(),
            events: Vec::new(),
            meshes: Vec::new(),
            materials: Vec::new(),
            materials_3d: Vec::new(),
            children: Vec::new(),
        });
        commands.entity(entity).insert(SpineInitialized);
    }
}

/// Inserts [`SpineRender2d`] on every [`SpineSkeleton`] that has neither
/// render-mode marker, making 2D the default.
#[allow(clippy::type_complexity)]
pub fn ensure_spine_render_marker(
    mut commands: Commands,
    query: Query<
        Entity,
        (
            With<SpineSkeleton>,
            Without<SpineRender2d>,
            Without<SpineRender3d>,
        ),
    >,
) {
    for entity in &query {
        commands.entity(entity).insert(SpineRender2d);
    }
}

// Event-only advancement discards rotation history and doesn't apply the
// terminal zero-weight pose. Never defer a mix, transition or finite end.
fn can_defer(state: &SpineSkeletonState) -> bool {
    let anim = &state.animation_state;
    if anim.tracks().len() != 1 || !state.skeleton.data().constraints.is_empty() {
        return false;
    }
    let Some(track) = anim.track(0).and_then(|id| anim.entry(id)) else {
        return false;
    };
    track.alpha == 1.0
        && track.delay <= 0.0
        && track.track_end == f32::MAX
        && track.mixing_from.is_none()
        && track.next.is_none()
        && !track.additive
        && !track.is_empty_animation()
}

/// Advances each unpaused, initialized skeleton by `delta_secs * time_scale`:
/// updates and applies its [`AnimationState`], collects keyframe events,
/// updates world transforms with the component's [`Physics`] mode, and
/// renders into its [`SkeletonRenderer`]. [`SpinePoseCache`] skips redundant
/// pose and mesh updates. Runs in parallel over skeletons.
#[allow(clippy::type_complexity)]
pub fn tick_spine_skeletons(
    time: Res<Time>,
    mut query: Query<
        (
            &mut SpineSkeleton,
            &SpinePoseCache,
            Ref<Visibility>,
            Entity,
            Has<SpineRender3d>,
        ),
        With<SpineInitialized>,
    >,
    culling: Query<
        (&ViewVisibility, Option<&RenderLayers>, Has<Aabb>),
        (
            Without<VisibilityRange>,
            Without<NoCpuCulling>,
            Without<NoFrustumCulling>,
        ),
    >,
) {
    let base_dt = time.delta_secs();
    query
        .par_iter_mut()
        .for_each(|(mut sk, cache, visibility, entity, is_3d)| {
            if sk.paused {
                return;
            }
            let physics = sk.physics;
            let dt = base_dt * sk.time_scale;
            let idle = sk.time_scale == 0.0 || *visibility == Visibility::Hidden;
            let edited = sk.is_changed() || visibility.is_changed();
            let Some(state) = sk.bypass_change_detection().state.as_mut() else {
                return;
            };
            let drawn = if is_3d {
                !state.materials_3d.is_empty()
            } else {
                !state.materials.is_empty()
            };
            // Only the root box covers the whole animation. Its visibility
            // says nothing about a mesh drawn on a different camera layer.
            let offscreen = || {
                let Ok((visible, layers, true)) = culling.get(entity) else {
                    return false;
                };
                !visible.get()
                    && state.children.iter().all(|&child| {
                        culling.get(child).is_ok_and(|(view, child_layers, _)| {
                            !view.get()
                                && child_layers.unwrap_or_default() == layers.unwrap_or_default()
                        })
                    })
            };
            let reuse = !edited
                && drawn
                && match cache {
                    SpinePoseCache::Disabled => false,
                    SpinePoseCache::HiddenAndFrozen => idle,
                    SpinePoseCache::Offscreen => idle || offscreen(),
                }
                && can_defer(state);
            state.animation_state.update(dt);
            state.events.clear();
            if reuse {
                state.animation_state.apply_events(&mut state.events);
                state.skeleton.update(dt);
                return;
            }
            state
                .animation_state
                .apply(&mut state.skeleton, &mut state.events);
            state.skeleton.update(dt);
            state.skeleton.update_world_transform(physics);
            let _ = state.renderer.render(&state.skeleton);
            sk.set_changed();
        });
}

/// A track-entry lifecycle event, or a keyframe event wrapped as
/// `EventType::Event`, from the skeleton on `entity`. Read with a
/// `MessageReader`.
#[derive(Message, Debug, Clone)]
pub struct SpineStateEvent {
    /// The [`SpineSkeleton`] entity.
    pub entity: Entity,
    pub event: StateEvent,
}

/// A keyframe event from the skeleton on `entity`. The same event also
/// arrives as a [`SpineStateEvent`] with `EventType::Event`; this message is
/// for readers that want only keyframes.
#[derive(Message, Debug, Clone)]
pub struct SpineKeyframeEvent {
    /// The [`SpineSkeleton`] entity.
    pub entity: Entity,
    pub event: SpineEvent,
}

/// Drains each skeleton's state and keyframe events into
/// [`SpineStateEvent`] and [`SpineKeyframeEvent`] messages.
pub fn drain_spine_events(
    mut query: Query<(Entity, &mut SpineSkeleton)>,
    mut pending: Local<Vec<StateEvent>>,
    mut state_writer: MessageWriter<SpineStateEvent>,
    mut keyframe_writer: MessageWriter<SpineKeyframeEvent>,
) {
    for (entity, mut sk) in &mut query {
        // Draining messages isn't a pose edit.
        let Some(state) = sk.bypass_change_detection().state.as_mut() else {
            continue;
        };
        state.animation_state.drain_events_into(&mut pending);
        for event in pending.drain(..) {
            state_writer.write(SpineStateEvent { entity, event });
        }
        for event in state.events.drain(..) {
            keyframe_writer.write(SpineKeyframeEvent { entity, event });
        }
    }
}
