use super::GalleryApp;
use super::section;

/// Shared millisecond formatting for diagnostic surfaces
/// (M09.3: one representation for common metrics).
pub(super) fn fmt_ms(value: f64) -> String {
    format!("{value:.3} ms")
}

/// Optional-metric formatting: unavailable stays explicit,
/// never rendered as a real zero measurement.
pub(super) fn fmt_opt_ms(value: Option<f64>, unavailable: &str) -> String {
    match value {
        Some(value) => fmt_ms(value),
        None => unavailable.to_string(),
    }
}
use crate::ButtonId;
use crate::View;
use crate::material::MaterialTheme;
use crate::widgets::{BuildContext, Button, Column, Text, WidgetKey};

#[derive(Default)]
struct RuntimeDiagState {
    on: bool,
}

/// Diagnostics screen: only real Runtime metrics
/// from this build (see `DiagnosticsInfo`). No invented
/// FPS or permanent refresh: values are captured
/// when the root builds (navigating or tapping a button rebuilds).
pub(super) fn build(app: &GalleryApp, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
    let _ = app;
    let runtime_key = WidgetKey::new("gallery-diag", "runtime");
    let runtime_on = ctx
        .state::<RuntimeDiagState>(&runtime_key, RuntimeDiagState::default)
        .on;
    ctx.bind_button(
        ButtonId(1901),
        runtime_key.clone(),
        |state: &mut RuntimeDiagState| {
            state.on = !state.on;
            true
        },
    );
    ctx.set_runtime_inspection_enabled(runtime_on);
    let runtime_snapshot = ctx.runtime_snapshot().cloned();
    let d = ctx.diagnostics();
    let row = |label: &str, value: String| {
        Text::new(format!("{label}: {value}"))
            .color(theme.colors.on_surface)
            .wrap(crate::TextWrap::Word)
    };

    Column::new()
        .spacing(16)
        .stretch()
        .child(section(
            theme,
            "Dimensions and density",
            "Real logical and physical frame sizes; fractional density applied once.",
            Column::new()
                .spacing(4)
                .child(row("Logical", format!("{}×{}", d.logical_width, d.logical_height)))
                .child(row("Physical", format!("{}×{}", d.physical_width, d.physical_height)))
                .child(row("Density", format!("{:.2}", d.density)))
                .child(row("Framebuffer RGB24", format!("{} B", d.framebuffer_bytes))),
        ))
        .child(section(
            theme,
            "Graphics pipeline (Graphics Diagnostics)",
            "DisplayList commands and per-phase timings of the last frame (layout, composition, and rasterization on the active backend).",
            Column::new()
                .spacing(4)
                .child(row("Backend", d.backend.clone()))
                .child(row("Draw commands", d.draw_commands.to_string()))
                .child(row("Upscaled images (>1.25x source)", d.image_upscale_warnings.to_string()))
                .child(row("Retained DisplayList", format!("{} B", d.display_list_bytes)))
                .child(row("Layout", format!("{:.3} ms", d.layout_ms)))
                .child(row("Composition", format!("{:.3} ms", d.composition_ms)))
                .child(row("Rasterization", format!("{:.3} ms", d.raster_ms)))
                .child(row("Total frame (last)", format!("{:.3} ms", d.frame_total_ms)))
                .child(row("App build (last)", format!("{:.3} ms", d.build_ms)))
                .child(row("Event (last)", format!("{:.3} ms", d.event_ms)))
                .child(row("History (frames)", d.history_count.to_string()))
                .child(row("Reconciliation visited/unchanged/updated", format!("{}/{}/{}", d.recon_visited, d.recon_unchanged, d.recon_updated)))
                .child(row("Reconciliation ins./rem./rep./reord.", format!("{}/{}/{}/{}", d.recon_inserted, d.recon_removed, d.recon_replaced, d.recon_reordered)))
                .child(row("Duplicate keys (last rebuild)", d.recon_duplicates.to_string()))
                .child(row("Layout cache hits/misses", format!("{}/{}", d.layout_cache_hits, d.layout_cache_misses)))
                .child(row("Damage: regions / area / full", format!("{} / {:.1}% / {}", d.damage_regions, d.damage_area_percent, if d.damage_full { "yes" } else { "no" })))
                .child(row("Real partial rasterization", if d.partial_raster { "yes".to_string() } else { "not this frame".to_string() }))
                .child(row("Requested plan / executed plan", format!("{} / {}", d.requested_plan, d.executed_plan)))
                .child(row("Fallback reason", d.fallback_reason.clone()))
                .child(row("Commands scanned / executed / skipped", format!("{}/{}/{}", d.commands_scanned, d.commands_executed, d.commands_skipped)))
                .child(row("Damage pixels", d.damage_pixels.to_string()))
                .child(row("Retained evictions / target generation", format!("{}/{}", d.retained_evictions, d.render_target_generation)))
                .child(row("GPU submissions / layer alloc failures", format!("{}/{}", d.gpu_submissions, d.layer_alloc_failures)))
                .child(row("Coverage SSBO bytes", format!("{} B", d.coverage_ssbo_bytes)))
                .child(row("Backdrop snapshot bytes (CPU)", format!("{} B", d.backdrop_snapshot_bytes)))
                .child(row("History median / p95 / p99", format!("{:.3} / {:.3} / {:.3} ms", d.history_median_ms, d.history_p95_ms, d.history_p99_ms)))
                .child(row("History min / max / jitter", format!("{:.3} / {:.3} / {:.3} ms", d.history_min_ms, d.history_max_ms, d.history_jitter_ms)))
                .child(row("Slow frames (>33 ms, history)", d.history_slow_frames.to_string()))
                .child(row("Target budget / over-budget renders", format!("{:.3} ms / {}", d.frame_budget_ms, d.history_over_budget_frames)))
                .child(row("Frames requested/executed/presented", format!("{}/{}/{}", d.frames_requested, d.frames_executed, d.frames_presented))),
        ))
        .child(section(
            theme,
            "Layers and effects (Layers & Effects)",
            "Real backend counters: nested layers, pool intermediate surfaces, and last-frame composition/filtering times.",
            Column::new()
                .spacing(4)
                .child(row("Max active layers", d.layers_active_max.to_string()))
                .child(row("Completed layers", d.layers_completed.to_string()))
                .child(row("Allocated surfaces (session)", d.surfaces_allocated.to_string()))
                .child(row("Reused surfaces (session)", d.surfaces_reused.to_string()))
                .child(row("Intermediate memory", format!("{} B", d.intermediate_bytes)))
                .child(row("Peak intermediate memory", format!("{} B", d.peak_intermediate_bytes)))
                .child(row("Layer composition", format!("{:.3} ms", d.layer_composite_ms)))
                .child(row("Filtering (blur/shadows)", format!("{:.3} ms", d.filter_ms)))
                .child(row("Processed pixels", d.pixels_processed.to_string())),
        ))
        .child(section(
            theme,
            "GPU (Vulkan, experimental)",
            if d.gpu_available {
                "Active Vulkan backend: primitives, gradients, images, text (glyph atlas), vectors (coverage masks), layers with filters/masks/shadows and GPU blend modes; native presentation (Xlib on Linux, ANativeWindow on Android) when the window accepts it and explicit readback in mirror mode. Submit time = CPU in vkQueueSubmit, not GPU execution time."
            } else {
                "The active backend is CPU. The Vulkan backend (feature `vulkan`) renders on the GPU with readback or native presentation; Auto selects CPU until parity is reached."
            },
            Column::new()
                .spacing(4)
                .child(row("GPU device", if d.gpu_available { d.gpu_device_name.clone() } else { "—".to_string() }))
                .child(row("GPU type", if d.gpu_available { d.gpu_device_type.clone() } else { "—".to_string() }))
                .child(row("Vulkan API", if d.gpu_available { d.gpu_api_version.clone() } else { "—".to_string() }))
                .child(row("GPU draw calls", d.gpu_draw_calls.to_string()))
                .child(row("GPU memory", format!("{} B", d.gpu_memory_bytes)))
                .child(row("GPU submit", fmt_ms(d.gpu_submit_ms)))
                .child(row("GPU prep", fmt_ms(d.gpu_prep_ms)))
                .child(row("GPU record", fmt_ms(d.gpu_record_ms)))
                .child(row("Fence wait (CPU)", fmt_ms(d.gpu_fence_wait_ms)))
                .child(row("GPU readback (CPU)", fmt_ms(d.gpu_readback_ms)))
                .child(row("GPU errors (session)", d.gpu_errors.to_string()))
                .child(row("Measured submission (timestamps)", match d.gpu_execution_submission {
                    Some(submission) => format!("submission {submission}"),
                    None => "— (unavailable)".to_string(),
                }))
                .child(row("GPU time (timestamps)", format!("{:.3} ms", d.gpu_time_ms)))
                .child(row("Presentation", if d.gpu_present_mode.is_empty() { "—".to_string() } else { d.gpu_present_mode.clone() }))
                .child(row("Swapchain images", d.gpu_swapchain_images.to_string()))
                .child(row("Frames in flight", d.gpu_frames_in_flight.to_string()))
                .child(row("Surface format", if d.gpu_surface_format.is_empty() { "—".to_string() } else { d.gpu_surface_format.clone() }))
                .child(row("Surface transform", if d.gpu_surface_transform.is_empty() { "—".to_string() } else { d.gpu_surface_transform.clone() }))
                .child(row("Swapchain recreations", d.gpu_swapchain_recreations.to_string()))
                .child(row("Requested backend", if d.backend_requested.is_empty() { "—".to_string() } else { d.backend_requested.clone() }))
                .child(row("Effective backend", d.backend.clone()))
                .child(row("Batches (last frame)", d.gpu_batches.to_string()))
                .child(row("Cached textures", d.gpu_textures.to_string()))
                .child(row("Cache hits/misses", format!("{}/{}", d.gpu_texture_hits, d.gpu_texture_misses)))
                .child(row("Glyph atlas pages", d.gpu_atlas_pages.to_string()))
                .child(row("Glyphs in atlas", d.gpu_atlas_glyphs.to_string()))
                .child(row("Atlas hits/misses", format!("{}/{}", d.gpu_atlas_hits, d.gpu_atlas_misses)))
                .child(row("Text draws (last frame)", d.gpu_text_draw_calls.to_string()))
                .child(row("Cached vector masks", d.gpu_path_masks.to_string()))
                .child(row("Mask hits/misses", format!("{}/{}", d.gpu_mask_hits, d.gpu_mask_misses)))
                .child(row("Vector triangles (last frame)", d.gpu_vector_triangles.to_string()))
                .child(row("Mask rasterization", format!("{:.3} ms", d.gpu_tessellation_duration.as_secs_f64() * 1e3)))
                .child(row("Completed layers (GPU)", d.gpu_layers_completed.to_string()))
                .child(row("Max layer depth", d.gpu_layer_depth_max.to_string()))
                .child(row("Effect passes (last frame)", d.gpu_effect_passes.to_string()))
                .child(row("Targets allocated/reused", format!("{}/{}", d.gpu_targets_allocated, d.gpu_targets_reused)))
                .child(row("Target memory (in use/retained/pending/peak)", format!("{} / {} / {} / {} B", d.gpu_target_bytes_in_use, d.gpu_target_bytes_retained, d.gpu_target_bytes_pending, d.gpu_target_bytes_peak)))
                .child(row("Blur GPU (timestamps)", format!("{:.3} ms", d.gpu_blur_duration.as_secs_f64() * 1e3)))
                .child(row("GPU shadows (timestamps)", format!("{:.3} ms", d.gpu_shadow_duration.as_secs_f64() * 1e3)))
                .child(row("GPU masks (timestamps)", format!("{:.3} ms", d.gpu_mask_duration.as_secs_f64() * 1e3)))
                .child(row("GPU backdrop (timestamps)", format!("{:.3} ms", d.gpu_backdrop_duration.as_secs_f64() * 1e3)))
                .child(row("GPU composition (timestamps)", format!("{:.3} ms", d.gpu_composite_duration.as_secs_f64() * 1e3)))
                .child(row("Ping-pong copies (frame/total)", format!("{}/{}", d.gpu_text_segment_copies_frame, d.gpu_text_segment_copies)))
                .child(row("Ping-pong bytes (total)", format!("{} B", d.gpu_text_segment_bytes)))
                .child(row("Live descriptor sets", d.gpu_descriptor_sets_live.to_string()))
                .child(row("Unsupported ops (GPU)", if d.gpu_unsupported_ops.is_empty() { "—".to_string() } else { d.gpu_unsupported_ops.clone() }))
                .child(row("GPU execution (timestamps)", match d.gpu_execution_ms { Some(v) => format!("{v:.3} ms"), None => "— (unavailable)".to_string() }))
                .child(row("Swapchain acquire (CPU)", match d.gpu_acquire_ms { Some(v) => format!("{v:.3} ms"), None => "— (mirror mode)".to_string() }))
                .child(row("Present (CPU)", format!("{:.3} ms", d.gpu_present_ms)))
                .child(row("Skipped frames (acquire)", d.gpu_frames_skipped.to_string()))
                .child(row("Framebuffer memory", format!("{} B", d.gpu_mem_framebuffer_bytes)))
                .child(row("Vertex/staging memory", format!("{} B", d.gpu_mem_vertex_bytes)))
                .child(row("Atlas memory", format!("{} B", d.gpu_mem_atlas_bytes)))
                .child(row("Texture / mask memory", format!("{} B / {} B", d.gpu_mem_texture_bytes, d.gpu_mem_mask_bytes)))
                .child(row("Target pool memory", format!("{} B", d.gpu_mem_pool_bytes)))
                .child(row("GPU memory peak (session)", format!("{} B", d.gpu_memory_peak_bytes)))
                .child(row("Aggregate GPU budget", format!("{} B{}", d.gpu_budget_aggregate_bytes, if d.gpu_budget_exceeded { " (EXCEEDED)" } else { "" })))
                .child(row("Destroyed targets (pool)", d.gpu_targets_destroyed.to_string()))
                .child(row("Pool reuse misses", d.gpu_pool_reuse_misses.to_string()))
                .child(row("Layer cache hits/misses", format!("{}/{}", d.layer_cache_hits, d.layer_cache_misses)))
                .child(row("Retained layers", d.retained_layers.to_string()))
                .child(row("Retained commands (bytes)", format!("{} ({} B)", d.retained_commands, d.retained_bytes)))
                .child(row("Vector coverage (mode/compute)", format!("{} / {}", d.vector_mode, if d.vector_compute_supported { "yes" } else { "no" })))
                .child(row("Vector jobs GPU/hybrid (fallbacks)", format!("{}/{} ({})", d.vector_jobs_gpu, d.vector_jobs_hybrid, d.vector_fallbacks)))
                .child(row("Vector dispatches/edges", format!("{} / {}", d.vector_dispatches, d.vector_edges))),
        ))
        .child(section(
            theme,
            "Typographic cache",
            "Retained entries and accumulated FontManager hits/misses.",
            Column::new()
                .spacing(4)
                .child(row("Entries", d.glyph_entries.to_string()))
                .child(row("Cached bytes", d.glyph_used_bytes.to_string()))
                .child(row("Hits", d.glyph_hits.to_string()))
                .child(row("Misses", d.glyph_misses.to_string())),
        ))
        .child(section(
            theme,
            "Runtime",
            "Lifecycle, pending invalidation, and local state (before/claimed in this build).",
            Column::new()
                .spacing(4)
                .child(row("Lifecycle", d.lifecycle.clone()))
                .child(row("Pending invalidation", d.pending_invalidation.clone()))
                .child(row("Retained states before", d.retained_states.to_string()))
                .child(row("Claimed in this build", ctx.claimed_count().to_string()))
                .child(row("Platform", format!("{} / {}", std::env::consts::OS, std::env::consts::ARCH)))
                .child(row("Renderer", if d.gpu_available { format!("Vulkan ({})", d.gpu_device_name) } else { "Own software renderer (CPU, no GPU)".to_string() })),
        ))
        .child(section(
            theme,
            "Regional rebuild, animation, and gestures",
            "Counters from the regional scheduler (RT-22), the animation registry, and Runtime gesture/scroll activity.",
            Column::new()
                .spacing(4)
                .child(row("Root / regional builds", format!("{}/{}", d.root_build_executions, d.regional_build_executions)))
                .child(row("Boundaries invalidated/rebuilt/coalesced", format!("{}/{}/{}", d.invalidated_boundaries, d.rebuilt_boundaries, d.coalesced_rebuild_requests)))
                .child(row("Root fallbacks", format!("{} ({})", d.root_fallbacks, d.last_root_fallback_reason.clone().unwrap_or_else(|| "—".to_string()))))
                .child(row("Retained boundaries / regional subscriptions", format!("{} / {}", d.active_retained_factories, d.active_regional_subscriptions)))
                .child(row("Registered / active animations", format!("{} / {}", d.animation_registry_total, d.animation_registry_active)))
                .child(row("Scheduler with animation deadline", if d.scheduler_animation_active { "yes".to_string() } else { "no".to_string() }))
                .child(row("Gestures accepted/rejected/cancelled", format!("{}/{}/{}", d.accepted_gestures, d.rejected_gestures, d.cancelled_pointer_sequences)))
                .child(row("Active contacts/arenas", format!("{} / {}", d.active_pointer_contacts, d.active_gesture_arenas)))
                .child(row("Scroll activities / flings", format!("{} / {}", d.active_scroll_activities, d.fling_executions)))
                .child(row("Built virtualized rows (last build)", d.virtualized_items_constructed.to_string()))
                .child(row("Current focus", d.focused_widget.clone().unwrap_or_else(|| "—".to_string()))),
        ))
        .child(section(
            theme,
            "Runtime and memory (snapshot)",
            "Read-only Runtime accounting (M09.4): exact registry counts and recorded sizes; estimates are marked as such. No payloads or raw keys.",
            {
                let mut column = Column::new().spacing(4);
                column = column.child(
                    Button::new(if runtime_on {
                        "Runtime/Memory snapshot: ON"
                    } else {
                        "Runtime/Memory snapshot: OFF"
                    })
                    .id(ButtonId(1901)),
                );
                match &runtime_snapshot {
                    Some(snap) => {
                        column = column
                            .child(row("Retained states", snap.state_entries.to_string()))
                            .child(row("GC reclaimed (session)", snap.gc_reclaimed_total.to_string()))
                            .child(row("Scopes (local id: entries)", snap.scopes.iter().take(6).map(|s| format!("#{}:{}", s.scope_id, s.entries)).collect::<Vec<_>>().join(", ")))
                            .child(row("Claimed at root", snap.root_claimed_entries.to_string()))
                            .child(row("Retained regions", format!("{} ({})", snap.retained_regions.len(), snap.retained_regions.iter().take(6).map(|r| format!("#{}:{}/{}/{}", r.region_id, r.claimed, r.callbacks, r.animations)).collect::<Vec<_>>().join(", "))))
                            .child(row("Subscriptions (total/regional)", format!("{}/{}", snap.subscriptions_total, snap.subscriptions_regional)))
                            .child(row("Animations (total/active)", format!("{}/{} (scheduler {})", snap.animations_total, snap.animations_active, if snap.scheduler_animation_active { "active" } else { "inactive" })))
                            .child(row("Scroll (controllers/activities)", format!("{}/{}", snap.scroll_controllers, snap.scroll_activities_active)))
                            .child(row("Gestures (detectors/bindings/contacts)", format!("{}/{}/{}", snap.gesture_detectors, snap.gesture_bindings, snap.pointer_contacts)))
                            .child(row("Focus (destinations/present)", format!("{}/{}", snap.focus_destinations, if snap.focused_present { "yes" } else { "no" })))
                            .child(row("Tasks (submitted/delivered)", format!("{}/{}", snap.tasks_submitted, snap.tasks_delivered)))
                            .child(row("Tasks (running/queued/pending)", format!("{}/{}/{}", snap.tasks_running, snap.tasks_queued, snap.tasks_pending_delivery)))
                            .child(row("Preserved routes (offstage)", snap.preserved_route_entries.to_string()))
                            .child(row("Glyph memory (recorded exact)", format!("{} B", snap.glyph_cache_bytes)))
                            .child(row("Framebuffer (estimated)", format!("{} B", snap.framebuffer_bytes_estimate)))
                            .child(row("Retained commands (estimated)", format!("{} B", snap.retained_commands_bytes_estimate)))
                            .child(row("DisplayList capacity", format!("{} B", snap.display_list_capacity_bytes)))
                            .child(row("Intermediate surfaces (current)", format!("{} B", snap.intermediate_bytes)))
                            .child(row("GPU retained/peak (backend accounting)", format!("{} B / {} B", snap.gpu_memory_bytes, snap.gpu_memory_peak_bytes)));
                    }
                    None => {
                        column = column.child(wrapped_text_hint(
                            theme,
                            "No snapshot yet: enable it and rebuild (the next frame captures it).",
                        ));
                    }
                }
                column.build()
            },
        ))
        .child(
            Text::new("Navigate or tap a button to rebuild and refresh these values.")
                .wrap(crate::TextWrap::Word),
        )
        .build()
}

fn wrapped_text_hint(theme: &MaterialTheme, text: &str) -> View {
    Text::new(text.to_string())
        .color(theme.colors.on_surface_variant)
        .wrap(crate::TextWrap::Word)
        .build()
}
