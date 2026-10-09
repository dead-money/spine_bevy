# Changelog

All notable changes to this crate are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). While the crate is
pre-1.0, any `0.x` release may contain breaking changes.

## [Unreleased]

## [0.3.0] - 2026-10-09

### Changed

- **Breaking:** targets Bevy 0.20. Bevy 0.19 users should stay on
  `spine_bevy` 0.2.
- The materials' shaders are ported to WESL, which replaces naga_oil in
  Bevy 0.20, and are now `spine.wesl` and `spine_3d.wesl`.

## [0.2.2] - 2026-10-01

### Changed

- Refreshed the API docs and README.

## [0.2.1] - 2026-10-01

### Fixed

- Slot tint-black now uses Spine's two-color formula. A dark color used to
  darken the slot instead of tinting its shadows toward that color.
- Slot alpha now fades color as well as coverage, so fading slots no longer
  glow under premultiplied-alpha blending.

### Changed

- Requires `spine_runtime` 0.2.1.
- Corrected and tightened the API docs and comments throughout.
- The README lists linear-space blending as a known limitation.

## [0.2.0] - 2026-10-01

### Changed

- **Breaking:** targets Bevy 0.19 and Spine 4.3, through `spine_runtime` 0.2.
  4.2 exports no longer load.
- The crate is renamed from `dm_spine_bevy` to `spine_bevy`.
- Licensed under MIT. This crate's code is original rather than a `spine-cpp`
  derivative; `spine_runtime`, which it depends on, stays under the Spine
  Runtimes License, so its Spine Editor license requirement still applies.

## [0.1.0]

Bevy 0.18 and Spine 4.2, as `dm_spine_bevy`. Never published; the last commit
is `8c7be8a`.
