//! Time and tweening. Integer frames internally - no FP drift on scrub/import.

use std::collections::BTreeSet;

use glam::DVec2;
use renamite_geometry::{Affine, Anchor, VectorPath, match_topology};
use serde::{Deserialize, Serialize};

mod tween_sequence;
pub use tween_sequence::{
    LoopPolicy, TweenBuilder, TweenPlayer, TweenSequence, TweenStep, TweenStepKind,
};

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct Frame(pub i64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameRate {
    pub num: u32,
    pub den: u32,
}

impl FrameRate {
    pub fn fps(self) -> f64 {
        if self.num == 0 {
            return 0.0;
        }
        self.num as f64 / self.den.max(1) as f64
    }
    pub fn secs_to_frames(self, secs: f64) -> f64 {
        if !secs.is_finite() {
            return 0.0;
        }
        let frames = secs * self.fps();
        if frames.is_finite() { frames } else { 0.0 }
    }
    pub fn frames_to_secs(self, frames: f64) -> f64 {
        let fps = self.fps();
        if fps <= 0.0 || !fps.is_finite() {
            return 0.0;
        }
        frames / fps
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Interpolation {
    Hold,
    Linear,
    CubicBezier,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct EasingHandle {
    pub x: f64,
    pub y: f64,
}

impl EasingHandle {
    pub const LINEAR_OUT: Self = Self {
        x: 1.0 / 3.0,
        y: 1.0 / 3.0,
    };
    pub const LINEAR_IN: Self = Self {
        x: 2.0 / 3.0,
        y: 2.0 / 3.0,
    };
    pub fn clamped(self) -> Self {
        Self {
            x: self.x.clamp(0.0, 1.0),
            y: self.y,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Keyframe<T> {
    pub frame: Frame,
    pub value: T,
    /// Applies to the segment *after* this key (Lottie-compatible).
    pub interpolation: Interpolation,
    /// This key outgoing (Lottie `o`).
    pub ease_out: EasingHandle,
    /// Next key incoming (Lottie `i`) - stored on the left key of the segment.
    pub ease_in: EasingHandle,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Animated<T> {
    pub base: T,
    /// Invariant: sorted by frame, unique frames.
    pub keyframes: Vec<Keyframe<T>>,
}

/// Alt+click on a timeline key cycles these (Glaxnimate 0.6 behavior).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EasingPreset {
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
    Anticipate,
    Overshoot,
    Hold,
}

impl EasingPreset {
    /// (interpolation, ease_out, ease_in) for the segment after a key.
    pub fn segment(self) -> (Interpolation, EasingHandle, EasingHandle) {
        use EasingPreset::*;
        let h = |x, y| EasingHandle { x, y };
        match self {
            Linear => (
                Interpolation::Linear,
                EasingHandle::LINEAR_OUT,
                EasingHandle::LINEAR_IN,
            ),
            EaseIn => (Interpolation::CubicBezier, h(0.42, 0.0), h(1.0, 1.0)),
            EaseOut => (Interpolation::CubicBezier, h(0.0, 0.0), h(0.58, 1.0)),
            EaseInOut => (Interpolation::CubicBezier, h(0.42, 0.0), h(0.58, 1.0)),
            Anticipate => (Interpolation::CubicBezier, h(0.5, -0.3), h(0.8, 1.0)),
            Overshoot => (Interpolation::CubicBezier, h(0.2, 0.0), h(0.5, 1.3)),
            Hold => (
                Interpolation::Hold,
                EasingHandle::LINEAR_OUT,
                EasingHandle::LINEAR_IN,
            ),
        }
    }

    pub fn next(self) -> Self {
        use EasingPreset::*;
        match self {
            Linear => EaseIn,
            EaseIn => EaseOut,
            EaseOut => EaseInOut,
            EaseInOut => Anticipate,
            Anticipate => Overshoot,
            Overshoot => Hold,
            Hold => Linear,
        }
    }

    /// Detect which preset (if any) a segment currently matches.
    pub fn detect(i: Interpolation, o: EasingHandle, e: EasingHandle) -> Option<Self> {
        use EasingPreset::*;
        let eq =
            |a: EasingHandle, b: EasingHandle| (a.x - b.x).abs() < 1e-6 && (a.y - b.y).abs() < 1e-6;
        for p in [
            Linear, EaseIn, EaseOut, EaseInOut, Anticipate, Overshoot, Hold,
        ] {
            let (pi, po, pe) = p.segment();
            if pi == i && (i == Interpolation::Hold || (eq(po, o) && eq(pe, e))) {
                return Some(p);
            }
        }
        None
    }
}

pub trait Tween: Clone {
    fn tween(a: &Self, b: &Self, t: f64) -> Self;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyEdit {
    Added,
    Updated,
}

/// Progress through a segment: maps normalized time u∈[0,1] to eased t∈[0,1].
/// This is the single easing implementation shared by `Animated<T>` and clip tracks.
pub fn ease_progress(i: Interpolation, out: EasingHandle, inn: EasingHandle, u: f64) -> f64 {
    let u = if u.is_finite() {
        u.clamp(0.0, 1.0)
    } else {
        0.0
    };
    match i {
        Interpolation::Hold => 0.0,
        Interpolation::Linear => u,
        Interpolation::CubicBezier => {
            let t = solve_cubic_x(out.x, inn.x, u);
            cubic_at(t, out.y, inn.y)
        }
    }
}

impl<T: Tween> Animated<T> {
    pub fn new(base: T) -> Self {
        Self {
            base,
            keyframes: Vec::new(),
        }
    }

    pub fn value_at(&self, frame: f64) -> T {
        let ks = &self.keyframes;
        if ks.is_empty() {
            return self.base.clone();
        }
        if !frame.is_finite() {
            return self.base.clone();
        }
        if frame <= ks[0].frame.0 as f64 {
            return ks[0].value.clone();
        }
        let last = ks.len() - 1;
        if frame >= ks[last].frame.0 as f64 {
            return ks[last].value.clone();
        }
        let i = ks.partition_point(|k| (k.frame.0 as f64) <= frame) - 1;
        let (a, b) = (&ks[i], &ks[i + 1]);
        let span = (b.frame.0 - a.frame.0) as f64;
        if !span.is_finite() || span <= 0.0 {
            return a.value.clone();
        }
        let u = ((frame - a.frame.0 as f64) / span).clamp(0.0, 1.0);
        let y = ease_progress(a.interpolation, a.ease_out, a.ease_in, u);
        T::tween(&a.value, &b.value, y)
    }

    /// Insert-or-update. Updating keeps the key's existing easing.
    pub fn set_key(&mut self, frame: Frame, value: T) -> KeyEdit {
        match self.keyframes.binary_search_by_key(&frame, |k| k.frame) {
            Ok(i) => {
                self.keyframes[i].value = value;
                KeyEdit::Updated
            }
            Err(i) => {
                let (interpolation, ease_out, ease_in) = EasingPreset::Linear.segment();
                self.keyframes.insert(
                    i,
                    Keyframe {
                        frame,
                        value,
                        interpolation,
                        ease_out,
                        ease_in,
                    },
                );
                KeyEdit::Added
            }
        }
    }

    pub fn remove_key(&mut self, frame: Frame) -> Option<Keyframe<T>> {
        match self.keyframes.binary_search_by_key(&frame, |k| k.frame) {
            Ok(i) => Some(self.keyframes.remove(i)),
            Err(_) => None,
        }
    }

    /// Fails (returns false) if `to` is occupied by another key.
    pub fn move_key(&mut self, from: Frame, to: Frame) -> bool {
        if from == to {
            return true;
        }
        if self.key_at(to).is_some() {
            return false;
        }
        let Some(mut k) = self.remove_key(from) else {
            return false;
        };
        k.frame = to;
        let i = self.keyframes.partition_point(|x| x.frame < to);
        self.keyframes.insert(i, k);
        true
    }

    /// Returns the previous easing triple, if the key exists.
    pub fn set_easing(
        &mut self,
        frame: Frame,
        interpolation: Interpolation,
        ease_out: EasingHandle,
        ease_in: EasingHandle,
    ) -> Option<(Interpolation, EasingHandle, EasingHandle)> {
        let i = self
            .keyframes
            .binary_search_by_key(&frame, |k| k.frame)
            .ok()?;
        let k = &mut self.keyframes[i];
        let old = (k.interpolation, k.ease_out, k.ease_in);
        k.interpolation = interpolation;
        k.ease_out = ease_out.clamped();
        k.ease_in = ease_in.clamped();
        Some(old)
    }

    pub fn has_keys(&self) -> bool {
        !self.keyframes.is_empty()
    }
    pub fn key_at(&self, frame: Frame) -> Option<&Keyframe<T>> {
        self.keyframes
            .binary_search_by_key(&frame, |k| k.frame)
            .ok()
            .map(|i| &self.keyframes[i])
    }
}

fn cubic_at(t: f64, p1: f64, p2: f64) -> f64 {
    let mt = 1.0 - t;
    3.0 * mt * mt * t * p1 + 3.0 * mt * t * t * p2 + t * t * t
}
fn cubic_deriv(t: f64, p1: f64, p2: f64) -> f64 {
    let mt = 1.0 - t;
    3.0 * mt * mt * p1 + 6.0 * mt * t * (p2 - p1) + 3.0 * t * t * (1.0 - p2)
}
/// Newton with bisection fallback: find t with x(t) = u.
fn solve_cubic_x(x1: f64, x2: f64, u: f64) -> f64 {
    let x1 = if x1.is_finite() {
        x1.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let x2 = if x2.is_finite() {
        x2.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let u = if u.is_finite() {
        u.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let mut t = u;
    for _ in 0..8 {
        let err = cubic_at(t, x1, x2) - u;
        if err.abs() < 1e-7 {
            return t;
        }
        let d = cubic_deriv(t, x1, x2);
        if d.abs() < 1e-7 {
            break;
        }
        t = (t - err / d).clamp(0.0, 1.0);
    }
    let (mut lo, mut hi) = (0.0f64, 1.0f64);
    for _ in 0..32 {
        t = 0.5 * (lo + hi);
        if cubic_at(t, x1, x2) < u {
            lo = t
        } else {
            hi = t
        }
    }
    t
}

impl Tween for f64 {
    fn tween(a: &Self, b: &Self, t: f64) -> Self {
        a + (b - a) * t
    }
}
impl Tween for DVec2 {
    fn tween(a: &Self, b: &Self, t: f64) -> Self {
        *a + (*b - *a) * t
    }
}
impl Tween for glam::DVec4 {
    fn tween(a: &Self, b: &Self, t: f64) -> Self {
        *a + (*b - *a) * t
    }
}

/// Degrees; lerp WITHOUT modulo (preserves multi-turn values (like glax)).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Angle(pub f64);
impl Tween for Angle {
    fn tween(a: &Self, b: &Self, t: f64) -> Self {
        Angle(a.0 + (b.0 - a.0) * t)
    }
}

/// Morph tween: [`match_topology`] resamples and re-correlates differing
/// topologies, then anchors are lerped. Morphs it cannot make sense of Hold
/// (Lottie behavior).
impl Tween for VectorPath {
    fn tween(a: &Self, b: &Self, t: f64) -> Self {
        // Exactness at the ends, but not a clamp: easing can overshoot past 1.
        // The originals are returned, not the matched pair, so a keyframe's own
        // anchor list survives every frame it is actually resting on.
        if t == 0.0 {
            return a.clone();
        }
        if t == 1.0 {
            return b.clone();
        }
        let Some((a, b)) = match_topology(a, b) else {
            return if t < 1.0 { a.clone() } else { b.clone() };
        };
        VectorPath {
            closed: a.closed,
            anchors: a
                .anchors
                .iter()
                .zip(&b.anchors)
                .map(|(x, y)| Anchor {
                    pos: x.pos + (y.pos - x.pos) * t,
                    tan_in: x.tan_in + (y.tan_in - x.tan_in) * t,
                    tan_out: x.tan_out + (y.tan_out - x.tan_out) * t,
                    mode: x.mode,
                })
                .collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnimatedTransform {
    pub anchor: Animated<DVec2>,
    pub position: Animated<DVec2>,
    /// 100,100 = 100%.
    pub scale: Animated<DVec2>,
    pub rotation: Animated<Angle>,
    pub skew: Animated<f64>,
    pub skew_axis: Animated<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransformSample {
    pub anchor: DVec2,
    pub position: DVec2,
    pub scale: DVec2,
    pub rotation_deg: f64,
    pub skew: f64,
    pub skew_axis: f64,
}

impl TransformSample {
    /// Linear part (rotation * skew * scale) as an affine.
    pub fn linear_affine(&self) -> Affine {
        let axis = self.skew_axis.to_radians();
        let skew = Affine::rotate(axis)
            * Affine::skew(self.skew.to_radians().tan(), 0.0)
            * Affine::rotate(-axis);
        Affine::rotate(self.rotation_deg.to_radians())
            * skew
            * Affine::scale_non_uniform(self.scale.x / 100.0, self.scale.y / 100.0)
    }

    /// Full local affine: translate * linear * translate(-anchor).
    pub fn affine(&self) -> Affine {
        Affine::translate((self.position.x, self.position.y))
            * self.linear_affine()
            * Affine::translate((-self.anchor.x, -self.anchor.y))
    }
}

impl AnimatedTransform {
    pub fn identity() -> Self {
        Self {
            anchor: Animated::new(DVec2::ZERO),
            position: Animated::new(DVec2::ZERO),
            scale: Animated::new(DVec2::splat(100.0)),
            rotation: Animated::new(Angle(0.0)),
            skew: Animated::new(0.0),
            skew_axis: Animated::new(0.0),
        }
    }
    pub fn sample(&self, frame: f64) -> TransformSample {
        TransformSample {
            anchor: self.anchor.value_at(frame),
            position: self.position.value_at(frame),
            scale: self.scale.value_at(frame),
            rotation_deg: self.rotation.value_at(frame).0,
            skew: self.skew.value_at(frame),
            skew_axis: self.skew_axis.value_at(frame),
        }
    }

    fn linear_key_times(&self) -> BTreeSet<Frame> {
        let mut times = BTreeSet::new();
        times.extend(key_frames(&self.scale));
        times.extend(key_frames(&self.rotation));
        times.extend(key_frames(&self.skew));
        times.extend(key_frames(&self.skew_axis));
        times
    }

    fn linear_is_static(&self) -> bool {
        !self.scale.has_keys()
            && !self.rotation.has_keys()
            && !self.skew.has_keys()
            && !self.skew_axis.has_keys()
    }

    fn linear_is_identity(&self) -> bool {
        fn all<T>(prop: &Animated<T>, ok: impl Fn(&T) -> bool) -> bool {
            ok(&prop.base) && prop.keyframes.iter().all(|key| ok(&key.value))
        }
        all(&self.scale, |scale| *scale == DVec2::splat(100.0))
            && all(&self.rotation, |rotation| rotation.0 == 0.0)
            && all(&self.skew, |skew| *skew == 0.0)
    }

    /// Bake this transform, as a parent, into `child`'s local transform.
    /// Values at every key time match `self * child` exactly; keys are added
    /// where the parent animates, so frames between keys can drift when eased
    /// properties of both animate at once.
    pub fn compose_parent(&self, child: &Self) -> Self {
        let mut result = child.clone();

        let position_times = {
            let mut times = BTreeSet::new();
            times.extend(key_frames(&child.position));
            times.extend(key_frames(&self.position));
            times.extend(key_frames(&self.anchor));
            if !self.linear_is_static() && !self.linear_is_identity() {
                times.extend(self.linear_key_times());
            }
            times
        };
        let position_at = |frame: f64| {
            let parent = self.sample(frame);
            parent.position
                + apply_linear(
                    parent.linear_affine(),
                    child.position.value_at(frame) - parent.anchor,
                )
        };
        if position_times.is_empty() {
            result.position = Animated::new(position_at(0.0));
        } else {
            let mut position = child.position.clone();
            position.base = position_at(0.0);
            for time in position_times {
                if position.set_key(time, position_at(time.0 as f64)) == KeyEdit::Added {
                    inherit_previous_easing(&mut position, time);
                }
            }
            result.position = position;
        }

        if self.linear_is_identity() {
            return result;
        }
        let start = {
            let parent = self.sample(0.0);
            let kid = child.sample(0.0);
            decompose_linear(
                parent.linear_affine() * kid.linear_affine(),
                kid.rotation_deg,
            )
        };
        if self.linear_is_static() {
            let parent = self.sample(0.0);
            if (parent.scale - DVec2::splat(100.0)).length_squared() < 1e-12 && parent.skew == 0.0 {
                result.rotation = mapped_animated(&child.rotation, |rotation| {
                    Angle(rotation.0 + parent.rotation_deg)
                });
                return result;
            }
            if parent.rotation_deg == 0.0
                && parent.skew == 0.0
                && (parent.scale.x - parent.scale.y).abs() < 1e-9
            {
                let factor = parent.scale.x / 100.0;
                result.scale = mapped_animated(&child.scale, |scale| *scale * factor);
                return result;
            }
        }

        let linear_times = {
            let mut times = self.linear_key_times();
            times.extend(child.linear_key_times());
            times
        };
        if linear_times.is_empty() {
            result.rotation = Animated::new(Angle(start.0));
            result.skew = Animated::new(start.1);
            result.scale = Animated::new(start.2);
            result.skew_axis = Animated::new(0.0);
            return result;
        }
        let mut rotation = child.rotation.clone();
        let mut skew = child.skew.clone();
        let mut scale = child.scale.clone();
        rotation.base = Angle(start.0);
        skew.base = start.1;
        scale.base = start.2;
        let mut reference = start.0;
        for time in linear_times {
            let parent = self.sample(time.0 as f64);
            let kid = child.sample(time.0 as f64);
            let (rotation_value, skew_value, scale_value) =
                decompose_linear(parent.linear_affine() * kid.linear_affine(), reference);
            reference = rotation_value;
            if rotation.set_key(time, Angle(rotation_value)) == KeyEdit::Added {
                inherit_previous_easing(&mut rotation, time);
            }
            if skew.set_key(time, skew_value) == KeyEdit::Added {
                inherit_previous_easing(&mut skew, time);
            }
            if scale.set_key(time, scale_value) == KeyEdit::Added {
                inherit_previous_easing(&mut scale, time);
            }
        }
        result.rotation = rotation;
        result.skew = skew;
        result.scale = scale;
        result.skew_axis = Animated::new(0.0);
        result
    }
}

fn key_frames<T>(prop: &Animated<T>) -> impl Iterator<Item = Frame> + '_ {
    prop.keyframes.iter().map(|key| key.frame)
}

/// Apply only the linear part of `m` to `v`.
fn apply_linear(m: Affine, v: DVec2) -> DVec2 {
    let c = m.as_coeffs();
    DVec2::new(c[0] * v.x + c[2] * v.y, c[1] * v.x + c[3] * v.y)
}

/// Split a linear affine back into (rotation, skew, scale) with skew axis 0:
/// `rotate(rotation) * skew_x(skew) * scale` reproduces `m` exactly.
fn decompose_linear(m: Affine, rotation_ref: f64) -> (f64, f64, DVec2) {
    let c = m.as_coeffs();
    let (m11, m12, m21, m22) = (c[0], c[2], c[1], c[3]);
    let mut rotation = if m11 * m11 + m21 * m21 > 1e-24 {
        m21.atan2(m11).to_degrees()
    } else {
        (-m12).atan2(m22).to_degrees()
    };
    while rotation - rotation_ref > 180.0 {
        rotation -= 360.0;
    }
    while rotation - rotation_ref < -180.0 {
        rotation += 360.0;
    }
    let (sin, cos) = rotation.to_radians().sin_cos();
    let u00 = cos * m11 + sin * m21;
    let u01 = cos * m12 + sin * m22;
    let u11 = -sin * m12 + cos * m22;
    let skew = u01.atan2(u11).to_degrees();
    (rotation, skew, DVec2::new(u00 * 100.0, u11 * 100.0))
}

fn mapped_animated<T: Tween>(prop: &Animated<T>, mut map: impl FnMut(&T) -> T) -> Animated<T> {
    let mut mapped = prop.clone();
    mapped.base = map(&prop.base);
    for key in &mut mapped.keyframes {
        let value = map(&key.value);
        key.value = value;
    }
    mapped
}

fn inherit_previous_easing<T: Tween>(prop: &mut Animated<T>, frame: Frame) {
    let Some(index) = prop.keyframes.iter().position(|key| key.frame == frame) else {
        return;
    };
    if index == 0 {
        return;
    }
    let previous = &prop.keyframes[index - 1];
    let (interpolation, ease_out, ease_in) =
        (previous.interpolation, previous.ease_out, previous.ease_in);
    prop.set_easing(frame, interpolation, ease_out, ease_in);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlayState {
    Stopped,
    Playing,
    Scrubbing,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoopMode {
    Once,
    Loop,
    PingPong,
}

#[derive(Clone, Copy)]
pub struct Playback {
    pub state: PlayState,
    pub head: f64,
    pub loop_mode: LoopMode,
    pub range: (Frame, Frame),
    /// +1.0 / -1.0 for ping-pong.
    pub dir: f64,
}

impl Playback {
    pub fn stopped(range: (Frame, Frame)) -> Self {
        Self {
            state: PlayState::Stopped,
            head: range.0.0 as f64,
            loop_mode: LoopMode::Loop,
            range,
            dir: 1.0,
        }
    }

    /// Returns true if the visual head moved (redraw without doc dirty).
    pub fn advance(&mut self, dt_secs: f64, rate: FrameRate) -> bool {
        if self.state != PlayState::Playing {
            return false;
        }
        if !dt_secs.is_finite() {
            return false;
        }
        let (s, e) = (self.range.0.0 as f64, self.range.1.0 as f64);
        if e <= s {
            return false;
        }
        let fps = rate.fps();
        if fps <= 0.0 || !fps.is_finite() {
            return false;
        }
        let dir = if self.loop_mode != LoopMode::Once && self.dir < 0.0 {
            -1.0
        } else {
            1.0
        };
        let delta = dir * dt_secs * fps;
        if !delta.is_finite() || !self.head.is_finite() {
            return false;
        }
        self.dir = dir;
        if self.loop_mode == LoopMode::PingPong {
            if delta == 0.0 {
                return true;
            }
            let span = e - s;
            let period = 2.0 * span;
            let phase = if dir > 0.0 {
                self.head - s
            } else {
                period - (self.head - s)
            }
            .rem_euclid(period);
            let unfolded = (phase + delta.rem_euclid(period)).rem_euclid(period);
            let cycle = (unfolded / span).floor();
            self.head = if cycle.rem_euclid(2.0) == 0.0 {
                s + unfolded - cycle * span
            } else {
                s + (cycle + 1.0) * span - unfolded
            };
            self.head = self.head.clamp(s, e);
            self.dir = if cycle.rem_euclid(2.0) == 0.0 {
                1.0
            } else {
                -1.0
            };
            return true;
        }
        let next = self.head + delta;
        if !next.is_finite() {
            return false;
        }
        self.head = next;
        match self.loop_mode {
            LoopMode::Once => {
                if self.head >= e {
                    self.head = e;
                    self.state = PlayState::Stopped;
                } else if self.head <= s {
                    self.head = s;
                    self.state = PlayState::Stopped;
                }
            }
            LoopMode::Loop => {
                self.head = s + (self.head - s).rem_euclid(e - s);
            }
            LoopMode::PingPong => {}
        }
        true
    }
}
