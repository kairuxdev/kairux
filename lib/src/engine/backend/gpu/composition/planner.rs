//! Linear layer planner (Phase 05D).
//!
//! One deterministic scan of the DisplayList mirrors the
//! CPU backend's layer bookkeeping: bounds math is
//! reproduced exactly (`layer_bounds` follows
//! `CpuBackend::begin_layer`), the scan assigns pooled
//! render targets to layer/filter/backdrop/shadow
//! scratch needs, and compatibility limits are reported
//! as the first unsupported operation. No reordering:
//! plans are indexed by command position, recording
//! walks the same order.

use crate::core::{ImageFilter, LayerOptions, Rect};

use super::render_target::{TargetCreateParams, TargetPool, TargetState};
use crate::engine::commands::DrawCommand;
use crate::engine::surface::Clip;

/// Deepest supported simultaneous layer nesting.
pub(crate) const MAX_LAYER_DEPTH: usize = 8;
/// Same pixel cap as the CPU backend's layer surfaces.
pub(crate) const MAX_LAYER_PIXELS: usize = 16_777_216;
/// Entry index marking a degenerate (empty) layer plan:
/// its content is skipped, compositing is a no-op —
/// exactly the CPU behavior for a zero-size surface.
pub(crate) const NO_ENTRY: usize = usize::MAX;

/// Retained rasterized layers (06C.3): maps a content
/// hash (see `hash_commands`) + size + format to a pool
/// entry kept InUse across frames. Only filterless,
/// backdrop-free layer contents are eligible (blur/shadow
/// filters rewrite the entry in place; backdrop reads
/// the destination). Bounded to 32 entries and half of the
/// pool memory: these entries stay checked out, so the rest
/// is what new layers can use.
#[derive(Default)]
pub(crate) struct RetainedLayers {
    map: std::collections::HashMap<(u64, u32, u32, u32), usize>,
    pub(crate) hits: u64,
    pub(crate) misses: u64,
}

impl RetainedLayers {
    pub(crate) fn clear(&mut self) {
        self.map.clear();
    }

    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }

    fn bytes(&self, pool: &TargetPool) -> usize {
        self.map.values().map(|idx| pool.get(*idx).bytes).sum()
    }

    fn lookup(
        &mut self,
        pool: &mut TargetPool,
        hash: u64,
        w: u32,
        h: u32,
        format: u32,
        frame: u64,
    ) -> Option<usize> {
        let idx = *self.map.get(&(hash, w, h, format))?;
        let entry = pool.try_get(idx)?;
        if entry.width != w || entry.height != h || entry.format != format {
            return None;
        }
        // Pin the entry: a mapped retained target must stay
        // checked out of the pool until eviction/clear. A
        // Free/Retired mapped entry could be re-acquired by
        // an unrelated layer later in the same frame and
        // overwritten before its composite runs.
        let entry = pool.get_mut(idx);
        entry.state = TargetState::InUse;
        entry.last_used = frame;
        self.hits += 1;
        Some(idx)
    }

    #[allow(clippy::too_many_arguments)] // one internal call site; grouping would hide the key parts
    fn register(
        &mut self,
        pool: &mut TargetPool,
        hash: u64,
        w: u32,
        h: u32,
        format: u32,
        entry_idx: usize,
        frame: u64,
        in_use_now: &[usize],
    ) {
        let key = (hash, w, h, format);
        if let Some(&old) = self.map.get(&key)
            && old != entry_idx
            && !in_use_now.contains(&old)
        {
            pool.release(old, frame);
        }
        self.map.insert(key, entry_idx);
        while self.map.len() > 32 || self.bytes(pool) > pool.max_bytes() / 2 {
            let victim = self
                .map
                .iter()
                .filter(|(_, idx)| **idx != entry_idx && !in_use_now.contains(idx))
                .min_by_key(|(_, idx)| (pool.get(**idx).last_used, **idx))
                .map(|(k, idx)| (*k, *idx));
            let Some((victim_key, victim_idx)) = victim else {
                break;
            };
            self.map.remove(&victim_key);
            pool.release(victim_idx, frame);
        }
    }
}

#[derive(Clone)]
pub(crate) struct LayerPlan {
    pub(crate) entry: usize,
    /// Filter temporaries (blur: [tmp]; drop shadow:
    /// [silhouette, blur, final]).
    pub(crate) filter_tmps: Vec<usize>,
    /// Mask-pass destination when a mask applies.
    pub(crate) mask_tmp: Option<usize>,
    pub(crate) origin_x: i64,
    pub(crate) origin_y: i64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) options: LayerOptions,
    /// Command index of the captured `PushOpacityMask`.
    pub(crate) mask_cmd: Option<usize>,
    /// Global index of the matching `EndLayer`
    /// (`commands.len()` when unclosed).
    pub(crate) end_idx: usize,
    /// True when this layer reuses a retained surface
    /// (content recording skipped; composite only).
    pub(crate) retained: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct BackdropPlan {
    pub(crate) entry: usize,
    /// Second (blur ping-pong) temporary, same size.
    pub(crate) tmp2: usize,
    pub(crate) origin_x: i64,
    pub(crate) origin_y: i64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) sigma_phys: f32,
    pub(crate) opacity: u8,
}

#[derive(Clone, Copy)]
pub(crate) struct ShadowPlan {
    pub(crate) tmp_a: usize,
    pub(crate) tmp_b: usize,
    pub(crate) sigma_phys: f32,
}

#[derive(Default)]
pub(crate) struct PlanOutput {
    pub(crate) layers: Vec<Option<LayerPlan>>,
    pub(crate) backdrops: Vec<Option<BackdropPlan>>,
    /// In-layer shadow temporaries (main-target shadows
    /// are analytic and need no plan).
    pub(crate) shadows: Vec<Option<ShadowPlan>>,
    /// First compatibility error, if any.
    pub(crate) unsupported: Option<&'static str>,
    /// Upper bound of effect quads to prescan for.
    pub(crate) effect_quads: usize,
}

/// Effective axis clip (logical) from the push stack.
fn effective_axis(stack: &[Clip], logical: (usize, usize)) -> Clip {
    let mut clip = Clip {
        left: 0,
        top: 0,
        right: logical.0,
        bottom: logical.1,
    };
    for entry in stack {
        clip.left = clip.left.max(entry.left);
        clip.top = clip.top.max(entry.top);
        clip.right = clip.right.min(entry.right);
        clip.bottom = clip.bottom.min(entry.bottom);
    }
    clip
}

/// CPU-identical layer bounds: requested rect (or the
/// current axis clip) expanded by the filter margin,
/// intersected with the current axis clip, then to
/// physical pixels (floor origin, ceil far edge).
/// Returns (origin_x, origin_y, width, height) physical.
pub(crate) fn layer_bounds(
    requested: Option<Rect>,
    options: LayerOptions,
    axis_clip: Clip,
    density: f32,
    physical: (usize, usize),
) -> (i64, i64, u32, u32) {
    let finite = |v: f32| if v.is_finite() { v } else { 0.0 };
    let req = requested.unwrap_or_else(|| {
        Rect::new(
            axis_clip.left as f32,
            axis_clip.top as f32,
            axis_clip.right.saturating_sub(axis_clip.left) as f32,
            axis_clip.bottom.saturating_sub(axis_clip.top) as f32,
        )
    });
    let (ml, mt, mr, mb) = options
        .filter
        .map(|filter| filter.margin())
        .unwrap_or((0.0, 0.0, 0.0, 0.0));
    let lo_x = (finite(req.x) - ml).max(axis_clip.left as f32);
    let lo_y = (finite(req.y) - mt).max(axis_clip.top as f32);
    let hi_x = (finite(req.right()) + mr).min(axis_clip.right as f32);
    let hi_y = (finite(req.bottom()) + mb).min(axis_clip.bottom as f32);
    let origin_x = (lo_x * density).floor().max(0.0) as i64;
    let origin_y = (lo_y * density).floor().max(0.0) as i64;
    let right = ((hi_x * density).ceil().max(0.0) as i64).min(physical.0 as i64);
    let bottom = ((hi_y * density).ceil().max(0.0) as i64).min(physical.1 as i64);
    let width = (right - origin_x).max(0) as u32;
    let height = (bottom - origin_y).max(0) as u32;
    (origin_x, origin_y, width, height)
}

/// CPU-identical backdrop region (rect + 3σ margin,
/// intersected with the axis clip), physical pixels.
pub(crate) fn backdrop_region(
    rect: Rect,
    sigma: f32,
    axis_clip: Clip,
    density: f32,
    physical: (usize, usize),
) -> Option<(i64, i64, u32, u32)> {
    let margin = (3.0 * sigma.max(0.0)).ceil();
    let lo_x = (rect.x - margin).max(axis_clip.left as f32);
    let lo_y = (rect.y - margin).max(axis_clip.top as f32);
    let hi_x = (rect.right() + margin).min(axis_clip.right as f32);
    let hi_y = (rect.bottom() + margin).min(axis_clip.bottom as f32);
    let origin_x = (lo_x * density).floor().max(0.0) as i64;
    let origin_y = (lo_y * density).floor().max(0.0) as i64;
    let right = ((hi_x * density).ceil().max(0.0) as i64).min(physical.0 as i64);
    let bottom = ((hi_y * density).ceil().max(0.0) as i64).min(physical.1 as i64);
    let width = (right - origin_x).max(0) as u32;
    let height = (bottom - origin_y).max(0) as u32;
    if width == 0 || height == 0 {
        None
    } else {
        Some((origin_x, origin_y, width, height))
    }
}

struct OpenLayer {
    begin_idx: usize,
    entry: usize,
    /// Recording was skipped: content came from the cache.
    retained: bool,
    /// Pool entry is pinned by the retained-layer map
    /// (cache hit or fresh registration): `finish_layer`
    /// must not release it back to the pool.
    pinned: bool,
    origin_x: i64,
    origin_y: i64,
    width: u32,
    height: u32,
    options: LayerOptions,
    mask_cmd: Option<usize>,
}

/// Runs the planning scan, acquiring pooled targets for
/// every layer/filter/backdrop/shadow need. `shadow_mask_sizes`
/// is aligned by command index with the coverage-mask
/// bounding boxes prepared for in-layer `DrawShadow`s.
/// Acquired entries are released (accounting) at their
/// matching end points; recording uses them this frame.
#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_layers(
    pool: &mut TargetPool,
    retained: &mut RetainedLayers,
    params: &TargetCreateParams<'_>,
    commands: &[DrawCommand],
    density: f32,
    logical: (usize, usize),
    physical: (usize, usize),
    frame: u64,
    shadow_mask_sizes: &[Option<(u32, u32)>],
) -> PlanOutput {
    let mut out = PlanOutput {
        layers: (0..commands.len()).map(|_| None).collect(),
        backdrops: (0..commands.len()).map(|_| None).collect(),
        shadows: (0..commands.len()).map(|_| None).collect(),
        unsupported: None,
        effect_quads: 0,
    };
    let mut axis_stack: Vec<Clip> = Vec::new();
    let mut mask_stack: Vec<usize> = Vec::new();
    let mut open: Vec<OpenLayer> = Vec::new();
    // Retained entries already consumed by this frame's plan
    // (hits and fresh registrations). Eviction during a later
    // registration must never release-and-recycle one of them:
    // its composite is still scheduled in this frame, and
    // victim tie-breaking by HashMap order would otherwise
    // make pixels depend on per-process hash seeds.
    let mut retained_active: Vec<usize> = Vec::new();

    // Pool exhaustion is recorded, not swallowed (REN-09): the
    // caller turns it into a propagated error so Auto falls back
    // to CPU and strict GPU fails loudly instead of silently
    // omitting layer/backdrop/shadow content.
    let mut acquire_failed = false;
    let mut acquire = |pool: &mut TargetPool, w: u32, h: u32| -> usize {
        if w == 0 || h == 0 {
            return NO_ENTRY;
        }
        match pool.acquire(params, w, h, frame) {
            Ok(idx) => idx,
            Err(_) => {
                acquire_failed = true;
                NO_ENTRY
            }
        }
    };

    for (idx, command) in commands.iter().enumerate() {
        match command {
            DrawCommand::PushClip(clip) => axis_stack.push(*clip),
            DrawCommand::PopClip => {
                axis_stack.pop();
            }
            DrawCommand::PushTransformedClip { rect, transform } => {
                let bounds = transform.map_rect(*rect);
                axis_stack.push(Clip {
                    left: bounds.x.floor().max(0.0) as usize,
                    top: bounds.y.floor().max(0.0) as usize,
                    right: bounds.right().ceil().max(0.0) as usize,
                    bottom: bounds.bottom().ceil().max(0.0) as usize,
                });
            }
            DrawCommand::PushOpacityMask(_) => mask_stack.push(idx),
            DrawCommand::PopOpacityMask => {
                mask_stack.pop();
            }
            DrawCommand::BeginLayer { options, bounds } => {
                let axis = effective_axis(&axis_stack, logical);
                let (ox, oy, w, h) = layer_bounds(*bounds, *options, axis, density, physical);
                let degenerate = w == 0
                    || h == 0
                    || (w as u64) * (h as u64) > MAX_LAYER_PIXELS as u64
                    || open.len() >= MAX_LAYER_DEPTH;
                // Retained layer lookup (06C.3): eligible
                // only without a rewrite-in-place filter,
                // without backdrop reads inside, and not
                // nested inside an already-retained layer
                // (whose recording is skipped wholesale).
                let ancestor_retained = open.iter().any(|l| l.retained);
                let (layer_hash, hash_eligible) = if degenerate || ancestor_retained {
                    (0u64, false)
                } else {
                    let mut depth = 0usize;
                    let mut end = commands.len();
                    for (j, c) in commands.iter().enumerate().skip(idx + 1) {
                        match c {
                            DrawCommand::BeginLayer { .. } => depth += 1,
                            DrawCommand::EndLayer => {
                                if depth == 0 {
                                    end = j;
                                    break;
                                }
                                depth -= 1;
                            }
                            _ => {}
                        }
                    }
                    crate::engine::commands::hash_commands(&commands[idx + 1..end])
                };
                let eligible = hash_eligible && options.filter.is_none();
                let mut retained_hit = false;
                let mut registered = false;
                let entry = if degenerate {
                    NO_ENTRY
                } else if eligible {
                    match retained.lookup(
                        pool,
                        layer_hash,
                        super::render_target::bucket_dim(w),
                        super::render_target::bucket_dim(h),
                        params.format,
                        frame,
                    ) {
                        Some(idx) => {
                            retained_hit = true;
                            retained_active.push(idx);
                            idx
                        }
                        None => {
                            retained.misses += 1;
                            acquire(pool, w, h)
                        }
                    }
                } else {
                    acquire(pool, w, h)
                };
                if eligible && !retained_hit && entry != NO_ENTRY {
                    let mut in_use: Vec<usize> = retained_active.clone();
                    in_use.extend(open.iter().map(|l| l.entry).filter(|e| *e != NO_ENTRY));
                    retained.register(
                        pool,
                        layer_hash,
                        super::render_target::bucket_dim(w),
                        super::render_target::bucket_dim(h),
                        params.format,
                        entry,
                        frame,
                        &in_use,
                    );
                    registered = true;
                    retained_active.push(entry);
                }
                if entry == NO_ENTRY && w > 0 && h > 0 && out.unsupported.is_none() {
                    out.unsupported = Some("BeginLayer");
                }
                let mut quads = 1usize; // composite
                match options.filter {
                    Some(ImageFilter::GaussianBlur { .. }) => quads += 2,
                    Some(ImageFilter::DropShadow { .. }) => quads += 5,
                    None => {}
                }
                let mask_cmd = mask_stack.last().copied();
                if mask_cmd.is_some() {
                    quads += 1;
                }
                out.effect_quads += quads;
                open.push(OpenLayer {
                    begin_idx: idx,
                    entry,
                    retained: retained_hit,
                    pinned: retained_hit || registered,
                    origin_x: ox,
                    origin_y: oy,
                    width: w,
                    height: h,
                    options: *options,
                    mask_cmd,
                });
            }
            DrawCommand::EndLayer => {
                if let Some(layer) = open.pop() {
                    finish_layer(pool, &mut out, layer, idx, frame, &mut acquire);
                }
            }
            DrawCommand::DrawBackdropBlur {
                rect,
                sigma,
                opacity,
            } => {
                if *opacity == 0 || rect.width <= 0.0 || rect.height <= 0.0 {
                    continue;
                }
                let axis = effective_axis(&axis_stack, logical);
                let Some((ox, oy, w, h)) = backdrop_region(*rect, *sigma, axis, density, physical)
                else {
                    continue;
                };
                if (w as u64) * (h as u64) > MAX_LAYER_PIXELS as u64 {
                    continue; // CPU drops oversize regions too
                }
                let entry = acquire(pool, w, h);
                if entry == NO_ENTRY {
                    continue;
                }
                let tmp2 = acquire(pool, w, h);
                if tmp2 == NO_ENTRY {
                    pool.release(entry, frame);
                    continue;
                }
                let sigma_phys = if sigma.is_finite() {
                    (sigma * density).clamp(0.0, 64.0)
                } else {
                    0.0
                };
                out.backdrops[idx] = Some(BackdropPlan {
                    entry,
                    tmp2,
                    origin_x: ox,
                    origin_y: oy,
                    width: w,
                    height: h,
                    sigma_phys,
                    opacity: *opacity,
                });
                out.effect_quads += 3;
                pool.release(entry, frame);
                pool.release(tmp2, frame);
            }
            DrawCommand::DrawShadow { .. } => {
                if !open.is_empty()
                    && let Some(Some((mw, mh))) = shadow_mask_sizes.get(idx)
                {
                    let tmp_a = acquire(pool, *mw, *mh);
                    let tmp_b = acquire(pool, *mw, *mh);
                    if tmp_a != NO_ENTRY && tmp_b != NO_ENTRY {
                        let DrawCommand::DrawShadow { depth, .. } = command else {
                            unreachable!()
                        };
                        out.shadows[idx] = Some(ShadowPlan {
                            tmp_a,
                            tmp_b,
                            sigma_phys: f32::from(*depth) * density * 0.6,
                        });
                        out.effect_quads += 3;
                        pool.release(tmp_a, frame);
                        pool.release(tmp_b, frame);
                    }
                } else {
                    out.effect_quads += 1;
                }
            }
            _ => {}
        }
    }
    // Auto-close unclosed layers (CPU defensive behavior).
    while let Some(layer) = open.pop() {
        finish_layer(pool, &mut out, layer, commands.len(), frame, &mut acquire);
    }
    if acquire_failed {
        out.unsupported = Some("LayerPoolExhausted");
    }
    out
}

fn finish_layer(
    pool: &mut TargetPool,
    out: &mut PlanOutput,
    layer: OpenLayer,
    end_idx: usize,
    frame: u64,
    acquire: &mut dyn FnMut(&mut TargetPool, u32, u32) -> usize,
) {
    let mut filter_tmps: Vec<usize> = Vec::new();
    if layer.entry != NO_ENTRY {
        let tmp_count = match layer.options.filter {
            Some(ImageFilter::GaussianBlur { .. }) => 1,
            Some(ImageFilter::DropShadow { .. }) => 3,
            None => 0,
        };
        for _ in 0..tmp_count {
            let tmp = acquire(pool, layer.width, layer.height);
            if tmp != NO_ENTRY {
                filter_tmps.push(tmp);
            }
        }
    }
    let mask_tmp = if layer.mask_cmd.is_some() && layer.entry != NO_ENTRY {
        let tmp = acquire(pool, layer.width, layer.height);
        (tmp != NO_ENTRY).then_some(tmp)
    } else {
        None
    };
    // Incomplete acquisitions degrade the whole layer to
    // the degenerate (dropped) plan instead of panicking
    // downstream; compatibility pre-checks normally reject
    // such scenes before recording anyway.
    let needed_tmps = match layer.options.filter {
        Some(ImageFilter::GaussianBlur { .. }) => 1,
        Some(ImageFilter::DropShadow { .. }) => 3,
        None => 0,
    };
    let incomplete = layer.entry != NO_ENTRY
        && (filter_tmps.len() < needed_tmps || (layer.mask_cmd.is_some() && mask_tmp.is_none()));
    out.layers[layer.begin_idx] = Some(LayerPlan {
        retained: layer.retained && !incomplete,
        entry: if incomplete { NO_ENTRY } else { layer.entry },
        filter_tmps: filter_tmps.clone(),
        mask_tmp,
        origin_x: layer.origin_x,
        origin_y: layer.origin_y,
        width: layer.width,
        height: layer.height,
        options: layer.options,
        mask_cmd: layer.mask_cmd,
        end_idx,
    });
    for tmp in filter_tmps {
        pool.release(tmp, frame);
    }
    if let Some(tmp) = mask_tmp {
        pool.release(tmp, frame);
    }
    if layer.entry != NO_ENTRY && !layer.pinned {
        pool.release(layer.entry, frame);
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::prepared::scene_unsupported_op;
    use super::*;
    use crate::core::Transform2D;

    fn axis(l: usize, t: usize, r: usize, b: usize) -> Clip {
        Clip {
            left: l,
            top: t,
            right: r,
            bottom: b,
        }
    }

    #[test]
    fn layer_bounds_expand_by_filter_margin_and_intersect_clip() {
        let options = LayerOptions {
            filter: Some(ImageFilter::GaussianBlur { sigma: 2.0 }),
            ..LayerOptions::default()
        };
        // margin = ceil(3*2) = 6 each side; clip cuts left/top.
        let (ox, oy, w, h) = layer_bounds(
            Some(Rect::new(10.0, 10.0, 20.0, 10.0)),
            options,
            axis(5, 5, 100, 100),
            1.0,
            (200, 200),
        );
        // lo=(10-6,10-6)=(4,4) -> clipped to (5,5); hi=(36,26)
        assert_eq!((ox, oy, w, h), (5, 5, 31, 21));
    }

    #[test]
    fn layer_bounds_none_uses_clip_and_density() {
        let (ox, oy, w, h) = layer_bounds(
            None,
            LayerOptions::default(),
            axis(10, 20, 110, 220),
            2.0,
            (400, 600),
        );
        assert_eq!((ox, oy, w, h), (20, 40, 200, 400));
    }

    #[test]
    fn backdrop_region_includes_margin() {
        let region = backdrop_region(
            Rect::new(50.0, 50.0, 20.0, 20.0),
            2.0,
            axis(0, 0, 240, 200),
            1.0,
            (240, 200),
        );
        // margin 6: (44,44)..(76,76)
        assert_eq!(region, Some((44, 44, 32, 32)));
    }

    #[test]
    fn compat_rejects_oversize_and_deep_layers() {
        let big = vec![DrawCommand::BeginLayer {
            options: LayerOptions::default(),
            bounds: Some(Rect::new(0.0, 0.0, 5000.0, 5000.0)),
        }];
        assert_eq!(
            scene_unsupported_op(&big, 1.0, (6000, 6000), (6000, 6000)),
            Some("BeginLayer")
        );
        let deep: Vec<DrawCommand> = (0..(MAX_LAYER_DEPTH + 1))
            .map(|_| DrawCommand::BeginLayer {
                options: LayerOptions::default(),
                bounds: None,
            })
            .collect();
        assert_eq!(
            scene_unsupported_op(&deep, 1.0, (100, 100), (100, 100)),
            Some("BeginLayer")
        );
        let _ = Transform2D::IDENTITY;
    }
}
