//! Runtime construction (ARQ-02 extraction): `Runtime::new`
//! builds the initial root, renders once and captures the
//! first diagnostics snapshot.

use super::*;

impl<A: Application> Runtime<A> {
    /// Builds and renders the first root with the configured theme.
    ///
    /// Explicit-size (offscreen/headless) construction: the
    /// configured dimensions are the exact render size at
    /// density 1.0. Native startup must use
    /// [`Runtime::new_with_surface_metrics`] with metrics
    /// obtained from the actual native surface so the first
    /// build never runs against preference dimensions the
    /// window system did not assign (KCP.01A).
    pub fn new(config: AppConfig, application: A) -> io::Result<Self> {
        let (width, height) = config.dimensions();
        Self::new_with_surface_metrics(
            config,
            application,
            SurfaceMetrics::new(width, height, 1.0)?,
        )
    }

    /// Builds and renders the first root against validated
    /// native surface metrics (KCP.01A).
    ///
    /// The frame is created at the logical size derived
    /// from `surface` and its render target is then set to
    /// the exact physical size before any application build
    /// runs, so the first build, layout and paint already
    /// observe the actual surface. Invalid metrics (zero
    /// size, non-finite or out-of-range density) fail here,
    /// before frame allocation, service registration or any
    /// application lifecycle effect. Configuration
    /// width/height remain a window-size *request* consumed
    /// by the host that produced `surface`; they do not
    /// participate in this construction.
    pub fn new_with_surface_metrics(
        config: AppConfig,
        application: A,
        surface: SurfaceMetrics,
    ) -> io::Result<Self> {
        Self::new_with_surface_and_density_source(
            config,
            application,
            surface,
            DensitySource::Offscreen,
            None,
            crate::widgets::WindowInsets::ZERO,
        )
    }

    /// Surface-first construction with density provenance,
    /// current-monitor diagnostics, and initial window
    /// insets (KCP.01D/G, host use). Provenance is
    /// diagnostic metadata only; the authoritative metrics
    /// remain `surface`. Insets are installed before the
    /// first build so it observes the host's area contract
    /// (Android system bars) without a correction rebuild.
    pub fn new_with_surface_and_density_source(
        mut config: AppConfig,
        application: A,
        surface: SurfaceMetrics,
        density_source: DensitySource,
        display_monitor: Option<String>,
        insets: crate::widgets::WindowInsets,
    ) -> io::Result<Self> {
        surface.validate()?;
        // Initial mode resolution (M07.1): explicit themes
        // are kept; otherwise resolve Light/Dark/System with
        // no host report yet (deterministic light fallback).
        if !config.theme_is_explicit() {
            config.theme = config.effective_theme(None);
        }
        let (width, height) = surface.logical_dimensions();
        let mut frame = Frame::with_backend_preference(
            width,
            height,
            config.theme().colors.surface,
            config.backend_preference(),
        )?;
        // Make the exact physical size authoritative before
        // the first build: the backend was created at the
        // rounded logical size with density 1.0, and for odd
        // physical sizes `round(logical * density)` could
        // differ from the actual surface by one pixel.
        if surface.density() != 1.0
            || surface.physical_width() != width
            || surface.physical_height() != height
        {
            frame.resize_physical_with_density(
                surface.physical_width(),
                surface.physical_height(),
                surface.density(),
            )?;
        }
        let mut store = StateStore::default();
        let diagnostics = {
            let (logical_width, logical_height) = frame.dimensions();
            let (physical_width, physical_height) = frame.pixel_dimensions();
            let stats = frame.typography().cache_stats();
            let frame_stats = frame.frame_stats();
            let gpu = frame.gpu_info();
            DiagnosticsInfo {
                logical_width,
                logical_height,
                physical_width,
                physical_height,
                density: frame.density(),
                density_source,
                display_monitor: display_monitor.clone(),
                inset_top: insets.top,
                inset_left: insets.left,
                inset_bottom: insets.bottom,
                inset_right: insets.right,
                keyboard_visible: false,
                keyboard_height: 0.0,
                framebuffer_bytes: physical_width
                    .saturating_mul(physical_height)
                    .saturating_mul(3),
                glyph_entries: stats.entries,
                glyph_used_bytes: stats.used_bytes,
                gsub_program_bytes: stats.gsub_bytes,
                gpos_program_bytes: stats.gpos_bytes,
                glyph_hits: stats.hits,
                glyph_misses: stats.misses,
                pending_invalidation: "None".to_string(),
                lifecycle: "Active".to_string(),
                focused_widget: None,
                last_focus_from: None,
                last_focus_to: None,
                window_focused: true,
                reduced_motion: config.theme().tokens.motion.reduced_motion,
                text_scale: frame.text_scale(),
                layout_debug: crate::LayoutDebugConfig::default(),
                overflow_reports: 0,
                interaction_warnings: 0,
                retained_states: 0,
                spatial_meshes: gpu.spatial_meshes,
                spatial_vertex_bytes: gpu.spatial_vertex_bytes,
                spatial_index_bytes: gpu.spatial_index_bytes,
                spatial_vertex_alloc_bytes: gpu.spatial_vertex_alloc_bytes,
                spatial_index_alloc_bytes: gpu.spatial_index_alloc_bytes,
                spatial_retired_bytes: gpu.spatial_retired_bytes,
                spatial_uploads: gpu.spatial_uploads,
                spatial_views_drawn: gpu.spatial_views_drawn,
                spatial_depth_format: gpu.spatial_depth_format,
                spatial_target_width: gpu.spatial_target_width,
                spatial_target_height: gpu.spatial_target_height,
                spatial_target_bytes: gpu.spatial_target_bytes,
                root_build_executions: 0,
                regional_build_executions: 0,
                invalidated_boundaries: 0,
                rebuilt_boundaries: 0,
                coalesced_rebuild_requests: 0,
                root_fallbacks: 0,
                last_root_fallback_reason: None,
                active_retained_factories: 0,
                active_regional_subscriptions: 0,
                active_pointer_contacts: 0,
                active_gesture_arenas: 0,
                accepted_gestures: 0,
                rejected_gestures: 0,
                cancelled_pointer_sequences: 0,
                active_scroll_activities: 0,
                scroll_offset_updates: 0,
                fling_executions: 0,
                nested_residual_transfers: 0,
                virtualized_items_constructed: 0,
                draw_commands: frame_stats.draw_commands,
                image_upscale_warnings: frame_stats.image_upscale_warnings,
                display_list_bytes: frame_stats.display_list_bytes,
                layout_ms: frame_stats.layout_duration.as_secs_f64() * 1e3,
                composition_ms: frame_stats.composition_duration.as_secs_f64() * 1e3,
                raster_ms: frame_stats.raster_duration.as_secs_f64() * 1e3,
                layers_active_max: frame_stats.layers_active_max,
                layers_completed: frame_stats.layers_completed,
                surfaces_allocated: frame_stats.surfaces_allocated,
                surfaces_reused: frame_stats.surfaces_reused,
                intermediate_bytes: frame_stats.intermediate_bytes,
                peak_intermediate_bytes: frame_stats.peak_intermediate_bytes,
                layer_composite_ms: frame_stats.layer_composite_duration.as_secs_f64() * 1e3,
                filter_ms: frame_stats.filter_duration.as_secs_f64() * 1e3,
                pixels_processed: frame_stats.pixels_processed,
                gpu_available: gpu.available,
                gpu_device_name: gpu.device_name.clone(),
                gpu_device_type: gpu.device_type.clone(),
                gpu_api_version: gpu.api_version.clone(),
                gpu_compute_limits: format!(
                    "{:?} groups, {} invocations",
                    gpu.max_compute_workgroup_count, gpu.max_compute_workgroup_invocations
                ),
                gpu_draw_calls: gpu.draw_calls,
                gpu_memory_bytes: gpu.memory_bytes,
                gpu_unsupported_ops: gpu.unsupported_ops.clone(),
                gpu_submit_ms: gpu.submit_duration.as_secs_f64() * 1e3,
                gpu_time_ms: frame_stats
                    .gpu_execution_duration
                    .map(|d| d.as_secs_f64() * 1e3)
                    .unwrap_or(0.0),
                gpu_prep_ms: gpu.prep_duration.as_secs_f64() * 1e3,
                gpu_record_ms: gpu.record_duration.as_secs_f64() * 1e3,
                gpu_fence_wait_ms: gpu.fence_wait_duration.as_secs_f64() * 1e3,
                gpu_readback_ms: gpu.readback_duration.as_secs_f64() * 1e3,
                gpu_errors: gpu.errors,
                gpu_readbacks: gpu.readbacks,
                gpu_present_mode: gpu.present_mode.clone(),
                gpu_swapchain_images: gpu.swapchain_images,
                gpu_frames_in_flight: gpu.frames_in_flight,
                gpu_batches: gpu.batches,
                gpu_textures: gpu.textures,
                gpu_texture_hits: gpu.texture_hits,
                gpu_texture_misses: gpu.texture_misses,
                gpu_atlas_pages: gpu.atlas_pages,
                gpu_atlas_glyphs: gpu.atlas_glyphs,
                gpu_atlas_hits: gpu.atlas_hits,
                gpu_atlas_misses: gpu.atlas_misses,
                gpu_atlas_uploads: gpu.atlas_uploads,
                gpu_atlas_upload_bytes: gpu.atlas_upload_bytes,
                gpu_atlas_evictions: gpu.atlas_evictions,
                gpu_text_draw_calls: gpu.text_draw_calls,
                gpu_path_masks: gpu.path_masks,
                gpu_mask_hits: gpu.mask_hits,
                gpu_mask_misses: gpu.mask_misses,
                gpu_vector_triangles: gpu.vector_triangles,
                gpu_tessellation_duration: gpu.tessellation_duration,
                gpu_text_segment_copies: gpu.text_segment_copies,
                gpu_text_segment_copies_frame: gpu.text_segment_copies_frame,
                gpu_text_segment_bytes: gpu.text_segment_bytes,
                gpu_layers_completed: gpu.layers_completed,
                gpu_layer_depth_max: gpu.layer_depth_max,
                gpu_effect_passes: gpu.effect_passes,
                gpu_blur_duration: gpu.blur_duration,
                gpu_shadow_duration: gpu.shadow_duration,
                gpu_mask_duration: gpu.mask_duration,
                gpu_backdrop_duration: gpu.backdrop_duration,
                gpu_composite_duration: gpu.composite_duration,
                gpu_pixels_processed: gpu.pixels_processed,
                gpu_targets_active: gpu.targets_active,
                gpu_targets_allocated: gpu.targets_allocated,
                gpu_targets_reused: gpu.targets_reused,
                gpu_target_bytes_in_use: gpu.target_bytes_in_use,
                gpu_target_bytes_retained: gpu.target_bytes_retained,
                gpu_target_bytes_pending: gpu.target_bytes_pending,
                gpu_target_bytes_peak: gpu.target_bytes_peak,
                gpu_descriptor_sets_live: gpu.descriptor_sets_live,
                backend_requested: backend_requested_name(config.backend_preference()),
                gpu_swapchain_recreations: gpu.swapchain_recreations,
                gpu_surface_format: gpu.surface_format.clone(),
                gpu_surface_transform: gpu.surface_transform.clone(),
                frame_id: frame_stats.frame_id,
                frame_total_ms: frame_stats.total_duration.as_secs_f64() * 1e3,
                build_ms: 0.0,
                event_ms: 0.0,
                gpu_execution_ms: frame_stats
                    .gpu_execution_duration
                    .map(|d| d.as_secs_f64() * 1e3),
                gpu_execution_submission: None,
                animation_registry_total: 0,
                animation_registry_active: 0,
                scheduler_animation_active: false,
                gpu_acquire_ms: frame_stats
                    .gpu_acquire_duration
                    .map(|d| d.as_secs_f64() * 1e3),
                gpu_present_ms: frame_stats.gpu_present_duration.as_secs_f64() * 1e3,
                gpu_frames_skipped: frame_stats.gpu_frames_skipped,
                history_count: 0,
                history_median_ms: 0.0,
                history_p95_ms: 0.0,
                history_p99_ms: 0.0,
                history_min_ms: 0.0,
                history_max_ms: 0.0,
                history_jitter_ms: 0.0,
                history_slow_frames: 0,
                history_over_budget_frames: 0,
                frame_budget_ms: 1000.0 / 60.0,
                history_mean_ms: 0.0,
                history_gpu_missing: 0,
                history_totals_ms: Vec::new(),
                frames_requested: 0,
                frames_executed: 0,
                frames_presented: 0,
                gpu_mem_framebuffer_bytes: gpu.memory_framebuffer_bytes,
                gpu_mem_vertex_bytes: gpu.memory_vertex_bytes,
                gpu_mem_atlas_bytes: gpu.memory_atlas_bytes,
                gpu_mem_texture_bytes: gpu.memory_texture_bytes,
                gpu_mem_mask_bytes: gpu.memory_mask_bytes,
                gpu_mem_pool_bytes: gpu.memory_pool_bytes,
                gpu_memory_peak_bytes: gpu.memory_peak_bytes,
                gpu_targets_destroyed: gpu.targets_destroyed,
                gpu_pool_reuse_misses: gpu.pool_reuse_misses,
                gpu_budget_aggregate_bytes: gpu.budget_aggregate_bytes,
                gpu_budget_exceeded: gpu.budget_exceeded,
                recon_visited: 0,
                recon_unchanged: 0,
                recon_updated: 0,
                recon_inserted: 0,
                recon_removed: 0,
                recon_replaced: 0,
                recon_reordered: 0,
                recon_duplicates: 0,
                layout_cache_hits: frame_stats.layout_cache_hits,
                layout_cache_misses: frame_stats.layout_cache_misses,
                damage_regions: frame_stats.damage_regions,
                damage_area_percent: frame_stats.damage_area_percent,
                damage_full: frame_stats.damage_full,
                partial_raster: frame_stats.partial_raster,
                scroll_blit: frame_stats.scroll_blit,
                reused_frame: frame_stats.reused_frame,
                commands_reused: frame_stats.commands_reused,
                commands_executed: frame_stats.commands_executed,
                retained_commands: frame_stats.retained_commands,
                retained_bytes: frame_stats.retained_bytes,
                requested_plan: frame_stats.requested_plan.to_string(),
                executed_plan: frame_stats.executed_plan.to_string(),
                commands_scanned: frame_stats.commands_scanned,
                commands_skipped: frame_stats.commands_skipped,
                damage_pixels: frame_stats.damage_pixels,
                fallback_reason: frame_stats.fallback_reason.to_string(),
                retained_evictions: frame_stats.retained_evictions,
                render_target_generation: frame_stats.render_target_generation,
                gpu_submissions: frame_stats.gpu_submissions,
                layer_alloc_failures: frame_stats.layer_alloc_failures,
                coverage_ssbo_bytes: frame_stats.coverage_ssbo_bytes,
                backdrop_snapshot_bytes: frame_stats.backdrop_snapshot_bytes,
                layer_cache_hits: frame_stats.layer_cache_hits,
                layer_cache_misses: frame_stats.layer_cache_misses,
                retained_layers: gpu.retained_layers,
                backend_reason: frame_stats.backend_reason.to_string(),
                vector_mode: gpu.vector_mode.to_string(),
                vector_compute_supported: gpu.compute_supported,
                vector_jobs_gpu: gpu.vector_jobs_gpu,
                vector_jobs_hybrid: gpu.vector_jobs_hybrid,
                vector_fallbacks: gpu.vector_fallbacks,
                vector_dispatches: gpu.vector_dispatches,
                vector_edges: gpu.vector_edges,
                vector_edge_refs: gpu.vector_edge_refs,
                vector_bands: gpu.vector_bands,
                vector_est_work: gpu.vector_est_work,
                vector_geometry_bytes: gpu.vector_geometry_bytes,
                vector_geometry_duration: gpu.vector_geometry_duration,
                vector_coverage_duration: gpu.vector_coverage_duration,
                backend: frame.backend_name().to_string(),
            }
        };
        let scroll_offsets = frame.scroll_offsets_snapshot();
        let pending = std::sync::Arc::new(std::sync::Mutex::new(PendingSlot::default()));
        let hub = std::sync::Arc::new(TaskHub::new());
        let mut services = ServiceRegistry::new();
        services.provide(hub.clone());
        application.services(&mut services);
        // LayoutBuilder two-pass (Phase 07H.2): if the
        // first build claimed builders, measure the tree
        // and rebuild once with their local constraints
        // before the first render.
        let mut builder_constraints: std::sync::Arc<
            std::collections::HashMap<WidgetKey, crate::BoxConstraints>,
        > = std::sync::Arc::new(std::collections::HashMap::new());
        let dirty_signals =
            std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashSet::new()));
        let painted_rects = std::sync::Arc::new(frame.button_rects_snapshot());
        let shared = |builder_constraints: &std::sync::Arc<
            std::collections::HashMap<WidgetKey, crate::BoxConstraints>,
        >| BuildShared {
            dirty: dirty_signals.clone(),
            dirty_snapshot: std::sync::Arc::new(std::collections::HashSet::new()),
            pending: pending.clone(),
            hub: hub.clone(),
            services: services.clone(),
            hovered: None,
            pressed: None,
            focused_button: None,
            hover_age: Duration::ZERO,
            builder_constraints: builder_constraints.clone(),
            previous_detectors: std::collections::HashMap::new(),
            scroll_metrics: std::collections::HashMap::new(),
            system_dark: None,
            locale: config.resolved_locale(None),
            scroll_offsets: scroll_offsets.clone(),
            painted_rects: painted_rects.clone(),
            focused: None,
            inspector_snapshot: None,
            overflow_reports: Vec::new(),
            runtime_snapshot: None,
            spatial_preview: None,
        };
        let mut built = build_with_store(
            &application,
            config.theme(),
            &mut store,
            diagnostics.clone(),
            &shared(&builder_constraints),
        )
        .map_err(state_io)?;
        let mut root_executions = 1u64;
        // Convergence loop (RT-12, Phase M03): rebuild with
        // fresh allotments while they keep changing, at most
        // 2 corrections; measure errors keep the previous
        // constraints instead of silently storing empty.
        let mut builder_corrections = 0u8;
        while !built.1.layout_builders.is_empty() && builder_corrections < 2 {
            match frame.measure_layout_builders(&built.0) {
                Ok(measured) if measured != *builder_constraints => {
                    builder_constraints = std::sync::Arc::new(measured);
                    builder_corrections += 1;
                    built = build_with_store(
                        &application,
                        config.theme(),
                        &mut store,
                        diagnostics.clone(),
                        &shared(&builder_constraints),
                    )
                    .map_err(state_io)?;
                    root_executions += 1;
                }
                Ok(_) => break,
                Err(error) => {
                    eprintln!(
                        "[kairux layout] LayoutBuilder measure failed ({error}); keeping previous constraints"
                    );
                    break;
                }
            }
        }
        let (root, mut outcome) = built;
        let has_registered_overlays = !outcome.overlays.is_empty();
        let root = if outcome.overlays.is_empty() {
            root
        } else {
            let overlays = std::mem::take(&mut outcome.overlays);
            Self::compose_registered_overlays(root, overlays, &diagnostics)
        };
        let virtualized_items_constructed: usize = outcome
            .windows
            .values()
            .map(|window| window.end.saturating_sub(window.first))
            .sum();
        let detector_map: std::collections::HashMap<WidgetKey, DetectorRegistration> = outcome
            .detectors
            .iter()
            .map(|registration| (registration.key.clone(), registration.clone()))
            .collect();
        let retained_regions = regions_from_outcome(&outcome);
        let dependency_owners = dependency_owners_from(&outcome);
        let root_claimed = outcome
            .claimed_by_owner
            .get(&None)
            .cloned()
            .unwrap_or_default();
        let has_layout_builders = !outcome.layout_builders.is_empty();
        let (retained_paths, _) = root.retained_paths();
        let route_retention_suffixes = outcome.retention_scope_suffixes.clone();
        store.retain_present(&outcome.retained, &route_retention_suffixes);
        store.commit_events(outcome.events);
        for (scroll_id, delta) in &outcome.scroll_adjustments {
            let current = frame.scroll_state(*scroll_id).position;
            frame.set_scroll_position(*scroll_id, (current.0 + delta.0, current.1 + delta.1));
        }
        let layout_debug_config = outcome.layout_debug.unwrap_or_default();
        if outcome.layout_debug.is_some() {
            frame.set_layout_debug(layout_debug_config);
        }
        // Execute first-build spatial requests (KGA.4):
        // the preview is installed for the next build.
        let mut spatial_preview: Option<std::sync::Arc<crate::SpatialRenderOutcome>> = None;
        for request in &outcome.spatial_requests {
            let executed = frame.execute_spatial_request(request);
            spatial_preview = Some(std::sync::Arc::new(executed));
        }
        frame.render(&root).map_err(io::Error::other)?;
        let mut focus = focus::FocusManager::new();
        focus.apply_registry(outcome.destinations.clone());
        for request in &outcome.focus_requests {
            let _ = focus.request(request);
        }
        let mut scheduler = FrameScheduler::default();
        scheduler.note_frame(Instant::now());
        let mut runtime = Self {
            config,
            last_interaction_warnings: 0,
            has_registered_overlays,
            system_dark: None,
            application,
            frame,
            root,
            dirty_signals,
            last_observed: outcome.observed,
            pending,
            hub,
            services,
            signal_subscriptions: outcome.signal_subscriptions,
            retained_regions,
            route_retention_suffixes,
            last_inspector_snapshot: None,
            runtime_inspection_enabled: false,
            last_runtime_snapshot: None,
            spatial_preview,
            pending_spatial: Vec::new(),
            pending_animation_regions: Vec::new(),
            retained_paths,
            dependency_owners,
            root_claimed,
            has_layout_builders,
            root_build_executions: root_executions,
            regional_build_executions: 0,
            built_since_render: true,
            invalidated_boundaries: 0,
            rebuilt_boundaries: 0,
            coalesced_rebuild_requests: 0,
            root_fallbacks: 0,
            last_root_fallback_reason: None,
            animation_registry: outcome
                .animation_handles
                .into_iter()
                .map(|(key, controller, _)| (key, controller))
                .collect(),
            key_bindings: outcome.key_bindings,
            cursors: outcome.cursors,
            value_bindings: outcome.value_bindings,
            tooltip_anchors: outcome.tooltip_anchors,
            hovered_button: None,
            hover_pos: (0, 0),
            hover_since: None,
            hover_tooltip_announced: None,
            now_hint: Instant::now(),
            reduced_motion_override: None,
            lifecycle: LifecycleState::Active,
            scheduler,
            frame_history: history::FrameHistory::default(),
            last_build_duration: std::time::Duration::ZERO,
            last_event_duration: std::time::Duration::ZERO,
            frames_requested: 0,
            frames_executed: 0,
            frames_presented: 0,
            recon_last: history::ReconStats::default(),
            live_text: Vec::new(),
            live_layouts: Default::default(),
            keyboard_scroll: keyboard_scroll::KeyboardScroll::default(),
            window_insets: insets,
            density_source,
            display_monitor,
            consumed_insets: None,
            layout_debug_config,
            builder_constraints,
            builder_unconverged_warned: false,
            keyboard_visible: false,
            keyboard_height: 0.0,
            store,
            bindings: outcome.bindings,
            pointer_bindings: outcome.pointer_bindings,
            back_bindings: outcome.back_bindings,
            text_bindings: outcome.text_bindings,
            virtual_windows: outcome.windows,
            capture_session: None,
            focus,
            last_focus_error: None,
            sequences: std::collections::HashMap::new(),
            touch_slop_logical_px: crate::runtime::gesture::DEFAULT_TOUCH_SLOP_LOGICAL_PX,
            accepted_gestures: 0,
            rejected_gestures: 0,
            cancelled_pointer_sequences: 0,
            detectors: detector_map,
            gesture_bindings: outcome.gesture_bindings,
            host_wake_slot: std::sync::Mutex::new(None),
            scroll_controllers: outcome
                .scroll_controllers
                .into_iter()
                .map(|(id, inner, owner)| (id, (inner, owner)))
                .collect(),
            scroll_activities: std::collections::HashMap::new(),
            scroll_offset_updates: 0,
            fling_executions: 0,
            nested_residual_transfers: 0,
            virtualized_items_constructed,
            pending_double_tap: None,
            collective: None,
            double_tap_interval_us: 300_000,
            host_anchor: None,
            host_last_raw_us: None,
            host_wrap_epoch_us: 0,
            clock_epoch: Instant::now(),
            last_build_error: None,
            resize_pending: false,
            ime_session: 1,
            ime_target_generation: 0,
            ime_last_editor: None,
        };
        if let Some(enabled) = outcome.inspector_enabled {
            runtime.frame.set_inspector_enabled(enabled);
        }
        runtime.refresh_inspector_snapshot();
        if let Some(enabled) = outcome.runtime_inspection_enabled {
            runtime.runtime_inspection_enabled = enabled;
        }
        runtime.refresh_runtime_snapshot();
        if runtime.spatial_preview.is_some() {
            // Consume the first preview in one rebuild
            // (parameter-hash guard prevents looping).
            runtime.merge_pending(Invalidation::Rebuild);
        }
        Ok(runtime)
    }

    /// Creates a runtime using `Application::config`.
    pub fn from_application(application: A) -> io::Result<Self> {
        let config = application.config()?;
        Self::new(config, application)
    }
}
