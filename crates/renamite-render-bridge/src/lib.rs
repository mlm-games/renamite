//! Tessellate `renamite_model::Scene` into reusable vector meshes.
//!
//! `SceneRenderer` owns the lyon tessellators and a mesh cache keyed by
//! geometry so sub-pixel-stable triangles are reused across frames under zoom.
//!
//! Tessellation is prepared once ([`SceneRenderer::prepare`]) and then
//! consumed by either the editor's Repose `DrawScope`
//! ([`SceneRenderer::paint_prepared`]) or a headless export `repose_core::Scene`
//! ([`SceneRenderer::append_repose_scene`]) - one `PreparedScene`, two sinks.

use kurbo::PathEl;
use lyon_path::{
    Path as LyonPath,
    geom::point,
    traits::{Build as _, PathBuilder as _},
};
use lyon_tessellation::{
    BuffersBuilder, FillOptions, FillTessellator, FillVertexConstructor, StrokeOptions,
    StrokeTessellator, StrokeVertexConstructor, VertexBuffers,
};
use renamite_behavior_common::ViewTransform;
use renamite_geometry::dash_bez_path;
use renamite_model::{
    BlendMode as ModelBlendMode, FillRule, GradientStops, PaintKind, Scene, SceneItem, ScenePaint,
};
use repose_canvas::{DrawCommand, DrawScope};
use repose_core::{
    BlendMode, ClipOp, ImageAlignment, ImageFilter, ImagePaintStyle, PaintDesc,
    Scene as ReposeScene, SceneNode, VectorMeshData, VectorVertex,
};
use rustc_hash::FxHashMap;
use slotmap::Key as _;
use std::collections::VecDeque;
use std::sync::Arc;

/// Attribute index the variable-width stroke passes to lyon.
const WIDTH_ATTRIBUTE: usize = 0;

/// World-unit tolerance for cutting a contour at its width breakpoints. The
/// screen tolerance cannot be known here: the split feeds tessellation, which
/// is re-cut per zoom and cached.
const WIDTH_CONTOUR_TOLERANCE: f64 = 0.25;

struct SolidVertexCtor {
    color: [f32; 4],
}

impl FillVertexConstructor<VectorVertex> for SolidVertexCtor {
    fn new_vertex(&mut self, vertex: lyon_tessellation::FillVertex) -> VectorVertex {
        let p = vertex.position();
        VectorVertex {
            pos: [p.x, p.y],
            color: self.color,
            uv: [0.0, 0.0],
        }
    }
}

impl StrokeVertexConstructor<VectorVertex> for SolidVertexCtor {
    fn new_vertex(&mut self, vertex: lyon_tessellation::StrokeVertex) -> VectorVertex {
        let p = vertex.position();
        VectorVertex {
            pos: [p.x, p.y],
            color: self.color,
            uv: [0.0, 0.0],
        }
    }
}

/// One prepared draw. `mesh` lives in world space. `transform` is the
/// world -> screen affine applied in the vertex shader.
pub enum PreparedDraw {
    Vector {
        mesh: Arc<VectorMeshData>,
        transform: [f32; 6],
        paint: PaintDesc,
        clips: Vec<u32>,
        blend: BlendMode,
    },

    Image {
        handle: repose_core::ImageHandle,
        rect: repose_core::Rect,
        transform: repose_core::Transform,
        tint: repose_core::Color,
        fit: repose_core::ImageFit,
        clips: Vec<u32>,
        /// Model blend, applied where the backend supports it. The canvas
        /// `DrawCommand::Image` / `SceneNode::Image` carry no blend field,
        /// so non-normal modes on images render as normal through these
        /// sinks until repose gains image blend support.
        blend: BlendMode,
    },
}

/// High-bit namespace prevents collisions with normal Repose UI allocations.
const RENAMITE_IMAGE_NAMESPACE: u64 = 0xA000_0000_0000_0000;

/// Stable Repose image handle for a model `AssetId`. High bits are reserved so
/// this never collides with handles allocated by the UI's `RenderContext`.
pub fn image_handle(asset: renamite_model::AssetId) -> u64 {
    RENAMITE_IMAGE_NAMESPACE | (asset.data().as_ffi() & 0x0FFF_FFFF_FFFF_FFFF)
}

/// One prepared clip mask. Vertices are already mapped to screen space
/// because Repose renders clip masks with an identity transform.
pub struct PreparedClip {
    pub mesh: Arc<VectorMeshData>,
}

/// Compose a placement affine with a draw's own transform. Both are
/// column-major: `x' = a[0]*x + a[2]*y + a[4]`, `y' = a[1]*x + a[3]*y + a[5]`.
pub fn compose(instance: [f64; 6], local: [f64; 6]) -> [f64; 6] {
    [
        instance[0] * local[0] + instance[2] * local[1],
        instance[1] * local[0] + instance[3] * local[1],
        instance[0] * local[2] + instance[2] * local[3],
        instance[1] * local[2] + instance[3] * local[3],
        instance[0] * local[4] + instance[2] * local[5] + instance[4],
        instance[1] * local[4] + instance[3] * local[5] + instance[5],
    ]
}

/// Lowest alpha a paint can produce, or 1.0 when the paint carries no colour
/// of its own (`Solid` takes it from the mesh vertices instead).
fn paint_min_alpha(paint: &PaintDesc) -> f32 {
    match paint {
        PaintDesc::Solid => 1.0,
        PaintDesc::Linear {
            start_color,
            end_color,
            ..
        }
        | PaintDesc::Radial {
            start_color,
            end_color,
            ..
        }
        | PaintDesc::Sweep {
            start_color,
            end_color,
            ..
        } => start_color.3.min(end_color.3) as f32 / 255.0,
        PaintDesc::LinearStops { stops, .. } | PaintDesc::RadialStops { stops, .. } => {
            stops.min_alpha()
        }
        _ => 1.0,
    }
}

impl PreparedScene {
    /// Whether this frame may be drawn instanced across many placements.
    ///
    /// Batching reorders emission - every placement's mesh 0 is drawn before
    /// any placement's mesh 1 - which is invisible for opaque content and
    /// changes compositing otherwise. So a frame qualifies only when every
    /// draw is an alpha-blended vector mesh that is fully opaque in both its
    /// vertex colours and its paint. An [`PreparedDraw::Image`] disqualifies
    /// the frame outright: images are placed individually and have no
    /// instanced form.
    pub fn is_batchable(&self) -> bool {
        !self.draws.is_empty()
            && self.draws.iter().all(|draw| match draw {
                PreparedDraw::Vector {
                    mesh, paint, blend, ..
                } => {
                    *blend == BlendMode::Alpha
                        && paint_min_alpha(paint) >= 0.9999
                        && mesh.vertices.iter().all(|vertex| vertex.color[3] >= 0.9999)
                }
                PreparedDraw::Image { .. } => false,
            })
    }
}

/// Tessellated frame: item draws plus the clip masks they reference.
pub struct PreparedScene {
    pub draws: Vec<PreparedDraw>,
    pub clips: Vec<PreparedClip>,
}

const MESH_CACHE_CAPACITY: usize = 512;
type MeshCacheKey = Vec<u8>;

pub struct SceneRenderer {
    cache: FxHashMap<MeshCacheKey, Arc<VectorMeshData>>,
    cache_lru: VecDeque<MeshCacheKey>,
    fill_tess: FillTessellator,
    stroke_tess: StrokeTessellator,
    image_hashes: FxHashMap<renamite_model::AssetId, u64>,
}

impl Default for SceneRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl SceneRenderer {
    pub fn new() -> Self {
        Self {
            cache: FxHashMap::default(),
            cache_lru: VecDeque::new(),
            fill_tess: FillTessellator::new(),
            stroke_tess: StrokeTessellator::new(),
            image_hashes: FxHashMap::default(),
        }
    }

    /// Upload or refresh the encoded bytes of every attached image asset, and
    /// evict handles whose assets were detached or garbage collected.
    pub fn sync_document_images(
        &mut self,
        document: &renamite_model::Document,
        render: &repose_core::RenderContext,
    ) {
        use std::hash::{Hash, Hasher};

        let mut live = std::collections::HashSet::new();

        for &id in &document.asset_order {
            let Some(image) = document.image_asset(id) else {
                continue;
            };

            live.insert(id);

            let mut hasher = rustc_hash::FxHasher::default();
            image.bytes.hash(&mut hasher);
            image.srgb.hash(&mut hasher);
            let hash = hasher.finish();

            if self.image_hashes.get(&id) == Some(&hash) {
                continue;
            }

            render.set_image_encoded(image_handle(id), image.bytes.clone(), image.srgb);
            self.image_hashes.insert(id, hash);
        }

        let stale: Vec<_> = self
            .image_hashes
            .keys()
            .copied()
            .filter(|id| !live.contains(id))
            .collect();

        for id in stale {
            render.remove_image(image_handle(id));
            self.image_hashes.remove(&id);
        }
    }

    /// Tessellate `scene` once under `view` into a reusable `PreparedScene`.
    pub fn prepare(&mut self, scene: &Scene, view: &ViewTransform) -> PreparedScene {
        let scale = if view.scale.is_finite() && view.scale > 1e-6 {
            view.scale
        } else {
            1.0
        };
        let offset = if view.offset.is_finite() {
            view.offset
        } else {
            glam::DVec2::ZERO
        };
        let safe_view = ViewTransform { scale, offset };
        let tol = quantized_tolerance((0.25 / scale) as f32);
        // world -> screen affine, column-major: x' = a[0]*x + a[2]*y + a[4],
        // y' = a[1]*x + a[3]*y + a[5]. Same layout as `transform_mesh` and
        // `compose_view_affine`; `affine_to_repose` reorders it to row-major
        // for `decompose_linear`.
        let t = [
            scale as f32,
            0.0,
            0.0,
            scale as f32,
            offset.x as f32,
            offset.y as f32,
        ];

        let mut clips = Vec::with_capacity(scene.clips.len());
        for clip in &scene.clips {
            let mesh = self
                .clip_mesh(&clip.path, clip.rule, tol)
                .map(|m| transform_mesh(&m, t))
                .unwrap_or_else(|| Arc::new(VectorMeshData::default()));
            clips.push(PreparedClip { mesh });
        }

        let mut draws = Vec::with_capacity(scene.items.len());
        for item in &scene.items {
            match &item.paint {
                ScenePaint::Image {
                    asset,
                    width,
                    height,
                    affine,
                    tint,
                } => {
                    draws.push(PreparedDraw::Image {
                        handle: image_handle(*asset),
                        rect: repose_core::Rect {
                            x: 0.0,
                            y: 0.0,
                            w: *width as f32,
                            h: *height as f32,
                        },
                        transform: Self::affine_to_repose(Self::compose_view_affine(
                            *affine, &safe_view,
                        )),
                        tint: Self::model_color_to_repose(*tint, item.opacity),
                        fit: repose_core::ImageFit::Contain,
                        clips: item.clips.clone(),
                        blend: map_blend(item.blend),
                    });
                }

                _ => {
                    if let Some(mesh) = self.mesh_for(item, tol) {
                        draws.push(PreparedDraw::Vector {
                            mesh,
                            transform: t,
                            paint: PaintDesc::Solid,
                            clips: item.clips.clone(),
                            blend: map_blend(item.blend),
                        });
                    }
                }
            }
        }

        PreparedScene { draws, clips }
    }

    /// Compose a model local→world affine with the view transform.
    fn compose_view_affine(model: [f64; 6], view: &ViewTransform) -> [f64; 6] {
        [
            model[0] * view.scale,
            model[1] * view.scale,
            model[2] * view.scale,
            model[3] * view.scale,
            model[4] * view.scale + view.offset.x,
            model[5] * view.scale + view.offset.y,
        ]
    }

    /// Convert a full affine to Repose's scale/rotate/shear/translate `Transform`.
    fn affine_to_repose(affine: [f64; 6]) -> repose_core::Transform {
        let m = [affine[0], affine[2], affine[1], affine[3]];
        let (scale_x, scale_y, rotate, shear_x, shear_y) =
            Self::decompose_linear(m).unwrap_or_else(|| Self::fallback_decompose_linear(m));

        repose_core::Transform {
            translate_x: affine[4] as f32,
            translate_y: affine[5] as f32,
            scale_x: scale_x as f32,
            scale_y: scale_y as f32,
            rotate: rotate as f32,
            shear_x: shear_x as f32,
            shear_y: shear_y as f32,
            rotation_x: 0.0,
            rotation_y: 0.0,
            camera_distance: 0.0,
            origin_x: 0.0,
            origin_y: 0.0,
            perspective: [0.0, 0.0, 1.0],
            ..Default::default()
        }
    }

    /// Split a row-major 2x2 `[m00, m01, m10, m11]` into
    /// `(scale_x, scale_y, rotate, shear_x, shear_y)` such that
    /// `M = R(rotate) * H(shear) * S(scale)`, or `None` when degenerate.
    fn decompose_linear(m: [f64; 4]) -> Option<(f64, f64, f64, f64, f64)> {
        let (mut a, mut b, c, d) = (m[0], m[1], m[2], m[3]);
        let mut angle_sign = 1.0;
        if a * d - b * c < 0.0 {
            a = -a;
            b = -b;
            angle_sign = -1.0;
        }
        let e = a * a + c * c;
        let f = a * b + c * d;
        let g = b * b + d * d;
        let det_p = (e * g - f * f).max(0.0);
        let s = (e + g + 2.0 * det_p.sqrt()).sqrt();
        if !s.is_finite() || s <= 1e-12 {
            return None;
        }
        let root_det = det_p.sqrt();
        let k00 = (e + root_det) / s;
        let k01 = f / s;
        let k10 = f / s;
        let k11 = (g + root_det) / s;
        let det_k = (k00 * k11 - k01 * k10).max(1e-24);
        let r00 = (a * k11 - b * k10) / det_k;
        let r10 = (c * k11 - d * k10) / det_k;
        let rotate = r10.atan2(r00);
        if k00.abs() < 1e-12 || k11.abs() < 1e-12 {
            return None;
        }
        if angle_sign < 0.0 {
            return Some((-k00, k11, -rotate, -(k01 / k11), -(k10 / k00)));
        }
        Some((k00, k11, rotate, k01 / k11, k10 / k00))
    }

    fn fallback_decompose_linear(m: [f64; 4]) -> (f64, f64, f64, f64, f64) {
        let [a, b, c, d] = m;
        if ![a, b, c, d].iter().all(|value| value.is_finite()) {
            return (1.0, 1.0, 0.0, 0.0, 0.0);
        }
        let first_length = (a * a + c * c).sqrt();
        if first_length > 1e-12 {
            let ux = a / first_length;
            let uy = c / first_length;
            let projected = ux * b + uy * d;
            let perpendicular = (-uy * b + ux * d).abs();
            if perpendicular > 1e-12 {
                return (
                    first_length,
                    perpendicular,
                    uy.atan2(ux),
                    projected / perpendicular,
                    0.0,
                );
            }
            return (first_length, 0.0, uy.atan2(ux), 0.0, 0.0);
        }
        let second_length = (b * b + d * d).sqrt();
        if second_length > 1e-12 {
            return (0.0, second_length, (-b).atan2(d), 0.0, 0.0);
        }
        (1.0, 1.0, 0.0, 0.0, 0.0)
    }

    fn model_color_to_repose(color: renamite_model::Color, opacity: f64) -> repose_core::Color {
        repose_core::Color(
            (color.r.clamp(0.0, 1.0) * 255.0).round() as u8,
            (color.g.clamp(0.0, 1.0) * 255.0).round() as u8,
            (color.b.clamp(0.0, 1.0) * 255.0).round() as u8,
            ((color.a * opacity).clamp(0.0, 1.0) * 255.0).round() as u8,
        )
    }

    /// Paint a prepared scene into a Repose `DrawScope` (editor canvas).
    /// Clips become real `PushVectorClip`/`PopVectorClip` nesting.
    pub fn paint_prepared(&self, prepared: &PreparedScene, scope: &mut DrawScope) {
        for draw in &prepared.draws {
            match draw {
                PreparedDraw::Vector {
                    mesh,
                    transform,
                    paint,
                    clips,
                    blend,
                } => {
                    let mut pushed_clips = 0usize;
                    for &ci in clips {
                        if let Some(clip) = prepared.clips.get(ci as usize) {
                            scope.commands.push(DrawCommand::PushVectorClip {
                                mesh: clip.mesh.clone(),
                                op: ClipOp::Intersect,
                            });
                            pushed_clips += 1;
                        }
                    }
                    scope.commands.push(DrawCommand::VectorMesh {
                        mesh: mesh.clone(),
                        transform: *transform,
                        paint: *paint,
                        clip: None,
                        blend: *blend,
                    });
                    for _ in 0..pushed_clips {
                        scope.commands.push(DrawCommand::PopVectorClip);
                    }
                }

                PreparedDraw::Image {
                    handle,
                    rect,
                    transform,
                    tint,
                    fit,
                    clips,
                    blend: _,
                } => {
                    let mut pushed_clips = 0usize;
                    for &ci in clips {
                        if let Some(clip) = prepared.clips.get(ci as usize) {
                            scope.commands.push(DrawCommand::PushVectorClip {
                                mesh: clip.mesh.clone(),
                                op: ClipOp::Intersect,
                            });
                            pushed_clips += 1;
                        }
                    }

                    scope.commands.push(DrawCommand::PushTransform {
                        transform: *transform,
                    });

                    scope.commands.push(DrawCommand::Image {
                        rect: *rect,
                        handle: *handle,
                        tint: *tint,
                        fit: *fit,
                        filter: ImageFilter::Linear,
                        source_rect: None,
                    });

                    scope.commands.push(DrawCommand::PopTransform);

                    for _ in 0..pushed_clips {
                        scope.commands.push(DrawCommand::PopVectorClip);
                    }
                }
            }
        }
    }

    /// Paint one prepared frame at N placements, collapsing each mesh into a
    /// single instanced draw. `instances` are the per-placement affines in
    /// this crate's column-major order; each is composed with the draw's own
    /// transform here, so callers never touch the local placement matrix.
    ///
    /// Equivalent to painting the frame once per instance - except that
    /// batching emits mesh 0 of every placement before mesh 1 of any, which
    /// only preserves compositing when the frame is fully opaque. The caller
    /// must therefore check [`PreparedScene::is_batchable`] and use the
    /// per-instance path when it is false; that path owns image placement,
    /// which this one does not do.
    pub fn paint_prepared_instanced(
        &self,
        prepared: &PreparedScene,
        instances: &[[f64; 6]],
        scope: &mut DrawScope,
    ) {
        if instances.is_empty() {
            return;
        }
        debug_assert!(
            prepared.is_batchable(),
            "paint_prepared_instanced requires a batchable frame"
        );
        for draw in &prepared.draws {
            let PreparedDraw::Vector {
                mesh,
                transform,
                paint,
                clips,
                blend,
            } = draw
            else {
                continue;
            };
            let transforms: Vec<[f32; 6]> = instances
                .iter()
                .map(|instance| compose(*instance, transform.map(f64::from)))
                .map(|value| value.map(|component| component as f32))
                .collect();
            let mut pushed_clips = 0usize;
            for &ci in clips {
                if let Some(clip) = prepared.clips.get(ci as usize) {
                    scope.commands.push(DrawCommand::PushVectorClip {
                        mesh: clip.mesh.clone(),
                        op: ClipOp::Intersect,
                    });
                    pushed_clips += 1;
                }
            }
            scope.commands.push(DrawCommand::VectorMeshInstanced {
                mesh: mesh.clone(),
                transforms,
                paint: *paint,
                blend: *blend,
            });
            for _ in 0..pushed_clips {
                scope.commands.push(DrawCommand::PopVectorClip);
            }
        }
    }

    /// [`append_repose_scene`](Self::append_repose_scene) for a frame placed
    /// N times: one instanced node per mesh instead of N nodes. Same
    /// `is_batchable` requirement as
    /// [`paint_prepared_instanced`](Self::paint_prepared_instanced), which
    /// documents why batching is order-sensitive.
    pub fn append_repose_scene_instanced(
        &self,
        prepared: &PreparedScene,
        instances: &[[f64; 6]],
        out: &mut ReposeScene,
    ) {
        debug_assert!(
            prepared.is_batchable(),
            "append_repose_scene_instanced requires a batchable frame"
        );
        if instances.is_empty() {
            return;
        }
        for draw in &prepared.draws {
            let PreparedDraw::Vector {
                mesh,
                transform,
                paint,
                clips,
                blend,
            } = draw
            else {
                continue;
            };
            let transforms: Vec<[f32; 6]> = instances
                .iter()
                .map(|instance| compose(*instance, transform.map(f64::from)))
                .map(|value| value.map(|component| component as f32))
                .collect();
            let mut pushed_clips = 0usize;
            for &ci in clips {
                if let Some(clip) = prepared.clips.get(ci as usize) {
                    out.nodes.push(SceneNode::PushVectorClip {
                        mesh: clip.mesh.clone(),
                        op: ClipOp::Intersect,
                    });
                    pushed_clips += 1;
                }
            }
            out.nodes.push(SceneNode::VectorMeshInstanced {
                mesh: mesh.clone(),
                transforms,
                paint: *paint,
                blend: *blend,
            });
            for _ in 0..pushed_clips {
                out.nodes.push(SceneNode::PopVectorClip);
            }
        }
    }

    /// Append a prepared scene to a headless `repose_core::Scene` (export).
    pub fn append_repose_scene(&self, prepared: &PreparedScene, out: &mut ReposeScene) {
        for draw in &prepared.draws {
            match draw {
                PreparedDraw::Vector {
                    mesh,
                    transform,
                    paint,
                    clips,
                    blend,
                } => {
                    let mut pushed_clips = 0usize;
                    for &ci in clips {
                        if let Some(clip) = prepared.clips.get(ci as usize) {
                            out.nodes.push(SceneNode::PushVectorClip {
                                mesh: clip.mesh.clone(),
                                op: ClipOp::Intersect,
                            });
                            pushed_clips += 1;
                        }
                    }
                    out.nodes.push(SceneNode::VectorMesh {
                        mesh: mesh.clone(),
                        transform: *transform,
                        paint: *paint,
                        clip: None,
                        blend: *blend,
                    });
                    for _ in 0..pushed_clips {
                        out.nodes.push(SceneNode::PopVectorClip);
                    }
                }

                PreparedDraw::Image {
                    handle,
                    rect,
                    transform,
                    tint,
                    fit,
                    clips,
                    blend: _,
                } => {
                    let mut pushed_clips = 0usize;
                    for &ci in clips {
                        if let Some(clip) = prepared.clips.get(ci as usize) {
                            out.nodes.push(SceneNode::PushVectorClip {
                                mesh: clip.mesh.clone(),
                                op: ClipOp::Intersect,
                            });
                            pushed_clips += 1;
                        }
                    }

                    out.nodes.push(SceneNode::PushTransform {
                        transform: *transform,
                    });

                    out.nodes.push(SceneNode::Image {
                        rect: *rect,
                        handle: *handle,
                        tint: *tint,
                        style: ImagePaintStyle {
                            fit: *fit,
                            filter: ImageFilter::Linear,
                            source_rect: None,
                            alignment: ImageAlignment::Center,
                            ..Default::default()
                        },
                    });

                    out.nodes.push(SceneNode::PopTransform);

                    for _ in 0..pushed_clips {
                        out.nodes.push(SceneNode::PopVectorClip);
                    }
                }
            }
        }
    }

    /// Convenience wrapper: prepare + paint in one step.
    pub fn paint(&mut self, scene: &Scene, view: &ViewTransform, scope: &mut DrawScope) {
        let prepared = self.prepare(scene, view);
        self.paint_prepared(&prepared, scope);
    }

    /// Checkerboard backplate + border behind `artboard` (editor chrome).
    /// Reads as transparency upstream of the rig paint; uses the active
    /// theme so it follows light/dark. Shared by the editor viewport and
    /// the player embed so both paint the same chrome.
    pub fn paint_artboard_chrome(
        scope: &mut DrawScope,
        artboard: glam::DVec2,
        view: &ViewTransform,
    ) {
        use repose_core::geometry::Rect;
        use repose_core::{Color, Px, theme};

        let th = theme();
        let origin = view.world_to_screen(glam::DVec2::ZERO);
        let width = artboard.x * view.scale;
        let height = artboard.y * view.scale;

        scope.draw_rect(
            Rect {
                x: origin.x as f32 - 4.0,
                y: origin.y as f32 - 4.0,
                w: width as f32 + 8.0,
                h: height as f32 + 8.0,
            },
            Color(0, 0, 0, 48),
            Px(3.0),
        );

        let tile_world = 32.0;
        let cols = (artboard.x / tile_world).ceil() as usize;
        let rows = (artboard.y / tile_world).ceil() as usize;
        for y in 0..rows {
            for x in 0..cols {
                let p = view.world_to_screen(glam::DVec2::new(
                    x as f64 * tile_world,
                    y as f64 * tile_world,
                ));
                let color = if (x + y) % 2 == 0 {
                    th.surface
                } else {
                    th.surface_container_high
                };
                scope.draw_rect(
                    Rect {
                        x: p.x as f32,
                        y: p.y as f32,
                        w: (tile_world * view.scale).ceil() as f32,
                        h: (tile_world * view.scale).ceil() as f32,
                    },
                    color,
                    Px(0.0),
                );
            }
        }

        let border = th.outline_variant;
        let (x, y, w, h) = (
            origin.x as f32,
            origin.y as f32,
            width as f32,
            height as f32,
        );
        scope.draw_rect(Rect { x, y, w, h: 1.0 }, border, Px(0.0));
        scope.draw_rect(
            Rect {
                x,
                y: y + h - 1.0,
                w,
                h: 1.0,
            },
            border,
            Px(0.0),
        );
        scope.draw_rect(Rect { x, y, w: 1.0, h }, border, Px(0.0));
        scope.draw_rect(
            Rect {
                x: x + w - 1.0,
                y,
                w: 1.0,
                h,
            },
            border,
            Px(0.0),
        );
    }

    fn cache_get(&mut self, key: &MeshCacheKey) -> Option<Arc<VectorMeshData>> {
        let mesh = self.cache.get(key).cloned()?;
        self.cache_lru.retain(|entry| entry != key);
        self.cache_lru.push_back(key.clone());
        Some(mesh)
    }

    fn cache_insert(&mut self, key: MeshCacheKey, mesh: Arc<VectorMeshData>) {
        self.cache.insert(key.clone(), mesh);
        self.cache_lru.retain(|entry| entry != &key);
        self.cache_lru.push_back(key);
        while self.cache_lru.len() > MESH_CACHE_CAPACITY {
            if let Some(oldest) = self.cache_lru.pop_front()
                && !self.cache_lru.contains(&oldest)
            {
                self.cache.remove(&oldest);
            }
        }
    }

    fn mesh_for(&mut self, item: &SceneItem, tol: f32) -> Option<Arc<VectorMeshData>> {
        let key = mesh_key(item, tol);
        if let Some(m) = self.cache_get(&key) {
            return Some(m);
        }

        // Convert a dashed stroke into visible open subpaths before Lyon
        // tessellation. Invalid/disabled patterns fall back to the solid path.
        let dashed_path = match &item.kind {
            PaintKind::Stroke(stroke) => stroke
                .dash
                .as_ref()
                .and_then(|dash| dash_bez_path(&item.path, &dash.dashes, dash.offset)),
            PaintKind::Fill(_) => None,
        };

        let source_path = dashed_path.as_ref().unwrap_or(&item.path);
        let lyon_path = bez_to_lyon(source_path);

        // A width profile needs the contour split at its breakpoints, so it
        // takes a path of its own; when it cannot be built the flat-width
        // tessellator draws the same stroke at constant width instead.
        let profiled = match &item.kind {
            PaintKind::Stroke(stroke) if stroke.profile.is_some() => {
                self.variable_width_mesh(source_path, stroke, tol)
            }
            _ => None,
        };

        let mesh = match (&item.paint, &item.kind) {
            (ScenePaint::RadialGradient { center, end, stops }, PaintKind::Fill(_)) => {
                match radial_fan_mesh(source_path, *center, *end, stops, item.opacity, tol) {
                    Some(m) => Arc::new(m),
                    None => {
                        let m = self.tessellate(&lyon_path, &item.kind, [1.0; 4], tol)?;
                        colorize_mesh(m, &item.paint, item.opacity)
                    }
                }
            }
            (ScenePaint::LinearGradient { start, end, stops }, PaintKind::Fill(_)) => {
                match linear_strip_mesh(source_path, *start, *end, stops, item.opacity, tol) {
                    Some(m) => Arc::new(m),
                    None => {
                        let m = self.tessellate(&lyon_path, &item.kind, [1.0; 4], tol)?;
                        colorize_mesh(m, &item.paint, item.opacity)
                    }
                }
            }
            _ => match profiled {
                Some(m) => colorize_mesh(m, &item.paint, item.opacity),
                None => {
                    let m = self.tessellate(&lyon_path, &item.kind, [1.0; 4], tol)?;
                    colorize_mesh(m, &item.paint, item.opacity)
                }
            },
        };
        self.cache_insert(key, mesh.clone());
        Some(mesh)
    }

    fn clip_mesh(
        &mut self,
        path: &kurbo::BezPath,
        rule: FillRule,
        tol: f32,
    ) -> Option<Arc<VectorMeshData>> {
        let key = clip_key(path, rule, tol);
        if let Some(m) = self.cache_get(&key) {
            return Some(m);
        }
        let path = bez_to_lyon(path);
        let mesh = self.tessellate(&path, &PaintKind::Fill(rule), [1.0; 4], tol)?;
        let mesh = Arc::new(mesh);
        self.cache_insert(key, mesh.clone());
        Some(mesh)
    }

    /// Stroke with a width profile: the contour is cut at the profile's
    /// breakpoints and lyon's per-vertex width attribute carries the rest, so
    /// joins and caps behave exactly as a flat stroke's do.
    ///
    /// `None` when the profile cannot describe the path (no length, nothing
    /// drawable), so the caller falls back to the flat-width tessellator.
    fn variable_width_mesh(
        &mut self,
        path: &kurbo::BezPath,
        stroke: &renamite_model::StrokeSample,
        tol: f32,
    ) -> Option<VectorMeshData> {
        let profile = stroke.profile.as_ref()?;
        if !stroke.width.is_finite() || stroke.width <= 0.0 {
            return None;
        }
        let curve = renamite_geometry::width_curve(&profile.curve)?;
        if curve.is_flat() {
            return None;
        }
        let contours = renamite_geometry::width_contours(path, &curve, WIDTH_CONTOUR_TOLERANCE);
        if contours.is_empty() {
            return None;
        }

        let mut buffers: VertexBuffers<VectorVertex, u32> = VertexBuffers::new();
        let ctor = SolidVertexCtor { color: [1.0; 4] };
        let mut b = BuffersBuilder::new(&mut buffers, ctor);
        let opts = StrokeOptions::tolerance(tol)
            .with_line_width(stroke.width as f32)
            .with_start_cap(map_cap(stroke.cap))
            .with_end_cap(map_cap(stroke.cap))
            .with_line_join(map_join(stroke.join))
            .with_miter_limit(stroke.miter_limit.max(1.0) as f32)
            .with_variable_line_width(WIDTH_ATTRIBUTE);
        let mut builder = self.stroke_tess.builder_with_attributes(1, &opts, &mut b);

        for contour in &contours {
            let (start_pos, start_scale) = contour.ends.first()?;
            builder.begin(
                point(start_pos.x as f32, start_pos.y as f32),
                &[*start_scale as f32],
            );
            for (index, segment) in contour.segments.iter().enumerate() {
                let (to, scale) = contour.ends.get(index + 1).copied()?;
                let to = point(to.x as f32, to.y as f32);
                match *segment {
                    renamite_geometry::WidthSegment::Line => {
                        builder.line_to(to, &[scale as f32]);
                    }
                    renamite_geometry::WidthSegment::Quad(c) => {
                        builder.quadratic_bezier_to(
                            point(c.x as f32, c.y as f32),
                            to,
                            &[scale as f32],
                        );
                    }
                    renamite_geometry::WidthSegment::Cubic(c1, c2) => {
                        builder.cubic_bezier_to(
                            point(c1.x as f32, c1.y as f32),
                            point(c2.x as f32, c2.y as f32),
                            to,
                            &[scale as f32],
                        );
                    }
                }
            }
            builder.end(contour.closed);
        }

        if builder.build().is_err() || buffers.indices.is_empty() {
            return None;
        }
        Some(VectorMeshData {
            vertices: buffers.vertices.into(),
            indices: buffers.indices.into(),
        })
    }

    fn tessellate(
        &mut self,
        path: &LyonPath,
        kind: &PaintKind,
        rgba: [f32; 4],
        tol: f32,
    ) -> Option<VectorMeshData> {
        let mut buffers: VertexBuffers<VectorVertex, u32> = VertexBuffers::new();
        let ctor = SolidVertexCtor { color: rgba };

        match kind {
            PaintKind::Fill(rule) => {
                let fr = match rule {
                    FillRule::NonZero => lyon_tessellation::FillRule::NonZero,
                    FillRule::EvenOdd => lyon_tessellation::FillRule::EvenOdd,
                };
                let opts = FillOptions::tolerance(tol).with_fill_rule(fr);
                let mut b = BuffersBuilder::new(&mut buffers, ctor);
                self.fill_tess.tessellate_path(path, &opts, &mut b).ok()?;
            }
            PaintKind::Stroke(s) => {
                let opts = StrokeOptions::tolerance(tol)
                    .with_line_width(s.width as f32)
                    .with_line_cap(map_cap(s.cap))
                    .with_line_join(map_join(s.join))
                    .with_miter_limit(s.miter_limit.max(1.0) as f32);
                let mut b = BuffersBuilder::new(&mut buffers, ctor);
                self.stroke_tess.tessellate_path(path, &opts, &mut b).ok()?;
            }
        }

        if buffers.indices.is_empty() {
            return None;
        }
        Some(VectorMeshData {
            vertices: buffers.vertices.into(),
            indices: buffers.indices.into(),
        })
    }
}

fn linear_vertex_color(r: f64, g: f64, b: f64, a: f64) -> [f32; 4] {
    let c = repose_core::Color(
        (r.clamp(0.0, 1.0) * 255.0).round() as u8,
        (g.clamp(0.0, 1.0) * 255.0).round() as u8,
        (b.clamp(0.0, 1.0) * 255.0).round() as u8,
        (a.clamp(0.0, 1.0) * 255.0).round() as u8,
    );
    c.to_linear()
}

fn colorize_mesh(mesh: VectorMeshData, paint: &ScenePaint, opacity: f64) -> Arc<VectorMeshData> {
    if let ScenePaint::Solid(c) = paint {
        let rgba = linear_vertex_color(c.r, c.g, c.b, c.a * opacity);
        let vertices: Arc<[VectorVertex]> = mesh
            .vertices
            .iter()
            .map(|v| VectorVertex { color: rgba, ..*v })
            .collect();
        return Arc::new(VectorMeshData {
            vertices,
            indices: mesh.indices,
        });
    }

    let vertices: Arc<[VectorVertex]> = mesh
        .vertices
        .iter()
        .map(|v| {
            let p = glam::DVec2::new(v.pos[0] as f64, v.pos[1] as f64);
            let c = paint.color_at(p);
            VectorVertex {
                pos: v.pos,
                color: linear_vertex_color(c.r, c.g, c.b, c.a * opacity),
                uv: v.uv,
            }
        })
        .collect();

    Arc::new(VectorMeshData {
        vertices,
        indices: mesh.indices,
    })
}

/// A path flattened into its closed contours.
fn flatten_contours(path: &kurbo::BezPath, tol: f32) -> Vec<Vec<[f32; 2]>> {
    let mut contours: Vec<Vec<[f32; 2]>> = Vec::new();
    let mut cur: Vec<[f32; 2]> = Vec::new();
    kurbo::flatten(path.elements().iter().copied(), tol as f64, |el| match el {
        kurbo::PathEl::MoveTo(p) => {
            if !cur.is_empty() {
                contours.push(std::mem::take(&mut cur));
            }
            cur.push([p.x as f32, p.y as f32]);
        }
        kurbo::PathEl::LineTo(p) => cur.push([p.x as f32, p.y as f32]),
        kurbo::PathEl::ClosePath if !cur.is_empty() => {
            contours.push(std::mem::take(&mut cur));
        }
        _ => {}
    });
    if !cur.is_empty() {
        contours.push(cur);
    }
    contours
}

/// Sutherland-Hodgman clip of a convex polygon down to `dot(p, d) <= bound`.
fn clip_below(outline: &[glam::DVec2], d: glam::DVec2, bound: f64) -> Vec<glam::DVec2> {
    let mut out: Vec<glam::DVec2> = Vec::with_capacity(outline.len() + 2);
    for i in 0..outline.len() {
        let a = outline[i];
        let b = outline[(i + 1) % outline.len()];
        let da = a.dot(d) - bound;
        let db = b.dot(d) - bound;
        if da <= 0.0 {
            out.push(a);
        }
        if (da < 0.0 && db > 0.0) || (da > 0.0 && db < 0.0) {
            out.push(a + (b - a) * (da / (da - db)));
        }
    }
    out
}

/// Linear gradient over a convex path, banded along the gradient axis.
///
/// A flat fill only colours its tessellation vertices, so across a large
/// shape a ramp collapses to a Gouraud blend of its corner colours and every
/// interior stop is never sampled. Slicing the outline at each stop offset
/// puts real geometry on every stop, the way `radial_fan_mesh` rings a radial
/// ramp. Returns `None` for anything it cannot represent, so the caller keeps
/// the flat tessellation.
fn linear_strip_mesh(
    path: &kurbo::BezPath,
    start: glam::DVec2,
    end: glam::DVec2,
    stops: &GradientStops,
    opacity: f64,
    tol: f32,
) -> Option<VectorMeshData> {
    let mut contours = flatten_contours(path, tol);
    if contours.len() != 1 {
        return None;
    }
    let contour = contours.pop().unwrap();
    if contour.len() < 3 || !is_convex(&contour) {
        return None;
    }
    let d = end - start;
    let len2 = d.length_squared();
    if !len2.is_finite() || len2 <= 1e-12 {
        return None;
    }

    let poly: Vec<glam::DVec2> = contour
        .iter()
        .map(|o| glam::DVec2::new(o[0] as f64, o[1] as f64))
        .collect();
    let base = start.dot(d);
    let proj = |p: glam::DVec2| ((p.dot(d) - base) / len2).clamp(0.0, 1.0);

    let mut cuts: Vec<f64> = poly.iter().map(|p| proj(*p)).collect();
    cuts.extend(stops.0.iter().map(|s| s.offset.clamp(0.0, 1.0)));
    cuts.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-9);

    let mut vertices: Vec<VectorVertex> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    for pair in cuts.windows(2) {
        let (t0, t1) = (pair[0], pair[1]);
        let band = clip_below(&poly, d, base + t1 * len2);
        let band = clip_below(&band, -d, -(base + t0 * len2));
        if band.len() < 3 {
            continue;
        }
        let first = vertices.len() as u32;
        for p in &band {
            let c = stops.sample(proj(*p));
            vertices.push(VectorVertex {
                pos: [p.x as f32, p.y as f32],
                color: linear_vertex_color(c.r, c.g, c.b, c.a * opacity),
                uv: [0.0, 0.0],
            });
        }
        for i in 1..band.len() - 1 {
            indices.extend_from_slice(&[first, first + i as u32, first + i as u32 + 1]);
        }
    }
    (vertices.len() >= 3).then(|| VectorMeshData {
        vertices: vertices.into(),
        indices: indices.into(),
    })
}

fn radial_fan_mesh(
    path: &kurbo::BezPath,
    center: glam::DVec2,
    end: glam::DVec2,
    stops: &GradientStops,
    opacity: f64,
    tol: f32,
) -> Option<VectorMeshData> {
    let mut contours: Vec<Vec<[f32; 2]>> = Vec::new();
    let mut cur: Vec<[f32; 2]> = Vec::new();
    kurbo::flatten(path.elements().iter().copied(), tol as f64, |el| match el {
        kurbo::PathEl::MoveTo(p) => {
            if !cur.is_empty() {
                contours.push(std::mem::take(&mut cur));
            }
            cur.push([p.x as f32, p.y as f32]);
        }
        kurbo::PathEl::LineTo(p) => {
            cur.push([p.x as f32, p.y as f32]);
        }
        kurbo::PathEl::ClosePath if !cur.is_empty() => {
            contours.push(std::mem::take(&mut cur));
        }
        _ => {}
    });
    if !cur.is_empty() {
        contours.push(cur);
    }
    if contours.len() != 1 {
        return None;
    }
    let outline = &contours[0];
    if outline.len() < 3 || !point_in_polygon(center, outline) {
        return None;
    }
    if !is_convex(outline) {
        return None;
    }

    let n = outline.len();
    let mut offsets: Vec<f64> = stops.0.iter().map(|s| s.offset.clamp(0.0, 1.0)).collect();
    offsets.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    offsets.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    if offsets.is_empty() {
        return None;
    }
    let max_spoke = outline
        .iter()
        .map(|o| (glam::DVec2::new(o[0] as f64, o[1] as f64) - center).length())
        .fold(0.0f64, f64::max)
        .max(1e-12);
    let grad_radius = (end - center).length().max(1e-12);
    let span = (max_spoke / grad_radius).max(1e-6);

    let push_center = |vertices: &mut Vec<VectorVertex>| {
        let c = stops.sample(0.0);
        vertices.push(VectorVertex {
            pos: [center.x as f32, center.y as f32],
            color: linear_vertex_color(c.r, c.g, c.b, c.a * opacity),
            uv: [0.0, 0.0],
        });
    };

    let ring_point = |t: f64, i: usize| -> glam::DVec2 {
        let o = outline[i % n];
        let p = glam::DVec2::new(o[0] as f64, o[1] as f64);
        center + (p - center) * t
    };
    let ring_color = |t: f64| -> [f32; 4] {
        let c = stops.sample((t * span).clamp(0.0, 1.0));
        linear_vertex_color(c.r, c.g, c.b, c.a * opacity)
    };

    let first = offsets[0];
    let mut vertices: Vec<VectorVertex> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let mut bounds: Vec<f64> = offsets.clone();
    if bounds.last().copied().unwrap_or(1.0) < 1.0 - 1e-9 {
        bounds.push(1.0);
    }
    if first <= 1e-9 {
        push_center(&mut vertices);
        let mut prev: Vec<u32> = Vec::with_capacity(n);
        let t1 = bounds.get(1).copied().unwrap_or(1.0);
        for i in 0..n {
            let p = ring_point(t1, i);
            vertices.push(VectorVertex {
                pos: [p.x as f32, p.y as f32],
                color: ring_color(t1),
                uv: [0.0, 0.0],
            });
            prev.push((i as u32) + 1);
        }
        for i in 0..n {
            indices.extend_from_slice(&[0, prev[i], prev[(i + 1) % n]]);
        }
        if bounds.len() == 1 {
            return Some(VectorMeshData {
                vertices: vertices.into(),
                indices: indices.into(),
            });
        }
        for &t in &bounds[2..] {
            let base = vertices.len() as u32;
            for i in 0..n {
                let p = ring_point(t, i);
                vertices.push(VectorVertex {
                    pos: [p.x as f32, p.y as f32],
                    color: ring_color(t),
                    uv: [0.0, 0.0],
                });
            }
            for i in 0..n {
                let a0 = prev[i];
                let a1 = prev[(i + 1) % n];
                let b0 = base + i as u32;
                let b1 = base + ((i + 1) % n) as u32;
                indices.extend_from_slice(&[a0, b0, b1, a0, b1, a1]);
            }
            prev = (base..base + n as u32).collect();
        }
        let base = vertices.len() as u32;
        let edge = ring_color(1.0);
        for (i, pt) in outline.iter().enumerate() {
            vertices.push(VectorVertex {
                pos: *pt,
                color: edge,
                uv: [0.0, 0.0],
            });
            let _ = i;
        }
        for i in 0..n {
            let a0 = prev[i];
            let a1 = prev[(i + 1) % n];
            let b0 = base + i as u32;
            let b1 = base + ((i + 1) % n) as u32;
            indices.extend_from_slice(&[a0, b0, b1, a0, b1, a1]);
        }
        return Some(VectorMeshData {
            vertices: vertices.into(),
            indices: indices.into(),
        });
    }

    push_center(&mut vertices);
    let mut prev: Vec<u32> = vec![0u32];
    let mut prev_is_point = true;
    for &t in &bounds {
        let base = vertices.len() as u32;
        for i in 0..n {
            let p = ring_point(t, i);
            vertices.push(VectorVertex {
                pos: [p.x as f32, p.y as f32],
                color: ring_color(t),
                uv: [0.0, 0.0],
            });
        }
        if prev_is_point {
            for i in 0..n {
                indices.extend_from_slice(&[0, base + i as u32, base + ((i + 1) % n) as u32]);
            }
        } else {
            for i in 0..n {
                let a0 = prev[i];
                let a1 = prev[(i + 1) % n];
                let b0 = base + i as u32;
                let b1 = base + ((i + 1) % n) as u32;
                indices.extend_from_slice(&[a0, b0, b1, a0, b1, a1]);
            }
        }
        prev = (base..base + n as u32).collect();
        prev_is_point = false;
    }
    let base = vertices.len() as u32;
    let edge = ring_color(1.0);
    for pt in outline.iter() {
        vertices.push(VectorVertex {
            pos: *pt,
            color: edge,
            uv: [0.0, 0.0],
        });
    }
    for i in 0..n {
        let a0 = prev[i];
        let a1 = prev[(i + 1) % n];
        let b0 = base + i as u32;
        let b1 = base + ((i + 1) % n) as u32;
        indices.extend_from_slice(&[a0, b0, b1, a0, b1, a1]);
    }

    Some(VectorMeshData {
        vertices: vertices.into(),
        indices: indices.into(),
    })
}

/// Ray-casting point-in-polygon test over an x-y ring of outline points.
fn is_convex(outline: &[[f32; 2]]) -> bool {
    let n = outline.len();
    if n < 3 {
        return false;
    }
    let mut sign = 0.0f64;
    for i in 0..n {
        let a = outline[i];
        let b = outline[(i + 1) % n];
        let c = outline[(i + 2) % n];
        let cross = ((b[0] - a[0]) as f64) * ((c[1] - b[1]) as f64)
            - ((b[1] - a[1]) as f64) * ((c[0] - b[0]) as f64);
        if cross.abs() < 1e-9 {
            continue;
        }
        if sign == 0.0 {
            sign = cross;
        } else if sign * cross < 0.0 {
            return false;
        }
    }
    true
}

fn point_in_polygon(p: glam::DVec2, outline: &[[f32; 2]]) -> bool {
    let n = outline.len();
    let (mut j, mut i) = (n - 1, 0usize);
    let mut inside = false;
    while i < n {
        let xi = outline[i][0] as f64;
        let yi = outline[i][1] as f64;
        let xj = outline[j][0] as f64;
        let yj = outline[j][1] as f64;
        if ((yi > p.y) != (yj > p.y)) && (p.x < (xj - xi) * (p.y - yi) / (yj - yi) + xi) {
            inside = !inside;
        }
        j = i;
        i += 1;
    }
    inside
}

/// Apply a 2x3 affine to every vertex of `mesh`.
fn transform_mesh(mesh: &VectorMeshData, a: [f32; 6]) -> Arc<VectorMeshData> {
    let vertices: Arc<[VectorVertex]> = mesh
        .vertices
        .iter()
        .map(|v| VectorVertex {
            pos: [
                a[0] * v.pos[0] + a[2] * v.pos[1] + a[4],
                a[1] * v.pos[0] + a[3] * v.pos[1] + a[5],
            ],
            color: v.color,
            uv: v.uv,
        })
        .collect();
    Arc::new(VectorMeshData {
        vertices,
        indices: mesh.indices.clone(),
    })
}

fn map_blend(b: ModelBlendMode) -> BlendMode {
    match b {
        ModelBlendMode::Normal => BlendMode::Alpha,
        ModelBlendMode::Multiply => BlendMode::Multiply,
        ModelBlendMode::Screen => BlendMode::Screen,
        ModelBlendMode::Overlay => BlendMode::Overlay,
        ModelBlendMode::Darken => BlendMode::Darken,
        ModelBlendMode::Lighten => BlendMode::Lighten,
        ModelBlendMode::ColorDodge => BlendMode::ColorDodge,
        ModelBlendMode::ColorBurn => BlendMode::ColorBurn,
        ModelBlendMode::HardLight => BlendMode::HardLight,
        ModelBlendMode::SoftLight => BlendMode::SoftLight,
        ModelBlendMode::Difference => BlendMode::Difference,
        ModelBlendMode::Exclusion => BlendMode::Exclusion,
        ModelBlendMode::Hue => BlendMode::Hue,
        ModelBlendMode::Saturation => BlendMode::Saturation,
        ModelBlendMode::Color => BlendMode::Color,
        ModelBlendMode::Luminosity => BlendMode::Luminosity,
    }
}

fn bez_to_lyon(path: &kurbo::BezPath) -> LyonPath {
    let mut b = LyonPath::builder();
    let mut started = false;
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                if started {
                    b.end(false);
                }
                b.begin(point(p.x as f32, p.y as f32));
                started = true;
            }
            PathEl::LineTo(p) => {
                b.line_to(point(p.x as f32, p.y as f32));
            }
            PathEl::QuadTo(c, p) => {
                b.quadratic_bezier_to(point(c.x as f32, c.y as f32), point(p.x as f32, p.y as f32));
            }
            PathEl::CurveTo(c1, c2, p) => {
                b.cubic_bezier_to(
                    point(c1.x as f32, c1.y as f32),
                    point(c2.x as f32, c2.y as f32),
                    point(p.x as f32, p.y as f32),
                );
            }
            PathEl::ClosePath => {
                b.close();
                started = false;
            }
        }
    }
    if started {
        b.end(false);
    }
    b.build()
}

fn map_cap(c: renamite_model::StrokeCap) -> lyon_tessellation::LineCap {
    match c {
        renamite_model::StrokeCap::Butt => lyon_tessellation::LineCap::Butt,
        renamite_model::StrokeCap::Round => lyon_tessellation::LineCap::Round,
        renamite_model::StrokeCap::Square => lyon_tessellation::LineCap::Square,
    }
}

fn map_join(j: renamite_model::StrokeJoin) -> lyon_tessellation::LineJoin {
    match j {
        renamite_model::StrokeJoin::Miter => lyon_tessellation::LineJoin::Miter,
        renamite_model::StrokeJoin::Round => lyon_tessellation::LineJoin::Round,
        renamite_model::StrokeJoin::Bevel => lyon_tessellation::LineJoin::Bevel,
    }
}

fn quantized_tolerance(tolerance: f32) -> f32 {
    if !tolerance.is_finite() || tolerance <= 0.0 {
        return 0.25;
    }
    let scaled = tolerance * 1024.0;
    if !scaled.is_finite() {
        return 64.0;
    }
    let quantized = (scaled.round() / 1024.0).clamp(f32::MIN_POSITIVE, 64.0);
    if quantized > 0.0 {
        quantized
    } else {
        f32::MIN_POSITIVE
    }
}

fn push_u64(key: &mut MeshCacheKey, value: u64) {
    key.extend_from_slice(&value.to_le_bytes());
}

fn push_f64(key: &mut MeshCacheKey, value: f64) {
    push_u64(key, value.to_bits());
}

fn push_usize(key: &mut MeshCacheKey, value: usize) {
    push_u64(key, value as u64);
}

fn push_color(key: &mut MeshCacheKey, color: renamite_model::Color) {
    push_f64(key, color.r);
    push_f64(key, color.g);
    push_f64(key, color.b);
    push_f64(key, color.a);
}

fn push_point(key: &mut MeshCacheKey, point: kurbo::Point) {
    push_f64(key, point.x);
    push_f64(key, point.y);
}

fn push_path(key: &mut MeshCacheKey, path: &kurbo::BezPath) {
    push_usize(key, path.elements().len());
    for element in path.elements() {
        match *element {
            kurbo::PathEl::MoveTo(point) => {
                key.push(0);
                push_point(key, point);
            }
            kurbo::PathEl::LineTo(point) => {
                key.push(1);
                push_point(key, point);
            }
            kurbo::PathEl::QuadTo(a, b) => {
                key.push(2);
                push_point(key, a);
                push_point(key, b);
            }
            kurbo::PathEl::CurveTo(a, b, c) => {
                key.push(3);
                push_point(key, a);
                push_point(key, b);
                push_point(key, c);
            }
            kurbo::PathEl::ClosePath => key.push(4),
        }
    }
}

fn push_stops(key: &mut MeshCacheKey, stops: &GradientStops) {
    push_usize(key, stops.0.len());
    for stop in &stops.0 {
        push_f64(key, stop.offset);
        push_color(key, stop.color);
    }
}

fn push_paint(key: &mut MeshCacheKey, paint: &ScenePaint) {
    match paint {
        ScenePaint::Solid(color) => {
            key.push(0);
            push_color(key, *color);
        }
        ScenePaint::LinearGradient { start, end, stops } => {
            key.push(1);
            push_f64(key, start.x);
            push_f64(key, start.y);
            push_f64(key, end.x);
            push_f64(key, end.y);
            push_stops(key, stops);
        }
        ScenePaint::RadialGradient { center, end, stops } => {
            key.push(2);
            push_f64(key, center.x);
            push_f64(key, center.y);
            push_f64(key, end.x);
            push_f64(key, end.y);
            push_stops(key, stops);
        }
        ScenePaint::Image {
            asset,
            width,
            height,
            affine,
            tint,
        } => {
            key.push(3);
            push_u64(key, asset.data().as_ffi());
            push_usize(key, *width as usize);
            push_usize(key, *height as usize);
            for value in affine {
                push_f64(key, *value);
            }
            push_color(key, *tint);
        }
    }
}

fn push_kind(key: &mut MeshCacheKey, kind: &PaintKind) {
    match kind {
        PaintKind::Fill(rule) => {
            key.push(0);
            key.push(match rule {
                FillRule::NonZero => 0,
                FillRule::EvenOdd => 1,
            });
        }
        PaintKind::Stroke(stroke) => {
            key.push(1);
            push_f64(key, stroke.width);
            key.push(match stroke.cap {
                renamite_model::StrokeCap::Butt => 0,
                renamite_model::StrokeCap::Round => 1,
                renamite_model::StrokeCap::Square => 2,
            });
            key.push(match stroke.join {
                renamite_model::StrokeJoin::Miter => 0,
                renamite_model::StrokeJoin::Round => 1,
                renamite_model::StrokeJoin::Bevel => 2,
            });
            push_f64(key, stroke.miter_limit);
            match &stroke.profile {
                None => key.push(0),
                Some(profile) => {
                    key.push(1);
                    push_usize(key, profile.curve.len());
                    for (at, scale) in &profile.curve {
                        push_f64(key, *at);
                        push_f64(key, *scale);
                    }
                }
            }
            match &stroke.dash {
                None => key.push(0),
                Some(dash) => {
                    key.push(1);
                    push_f64(key, dash.offset);
                    push_usize(key, dash.dashes.len());
                    for value in &dash.dashes {
                        push_f64(key, *value);
                    }
                }
            }
        }
    }
}

fn mesh_key(item: &SceneItem, tolerance: f32) -> MeshCacheKey {
    let mut key = Vec::new();
    key.push(0);
    push_f64(&mut key, tolerance as f64);
    push_f64(&mut key, item.opacity);
    push_paint(&mut key, &item.paint);
    push_path(&mut key, &item.path);
    push_kind(&mut key, &item.kind);
    key
}

fn clip_key(path: &kurbo::BezPath, rule: FillRule, tolerance: f32) -> MeshCacheKey {
    let mut key = Vec::new();
    key.push(1);
    push_f64(&mut key, tolerance as f64);
    push_path(&mut key, path);
    key.push(match rule {
        FillRule::NonZero => 0,
        FillRule::EvenOdd => 1,
    });
    key
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(profile: Option<renamite_model::WidthSample>) -> renamite_model::StrokeSample {
        renamite_model::StrokeSample {
            width: 20.0,
            cap: renamite_model::StrokeCap::Butt,
            join: renamite_model::StrokeJoin::Miter,
            miter_limit: 4.0,
            dash: None,
            profile,
        }
    }

    fn line() -> kurbo::BezPath {
        let mut path = kurbo::BezPath::new();
        path.move_to(kurbo::Point::new(0.0, 0.0));
        path.line_to(kurbo::Point::new(100.0, 0.0));
        path
    }

    #[test]
    fn variable_width_tessellates_a_wedge() {
        let mut renderer = SceneRenderer::new();
        let profile = Some(renamite_model::WidthSample {
            curve: vec![(0.0, 1.0), (1.0, 0.0)],
        });
        let mesh = renderer
            .variable_width_mesh(&line(), &sample(profile), 0.25)
            .expect("variable width tessellation");
        let (mut near, mut far) = (0.0f64, 0.0f64);
        for v in mesh.vertices.iter() {
            if v.pos[0] as f64 > 99.0 {
                far = far.max(v.pos[1] as f64).max(-v.pos[1] as f64);
            }
            if (v.pos[0] as f64) < 1.0 {
                near = near.max(v.pos[1] as f64).max(-v.pos[1] as f64);
            }
        }
        assert!(near > 9.0, "near half width {near}");
        assert!(far < 1.0, "far half width {far}");
    }

    #[test]
    fn flat_profile_falls_back_to_constant_width() {
        let mut renderer = SceneRenderer::new();
        let profile = Some(renamite_model::WidthSample {
            curve: vec![(0.0, 1.0), (1.0, 1.0)],
        });
        assert!(
            renderer
                .variable_width_mesh(&line(), &sample(profile), 0.25)
                .is_none(),
            "a flat profile should stay on the constant-width path"
        );
    }

    fn quad_mesh() -> Arc<VectorMeshData> {
        let vertices: Arc<[VectorVertex]> = [
            ([0.0, 0.0], [0.0, 0.0]),
            ([10.0, 0.0], [1.0, 0.0]),
            ([10.0, 10.0], [1.0, 1.0]),
            ([0.0, 10.0], [0.0, 1.0]),
        ]
        .iter()
        .map(|(pos, uv)| VectorVertex {
            pos: *pos,
            color: [1.0, 1.0, 1.0, 1.0],
            uv: *uv,
        })
        .collect();
        Arc::new(VectorMeshData {
            vertices,
            indices: [0u32, 1, 2, 0, 2, 3].into(),
        })
    }

    fn frame(mesh: Arc<VectorMeshData>, alpha: f32) -> PreparedScene {
        let mesh = if alpha >= 1.0 {
            mesh
        } else {
            let vertices: Arc<[VectorVertex]> = mesh
                .vertices
                .iter()
                .map(|vertex| VectorVertex {
                    pos: vertex.pos,
                    color: [vertex.color[0], vertex.color[1], vertex.color[2], alpha],
                    uv: vertex.uv,
                })
                .collect();
            Arc::new(VectorMeshData {
                vertices,
                indices: mesh.indices.clone(),
            })
        };
        PreparedScene {
            draws: vec![PreparedDraw::Vector {
                mesh,
                transform: [1.0, 0.0, 0.0, 1.0, 3.0, 4.0],
                paint: PaintDesc::Solid,
                clips: Vec::new(),
                blend: BlendMode::Alpha,
            }],
            clips: Vec::new(),
        }
    }

    fn placement(x: f64, y: f64) -> [f64; 6] {
        [1.0, 0.0, 0.0, 1.0, x, y]
    }

    #[test]
    fn only_fully_opaque_vector_frames_are_batchable() {
        assert!(frame(quad_mesh(), 1.0).is_batchable());
        assert!(
            !frame(quad_mesh(), 0.5).is_batchable(),
            "a translucent mesh reorders against itself when batched"
        );

        let mut painted = frame(quad_mesh(), 1.0);
        let PreparedDraw::Vector {
            mesh,
            transform,
            clips,
            blend,
            ..
        } = painted.draws.remove(0)
        else {
            unreachable!("frame() builds a vector draw")
        };
        painted.draws.push(PreparedDraw::Vector {
            mesh,
            transform,
            paint: PaintDesc::Linear {
                start: repose_core::Vec2::ZERO,
                end: repose_core::Vec2 { x: 1.0, y: 1.0 },
                start_color: repose_core::Color::from_rgba(0, 0, 0, 0),
                end_color: repose_core::Color::from_rgba(255, 255, 255, 255),
            },
            clips,
            blend,
        });
        assert!(
            !painted.is_batchable(),
            "a translucent paint must disqualify the frame"
        );
    }

    #[test]
    fn instancing_collapses_placements_into_one_command_per_mesh() {
        let renderer = SceneRenderer::new();
        let prepared = frame(quad_mesh(), 1.0);
        let instances = [
            placement(0.0, 0.0),
            placement(50.0, 0.0),
            placement(0.0, 50.0),
        ];

        let mut scope = DrawScope {
            commands: Vec::new(),
            size: repose_core::Size {
                width: 0.0,
                height: 0.0,
            },
        };
        renderer.paint_prepared_instanced(&prepared, &instances, &mut scope);

        let batched: Vec<&DrawCommand> = scope
            .commands
            .iter()
            .filter(|command| matches!(command, DrawCommand::VectorMeshInstanced { .. }))
            .collect();
        assert_eq!(
            batched.len(),
            1,
            "one mesh at three placements is one draw, not three"
        );
        let DrawCommand::VectorMeshInstanced { transforms, .. } = batched[0] else {
            unreachable!("filtered above")
        };
        assert_eq!(transforms.len(), instances.len());

        // Each instance must be the draw's own transform composed with its
        // placement, in the bridge's column-major order.
        for (transform, instance) in transforms.iter().zip(instances) {
            let expected = compose(instance, [1.0, 0.0, 0.0, 1.0, 3.0, 4.0]);
            for (got, want) in transform.iter().zip(expected) {
                assert!(
                    (f64::from(*got) - want).abs() < 1e-4,
                    "{transform:?} vs {expected:?}"
                );
            }
        }
    }

    #[test]
    fn a_lone_placement_still_paints_as_a_single_mesh() {
        let renderer = SceneRenderer::new();
        let prepared = frame(quad_mesh(), 1.0);
        let mut scope = DrawScope {
            commands: Vec::new(),
            size: repose_core::Size {
                width: 0.0,
                height: 0.0,
            },
        };
        renderer.paint_prepared_instanced(&prepared, &[placement(7.0, 9.0)], &mut scope);

        assert!(
            scope
                .commands
                .iter()
                .any(|command| matches!(command, DrawCommand::VectorMeshInstanced { .. })),
            "a single placement takes the instanced node with one instance"
        );
    }

    #[test]
    fn empty_placements_emit_nothing() {
        let renderer = SceneRenderer::new();
        let prepared = frame(quad_mesh(), 1.0);
        let mut scope = DrawScope {
            commands: Vec::new(),
            size: repose_core::Size {
                width: 0.0,
                height: 0.0,
            },
        };
        renderer.paint_prepared_instanced(&prepared, &[], &mut scope);
        assert!(scope.commands.is_empty());
    }
}
