//! Stage 2 — resolve (Doc 01 §4).
//!
//! Turns a [`Scene`] into a flat, ordered draw list with absolute transforms,
//! collapsed clips and off-target draws removed.
//!
//! # What "no tree" means here
//!
//! After this stage nothing downstream walks a hierarchy. Layer nesting
//! survives only as *order*: a `BeginLayer` draw, the draws it contains, an
//! `EndLayer` draw — exactly the way the tag stream expresses it. Every record
//! this module produces is [`Copy`], which is the type-level proof: a recursive
//! field would need heap indirection, and nothing heap-indirected is `Copy`.
//!
//! # Resolution independence
//!
//! Stage 2's output feeds the vector seam (Doc 01 §6), so it must not bake in
//! anything that depends on device resolution. Curves stay curves — this module
//! never touches path geometry, it only computes bounding boxes from it — and
//! there is no tolerance anywhere. Flattening tolerance is derived in stage 3
//! from the resolved transform, which is why the transform is what stage 2
//! hands on.
//!
//! # Where the transform stack went
//!
//! Doc 01 §4 describes stage 2 as collapsing a transform stack. In this engine
//! there is no stack to collapse: [`crate::SceneBuilder`] has no current
//! transform (I-3), so every draw already carries its own absolute scene-space
//! affine. What stage 2 composes is that affine with the scene-to-device
//! transform from [`ResolveParams`]. The stack that does still exist is the
//! *clip* stack, and collapsing it is real work.

use alloc::vec::Vec;

use otf_2d_engine_color::BlendMode;
use otf_2d_engine_geom::{Affine, Rect};

use crate::handles::{GlyphRunRef, ImageRef, PaintRef, PathRef, PatternRef, ShadowRef, StrokeRef};
use crate::records::LayerDesc;
use crate::records::{
    DrawKind, DropShadowDesc, FLAG_EVEN_ODD, LAYER_ISOLATED, LAYER_KNOCKOUT, LAYER_MASKED,
};
use crate::scene::Scene;
use crate::style::TextRenderMode;
use crate::style::{Cap, FillRule, MaskKind, Sampling};

/// What a resolved entry does.
///
/// Every payload is a handle or a value; nothing names a [`ResolvedScene`], so
/// the list cannot be a tree.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ResolvedKind {
    Fill {
        rule: FillRule,
        path: PathRef,
    },
    Stroke {
        style: StrokeRef,
        path: PathRef,
    },
    Glyphs {
        run: GlyphRunRef,
    },
    Image {
        image: ImageRef,
        sampling: Sampling,
        alpha: f32,
    },
    /// A box shadow (D-99), painted in the draw's solid colour.
    Shadow {
        shadow: ShadowRef,
    },
    /// Opens the layer at this index in [`ResolvedScene::layers`].
    BeginLayer {
        layer: u32,
    },
    /// Closes it.
    EndLayer {
        layer: u32,
    },
}

/// One entry in the resolved draw list.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedDraw {
    pub kind: ResolvedKind,
    /// Scene affine composed with the scene-to-device transform. Absolute.
    pub transform: Affine,
    /// The paint, or [`PaintRef::NONE`] for layer boundaries.
    pub paint: PaintRef,
    /// Index into [`ResolvedScene::clips`]. Always valid: entry 0 is the
    /// target rectangle, so there is no "unclipped" special case.
    pub clip: u32,
    /// Conservative device-space bounds. [`Rect::EVERYTHING`] when the extent
    /// is not knowable at this stage.
    pub bounds: Rect,
    /// How the draw overprints (D-76). Carried for vector writers;
    /// rasterizers ignore it. Always `None` on layer boundaries.
    pub overprint: Option<crate::style::OverprintMode>,
}

/// Where a content tag opens or closes in the resolved draw list (D-65).
///
/// Kept apart from the draws so a rasterizer never sees a tag and pays
/// nothing for one (D-66); a vector writer interleaves the two by `at`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedTag {
    /// The index in [`ResolvedScene::draws`] the event comes before. Events
    /// at the same index come in the order listed.
    pub at: u32,
    /// The tag, for [`crate::Scene::content_tag`].
    pub tag: u32,
    /// True for the opening, false for the closing.
    pub begin: bool,
}

/// A layer, with the range of draws it spans.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedLayer {
    pub blend: BlendMode,
    pub alpha: f32,
    /// The clip in force inside the layer.
    pub clip: u32,
    /// Device-space extent of what the layer shows, its shadows included,
    /// already intersected with its clip and those around it. This is what
    /// stage 7 sizes its offscreen buffer from — never the full surface
    /// (Doc 01 §4).
    pub bounds: Rect,
    /// The clip around the layer. What is inside a layer that casts shadows
    /// is under [`ResolvedLayer::clip`] alone, which reaches as far past
    /// this one as something can cast a shadow into it; the finished layer,
    /// shadows and all, is under this one (D-110). For any other layer
    /// `clip` is already within it.
    pub outer_clip: u32,
    /// Extent of the content without the shadows; the same as `bounds` when
    /// there are none.
    pub content: Rect,
    /// The shadows the layer casts (D-110): a range of
    /// [`Scene::drop_shadows`], the first on top. Their lengths are in the
    /// space of the `BeginLayer` draw's transform.
    pub drop_shadows: u32,
    pub drop_shadows_len: u32,
    /// Index of this layer's `BeginLayer` draw.
    pub first_draw: u32,
    /// Draws from `BeginLayer` through `EndLayer`, inclusive.
    pub draw_len: u32,
    /// The enclosing layer's index, or `NO_REF` at the top level.
    pub parent: u32,
    /// The layer's own clip path, or `PathRef::NONE`; its transform is the
    /// `BeginLayer` draw's.
    pub clip_path: PathRef,
    /// The layer's text clip (D-106): a range of [`Scene::clip_runs`], empty
    /// for none.
    pub text_clip: u32,
    pub text_clip_len: u32,
    /// Whether a layer inside, at any depth, blends with a mode other than
    /// source-over and no isolated layer between the two stops it there
    /// (D-103). Unless this layer is isolated itself, that blend sees what
    /// is beneath it; a front-end whose groups are always isolated cannot
    /// express such a layer as one.
    pub mixes: bool,
    /// Blends inside see only this layer's content (D-104).
    pub isolated: bool,
    /// Elements inside replace each other rather than overlap (D-104).
    pub knockout: bool,
    /// This layer is the mask of its parent, not part of the picture
    /// (D-109). It is the last thing in the parent.
    pub mask: Option<MaskKind>,
    /// The last layer inside is this one's mask (D-109).
    pub masked: bool,
}

impl ResolvedLayer {
    /// The records of the shadows the layer casts, in `scene`, which it was
    /// resolved from.
    pub fn shadows<'a>(&self, scene: &'a Scene) -> &'a [DropShadowDesc] {
        let start = self.drop_shadows as usize;
        scene
            .drop_shadows()
            .get(start..start.saturating_add(self.drop_shadows_len as usize))
            .unwrap_or(&[])
    }
}

/// A fully collapsed clip.
///
/// The rectangular part is intersected down to a single rect, which is the
/// overwhelming majority of UI clipping. Anything not expressible that way
/// becomes a mask, and masks accumulate in a flat list rather than a chain.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedClip {
    /// Intersection of the target, the damage region, every rectangular clip
    /// in scope and the bounds of every mask: nothing outside it is visible.
    /// What culling and layer sizing use.
    pub rect: Rect,
    /// The same without the mask bounds: the target, the damage region and
    /// the rectangular clips alone, so every edge of it is a real clip edge.
    /// A mask's bounds are only a box around its path, and cutting geometry
    /// on one would apply the path's edge twice — once as the cut, once in
    /// the mask. Equal to `rect` when the clip has no mask.
    pub exact: Rect,
    /// Range into [`ResolvedScene::masks`].
    pub mask_offset: u32,
    pub mask_len: u32,
}

impl ResolvedClip {
    /// True when this clip is a plain rectangle, so stage 6 needs no mask.
    #[inline]
    pub fn is_rectangular(&self) -> bool {
        self.mask_len == 0
    }
}

/// One non-rectangular clip contributing to a [`ResolvedClip`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClipMask {
    /// The mask's path, or [`PathRef::NONE`] for a text clip.
    pub path: PathRef,
    /// A text clip's runs (D-106): a range of [`Scene::clip_runs`], whose
    /// union is the mask. Empty for a path.
    pub text_clip: u32,
    pub text_clip_len: u32,
    /// Absolute device-space transform for the mask path; for text, what
    /// follows each run's own.
    pub transform: Affine,
    /// Conservative device-space bounds of the mask.
    pub bounds: Rect,
}

/// How stage 2 maps a scene onto a device.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolveParams {
    /// Scene-to-device transform: DPI scaling, page placement, canvas offset.
    pub transform: Affine,
    /// Device-space bounds of the render target.
    pub target: Rect,
    /// Restrict output to this device-space region. `None` means the whole
    /// target. Damage is derived, not consumer-supplied (Doc 03 §5); this is
    /// where the derived rect enters the pipeline.
    pub damage: Option<Rect>,
    /// Whether to drop draws that cannot affect the target.
    ///
    /// Culling is an optimisation, so it is disableable (P5, I-6). With it off
    /// every draw survives and the rendered result must be identical — that
    /// equality is what makes the fast path testable.
    pub cull: bool,
}

impl ResolveParams {
    /// Identity transform, no damage restriction, culling on.
    pub fn new(target: Rect) -> ResolveParams {
        ResolveParams {
            transform: Affine::IDENTITY,
            target,
            damage: None,
            cull: true,
        }
    }

    /// Sets the scene-to-device transform.
    pub fn with_transform(mut self, transform: Affine) -> ResolveParams {
        self.transform = transform;
        self
    }

    /// Restricts output to a damage region.
    pub fn with_damage(mut self, damage: Rect) -> ResolveParams {
        self.damage = Some(damage);
        self
    }

    /// Turns culling off, for the reference path P5 requires.
    pub fn without_culling(mut self) -> ResolveParams {
        self.cull = false;
        self
    }

    /// The region a draw must touch to be visible.
    fn visible_region(&self) -> Rect {
        match self.damage {
            Some(damage) => self.target.intersect(damage),
            None => self.target,
        }
    }
}

/// What stage 2 did, for `RenderStats` and for tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ResolveStats {
    /// Draw commands read from the scene.
    pub tags_in: usize,
    /// Entries emitted, including layer boundaries.
    pub draws_out: usize,
    /// Draws dropped because they could not affect the visible region.
    pub culled: usize,
    /// Draws dropped because a handle named nothing. Only reachable from
    /// hand-built scenes; `SceneBuilder` cannot produce one.
    pub dangling: usize,
    /// Layers resolved.
    pub layers: usize,
    /// Non-rectangular clip masks recorded.
    pub masks: usize,
    /// Layers left open by the scene and closed here.
    pub unclosed_layers: usize,
    /// Content tag closings dropped or supplied to keep tags balanced and
    /// nested within layers. Zero for a scene from `SceneBuilder`.
    pub repaired_tags: usize,
}

/// The output of stage 2.
///
/// Borrows both the scene it resolved and the buffers it was resolved into, so
/// no geometry is copied: a path in the resolved list is the same path in the
/// arena, curves and all.
#[derive(Debug, Clone, Copy)]
pub struct ResolvedScene<'a> {
    scene: &'a Scene,
    draws: &'a [ResolvedDraw],
    layers: &'a [ResolvedLayer],
    clips: &'a [ResolvedClip],
    masks: &'a [ClipMask],
    tags: &'a [ResolvedTag],
    stats: ResolveStats,
}

impl<'a> ResolvedScene<'a> {
    /// The scene this was resolved from. Geometry and paints are read from it.
    #[inline]
    pub fn scene(&self) -> &'a Scene {
        self.scene
    }

    /// The draw list, in submission order.
    #[inline]
    pub fn draws(&self) -> &'a [ResolvedDraw] {
        self.draws
    }

    #[inline]
    pub fn layers(&self) -> &'a [ResolvedLayer] {
        self.layers
    }

    #[inline]
    pub fn clips(&self) -> &'a [ResolvedClip] {
        self.clips
    }

    #[inline]
    pub fn masks(&self) -> &'a [ClipMask] {
        self.masks
    }

    /// Content tag openings and closings, in order, balanced and nested
    /// strictly within layers — whatever the scene held (D-65).
    #[inline]
    pub fn tags(&self) -> &'a [ResolvedTag] {
        self.tags
    }

    #[inline]
    pub fn stats(&self) -> ResolveStats {
        self.stats
    }

    /// The clip a draw is under. Never fails: index 0 is the target rect.
    #[inline]
    pub fn clip(&self, draw: &ResolvedDraw) -> ResolvedClip {
        self.clips[draw.clip as usize]
    }

    /// The masks contributing to a clip.
    pub fn clip_masks(&self, clip: &ResolvedClip) -> &'a [ClipMask] {
        let start = clip.mask_offset as usize;
        self.masks
            .get(start..start.saturating_add(clip.mask_len as usize))
            .unwrap_or(&[])
    }
}

/// One frame of resolve state.
///
/// Kept alive across frames so the buffers are reused: a steady-state resolve
/// allocates nothing (I-9).
#[derive(Debug, Clone, Default)]
pub struct Resolver {
    draws: Vec<ResolvedDraw>,
    layers: Vec<ResolvedLayer>,
    clips: Vec<ResolvedClip>,
    masks: Vec<ClipMask>,
    stack: Vec<Open>,
    tags: TagLists,
    stats: ResolveStats,
}

#[derive(Debug, Clone, Default)]
struct TagLists {
    events: Vec<ResolvedTag>,
    /// Open content tags, innermost last.
    open: Vec<u32>,
}

/// A layer that has been opened and not yet closed.
#[derive(Debug, Clone, Copy)]
struct Open {
    layer: u32,
    clip: u32,
    first_draw: u32,
    /// Union of the bounds of everything inside, before clipping.
    bounds: Rect,
    /// How many content tags were open outside this layer.
    tags_outside: usize,
}

impl Resolver {
    pub fn new() -> Resolver {
        Resolver::default()
    }

    /// Bytes currently held, so a consumer can budget stage 2 like the arena.
    pub fn memory_usage(&self) -> usize {
        core::mem::size_of_val(&self.draws[..])
            + core::mem::size_of_val(&self.layers[..])
            + core::mem::size_of_val(&self.clips[..])
            + core::mem::size_of_val(&self.masks[..])
            + core::mem::size_of_val(&self.stack[..])
    }

    /// Resolves `scene` for the given target.
    pub fn resolve<'a>(
        &'a mut self,
        scene: &'a Scene,
        params: &ResolveParams,
    ) -> ResolvedScene<'a> {
        self.resolve_tags(scene, params, 0..scene.tags().len())
    }

    /// Resolves the content of one tiling pattern (D-105), as if it were a
    /// scene of its own: `params.transform` maps pattern space to the
    /// target. The tile box does not clip it here; pass it, mapped, as the
    /// target. Nothing for a handle this scene does not hold.
    pub fn resolve_pattern<'a>(
        &'a mut self,
        scene: &'a Scene,
        pattern: PatternRef,
        params: &ResolveParams,
    ) -> ResolvedScene<'a> {
        let tags = pattern
            .get()
            .and_then(|i| scene.patterns().get(i))
            .map_or(0..0, |desc| {
                let end = (desc.end_tag as usize).min(scene.tags().len());
                (desc.begin_tag as usize).saturating_add(1).min(end)..end
            });
        self.resolve_tags(scene, params, tags)
    }

    fn resolve_tags<'a>(
        &'a mut self,
        scene: &'a Scene,
        params: &ResolveParams,
        tags: core::ops::Range<usize>,
    ) -> ResolvedScene<'a> {
        self.draws.clear();
        self.layers.clear();
        self.clips.clear();
        self.masks.clear();
        self.stack.clear();
        self.tags.events.clear();
        self.tags.open.clear();
        self.stats = ResolveStats::default();

        // Clip 0 is the root: the visible region. Every draw indexes a real
        // clip, so nothing downstream needs an "unclipped" branch.
        self.clips.push(ResolvedClip {
            rect: params.visible_region(),
            exact: params.visible_region(),
            mask_offset: 0,
            mask_len: 0,
        });

        self.stats.tags_in = tags.len();
        let mut next = tags.start;
        while let Some(tag) = scene.tags().get(next).filter(|_| next < tags.end).copied() {
            let index = next;
            next += 1;
            let Some(kind) = DrawKind::from_u8(tag.kind) else {
                self.stats.dangling += 1;
                continue;
            };
            match kind {
                DrawKind::PushLayer => self.open_layer(scene, params, tag.payload),
                DrawKind::PopLayer => self.close_layer(scene),
                DrawKind::BeginTag => self.begin_tag(scene, tag.payload),
                DrawKind::EndTag => self.end_tag(tag.payload),
                // A pattern's content is drawn where it is used, not here.
                DrawKind::BeginPattern => {
                    let end = scene.patterns().get(tag.payload as usize);
                    next = end.map_or(next, |desc| next.max(desc.end_tag as usize));
                }
                DrawKind::EndPattern => {}
                DrawKind::Fill
                | DrawKind::Stroke
                | DrawKind::Glyphs
                | DrawKind::Image
                | DrawKind::Shadow => self.draw(scene, params, index, kind),
            }
        }

        // A scene from `SceneBuilder` is always balanced, but a hand-built one
        // need not be. Closing here keeps stage 2 total: the draw list a
        // backend sees is balanced whatever it was handed.
        while !self.stack.is_empty() {
            self.stats.unclosed_layers += 1;
            self.close_layer(scene);
        }
        self.close_tags_down_to(0);

        self.stats.draws_out = self.draws.len();
        self.stats.layers = self.layers.len();
        self.stats.masks = self.masks.len();

        ResolvedScene {
            scene,
            draws: &self.draws,
            layers: &self.layers,
            clips: &self.clips,
            masks: &self.masks,
            tags: &self.tags.events,
            stats: self.stats,
        }
    }

    fn begin_tag(&mut self, scene: &Scene, tag: u32) {
        if scene.content_tags().get(tag as usize).is_none() {
            self.stats.dangling += 1;
            return;
        }
        self.tags.open.push(tag);
        self.tags.events.push(ResolvedTag {
            at: self.draws.len() as u32,
            tag,
            begin: true,
        });
    }

    /// Closes the innermost tag, if it was opened inside the current layer.
    /// A closing that would cross a layer, or match nothing, is dropped.
    fn end_tag(&mut self, tag: u32) {
        let floor = self.stack.last().map_or(0, |open| open.tags_outside);
        if self.tags.open.len() <= floor || self.tags.open.last() != Some(&tag) {
            self.stats.repaired_tags += 1;
            return;
        }
        self.tags.open.pop();
        self.tags.events.push(ResolvedTag {
            at: self.draws.len() as u32,
            tag,
            begin: false,
        });
    }

    /// Closes open tags until `depth` remain, so none outlives its layer.
    fn close_tags_down_to(&mut self, depth: usize) {
        while self.tags.open.len() > depth {
            let Some(tag) = self.tags.open.pop() else {
                return;
            };
            self.stats.repaired_tags += 1;
            self.tags.events.push(ResolvedTag {
                at: self.draws.len() as u32,
                tag,
                begin: false,
            });
        }
    }

    /// The clip in force at the current nesting depth.
    fn current_clip(&self) -> u32 {
        self.stack.last().map_or(0, |open| open.clip)
    }

    fn open_layer(&mut self, scene: &Scene, params: &ResolveParams, layer_index: u32) {
        let Some(desc) = scene.layers().get(layer_index as usize).copied() else {
            self.stats.dangling += 1;
            return;
        };
        let parent_clip = self.current_clip();
        let transform = scene
            .transform(crate::handles::TransformRef::new(desc.transform))
            .then(params.transform);

        let around = self.shadow_clip(scene, parent_clip, &desc, transform);
        let clip = self.push_clip(scene, around, &desc, transform);

        let blend = blend_from_u32(desc.blend);
        if blend != BlendMode::SrcOver {
            // Every layer open around it, out to the first isolated one:
            // what it blends with reaches past each of the others.
            for open in self.stack.iter().rev() {
                let around = &mut self.layers[open.layer as usize];
                around.mixes = true;
                if around.isolated {
                    break;
                }
            }
        }

        let layer = self.layers.len() as u32;
        let first_draw = self.draws.len() as u32;
        let parent = self
            .stack
            .last()
            .map_or(crate::handles::NO_REF, |open| open.layer);
        self.layers.push(ResolvedLayer {
            parent,
            clip_path: PathRef::new(desc.clip_path),
            text_clip: desc.text_clip,
            text_clip_len: desc.text_clip_len,
            blend,
            mixes: false,
            isolated: desc.flags & LAYER_ISOLATED != 0,
            knockout: desc.flags & LAYER_KNOCKOUT != 0,
            mask: MaskKind::from_flags(desc.flags),
            masked: desc.flags & LAYER_MASKED != 0,
            alpha: desc.alpha,
            clip,
            outer_clip: parent_clip,
            drop_shadows: desc.drop_shadows,
            drop_shadows_len: desc.drop_shadows_len,
            bounds: Rect::NOTHING,
            content: Rect::NOTHING,
            first_draw,
            draw_len: 0,
        });
        self.draws.push(ResolvedDraw {
            kind: ResolvedKind::BeginLayer { layer },
            transform,
            paint: PaintRef::NONE,
            clip,
            bounds: self.clips[clip as usize].rect,
            overprint: None,
        });
        self.stack.push(Open {
            layer,
            clip,
            first_draw,
            bounds: Rect::NOTHING,
            tags_outside: self.tags.open.len(),
        });
    }

    fn close_layer(&mut self, scene: &Scene) {
        let Some(open) = self.stack.pop() else {
            // A pop with nothing open. Ignore it rather than panic: stage 2
            // must survive a hand-built scene (I-8).
            self.stats.dangling += 1;
            return;
        };
        self.close_tags_down_to(open.tags_outside);
        let clip_rect = self.clips[open.clip as usize].rect;
        let content = open.bounds.intersect(clip_rect);
        let bounds = self.with_shadows(scene, &open, content);

        self.draws.push(ResolvedDraw {
            kind: ResolvedKind::EndLayer { layer: open.layer },
            transform: Affine::IDENTITY,
            paint: PaintRef::NONE,
            clip: open.clip,
            bounds,
            overprint: None,
        });

        let draw_len = self.draws.len() as u32 - open.first_draw;
        let layer = &mut self.layers[open.layer as usize];
        layer.bounds = bounds;
        layer.content = content;
        layer.draw_len = draw_len;

        // A nested layer contributes its extent to its parent. A mask only
        // ever takes away from it.
        if self.layers[open.layer as usize].mask.is_none() {
            self.accumulate(bounds);
        }
    }

    /// The extent of a closing layer whose content reaches `content`, its
    /// shadows included (D-110).
    fn with_shadows(&self, scene: &Scene, open: &Open, content: Rect) -> Rect {
        let layer = &self.layers[open.layer as usize];
        if layer.drop_shadows_len == 0 || content.is_empty() {
            return content;
        }
        let transform = self.draws[open.first_draw as usize].transform;
        layer
            .shadows(scene)
            .iter()
            .map(|shadow| shadow.on_device(transform).of(content))
            .filter(|bounds| bounds.is_finite())
            .fold(content, Rect::union)
            .intersect(self.clips[layer.outer_clip as usize].rect)
    }

    /// The clip a layer's own clip narrows: `parent`, or for a layer that
    /// casts shadows a rectangle around everything that can cast one into
    /// `parent` (D-110), without the clips that made `parent` up.
    fn shadow_clip(
        &mut self,
        scene: &Scene,
        parent: u32,
        layer: &LayerDesc,
        transform: Affine,
    ) -> u32 {
        let shown = self.clips[parent as usize].rect;
        if layer.drop_shadows_len == 0 || shown.is_empty() {
            return parent;
        }
        let rect = scene
            .layer_shadows(layer)
            .iter()
            .map(|shadow| shadow.on_device(transform).casting_into(shown))
            // Past what a float holds, it casts nothing that shows.
            .filter(|rect| rect.is_finite())
            .fold(shown, Rect::union);
        // On whole pixels, so its own edge cuts nothing twice.
        let rect = Rect::new(
            rect.x0.floor(),
            rect.y0.floor(),
            rect.x1.ceil(),
            rect.y1.ceil(),
        );
        self.clips.push(ResolvedClip {
            rect,
            exact: rect,
            mask_offset: 0,
            mask_len: 0,
        });
        (self.clips.len() - 1) as u32
    }

    /// Adds `bounds` to the innermost open layer's extent.
    fn accumulate(&mut self, bounds: Rect) {
        if let Some(open) = self.stack.last_mut() {
            open.bounds = open.bounds.union(bounds);
        }
    }

    fn draw(&mut self, scene: &Scene, params: &ResolveParams, index: usize, kind: DrawKind) {
        let tag = scene.tags()[index];
        let transform = scene
            .transform(crate::handles::TransformRef::new(tag.transform))
            .then(params.transform);

        let mut shows = true;
        let (resolved, bounds) = match kind {
            DrawKind::Fill => {
                let path = PathRef::new(tag.payload);
                let Some(view) = scene.path(path) else {
                    self.stats.dangling += 1;
                    return;
                };
                let rule = if tag.flags & FLAG_EVEN_ODD != 0 {
                    FillRule::EvenOdd
                } else {
                    FillRule::NonZero
                };
                (
                    ResolvedKind::Fill { rule, path },
                    device_bounds(transform, view.bounds()),
                )
            }
            DrawKind::Stroke => {
                let path = PathRef::new(tag.payload);
                let style = StrokeRef::new(tag.aux);
                let (Some(view), Some(desc)) = (
                    scene.path(path),
                    style.get().and_then(|i| scene.strokes().get(i)).copied(),
                ) else {
                    self.stats.dangling += 1;
                    return;
                };
                let outset = stroke_outset(&desc, transform);
                (
                    ResolvedKind::Stroke { style, path },
                    device_bounds(transform, view.bounds()).inflate(outset),
                )
            }
            DrawKind::Glyphs => {
                let run = GlyphRunRef::new(tag.payload);
                let Some(desc) = run.get().and_then(|i| scene.glyph_runs().get(i)) else {
                    self.stats.dangling += 1;
                    return;
                };
                // Kept for vector writers, but nothing of it shows, so it
                // does not widen the layer it is in.
                shows = TextRenderMode::from_u32(desc.mode)
                    .is_none_or(|mode| mode.fills() || mode.strokes());
                // Bounds need the outlines, which are in the caller's fonts.
                // Guessing an em box would risk culling a swash or an accent
                // that reaches outside it, and dropped text is a worse failure
                // than a draw that turns out to be off-screen. A renderer has
                // the fonts, and measures what it needs to (D-125).
                (ResolvedKind::Glyphs { run }, Rect::EVERYTHING)
            }
            DrawKind::Image => {
                let Some(paint) = PaintRef::new(tag.paint)
                    .get()
                    .and_then(|i| scene.paints().get(i))
                    .copied()
                else {
                    self.stats.dangling += 1;
                    return;
                };
                // The image's pixel extent lives in the caller's registry,
                // which the scene does not own, so its bounds are unknown
                // here.
                (
                    ResolvedKind::Image {
                        image: ImageRef::new(paint.image),
                        sampling: sampling_from_u32(paint.mode),
                        alpha: paint.color[3],
                    },
                    Rect::EVERYTHING,
                )
            }
            DrawKind::Shadow => {
                let shadow = ShadowRef::new(tag.payload);
                let Some(desc) = scene.shadow(shadow) else {
                    self.stats.dangling += 1;
                    return;
                };
                // Where a renderer draws it: the blur at its smallest, and
                // a pixel for the antialiased rim.
                let bounds = match desc.render_sigma(transform) {
                    Some(sigma) => device_bounds(transform, desc.extent(sigma)).inflate(1.0),
                    None => Rect::EVERYTHING,
                };
                (ResolvedKind::Shadow { shadow }, bounds)
            }
            DrawKind::PushLayer
            | DrawKind::PopLayer
            | DrawKind::BeginTag
            | DrawKind::EndTag
            | DrawKind::BeginPattern
            | DrawKind::EndPattern => {
                return;
            }
        };

        let clip = self.current_clip();
        if params.cull && !bounds.intersects(self.clips[clip as usize].rect) {
            self.stats.culled += 1;
            return;
        }

        if shows {
            self.accumulate(bounds);
        }
        self.draws.push(ResolvedDraw {
            kind: resolved,
            transform,
            paint: PaintRef::new(tag.paint),
            clip,
            bounds,
            overprint: Scene::draw_overprint(&tag),
        });
    }

    /// Intersects `parent` with a layer's clip, returning the new clip's
    /// index.
    fn push_clip(
        &mut self,
        scene: &Scene,
        parent: u32,
        layer: &LayerDesc,
        transform: Affine,
    ) -> u32 {
        let parent_clip = self.clips[parent as usize];
        let path = PathRef::new(layer.clip_path);
        let view = scene.path(path);
        if view.is_none() && layer.text_clip_len == 0 {
            return parent;
        }
        // Text has no bounds here, as a glyph run has none.
        let bounds = view.map_or(Rect::EVERYTHING, |view| {
            device_bounds(transform, view.bounds())
        });

        // An axis-aligned rectangle under an axis-preserving transform is
        // exactly its bounding box, so it collapses into the rect and costs
        // stage 6 nothing. Anything else needs a mask.
        let rectangular = view
            .is_some_and(|view| matches!(view.shape(), otf_2d_engine_geom::PathShape::Rect(_)))
            && transform.preserves_axis_alignment();

        let (mask_offset, mask_len) = if rectangular {
            (parent_clip.mask_offset, parent_clip.mask_len)
        } else {
            // Copy the parent's masks so the child owns a contiguous range.
            // Siblings would otherwise interleave in the buffer and a range
            // would pick up a cousin's mask.
            let offset = self.masks.len() as u32;
            let start = parent_clip.mask_offset as usize;
            for i in start..start + parent_clip.mask_len as usize {
                let mask = self.masks[i];
                self.masks.push(mask);
            }
            self.masks.push(ClipMask {
                path,
                text_clip: layer.text_clip,
                text_clip_len: layer.text_clip_len,
                transform,
                bounds,
            });
            (offset, parent_clip.mask_len + 1)
        };

        self.clips.push(ResolvedClip {
            rect: parent_clip.rect.intersect(bounds),
            exact: if rectangular {
                parent_clip.exact.intersect(bounds)
            } else {
                parent_clip.exact
            },
            mask_offset,
            mask_len,
        });
        (self.clips.len() - 1) as u32
    }
}

/// Transforms `rect` into device space, keeping an unknown extent unknown.
///
/// `transform_rect_bbox` on an infinite rect produces `NaN` from `0 * inf`, so
/// the unbounded case is answered before the arithmetic runs.
fn device_bounds(transform: Affine, rect: Rect) -> Rect {
    if !rect.is_finite() {
        return if rect.is_empty() {
            Rect::NOTHING
        } else {
            Rect::EVERYTHING
        };
    }
    transform.transform_rect_bbox(rect)
}

/// How far a stroke can reach outside its path's control bounds, in device
/// space.
///
/// Deliberately generous: this feeds culling, where over-estimating costs a
/// draw that turns out to be invisible and under-estimating drops one that is
/// not.
fn stroke_outset(desc: &crate::records::StrokeDesc, transform: Affine) -> f64 {
    if !desc.width.is_finite() || desc.width <= 0.0 {
        return 0.0;
    }
    let half = desc.width as f64 * 0.5;
    // A miter join reaches `miter_limit` half-widths from the corner; round
    // and bevel reach one. A square cap reaches half a width past the endpoint
    // and √2 half-widths into the corner.
    let join = if desc.join == crate::records::JOIN_MITER {
        (desc.miter_limit as f64).max(1.0)
    } else {
        1.0
    };
    let square = desc.start_cap == Cap::Square as u32 || desc.end_cap == Cap::Square as u32;
    let cap = if square {
        core::f64::consts::SQRT_2
    } else {
        1.0
    };
    half * join.max(cap) * transform.max_scale()
}

/// The mode a record stores. The decoder refuses unknown ones, so only a
/// hand-built scene holds one; it falls back to source-over rather than
/// refusing to resolve.
fn blend_from_u32(v: u32) -> BlendMode {
    BlendMode::from_u32(v).unwrap_or_default()
}

fn sampling_from_u32(v: u32) -> Sampling {
    match v {
        0 => Sampling::Nearest,
        _ => Sampling::Bilinear,
    }
}
