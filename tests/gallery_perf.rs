//! Widget Gallery performance probe (`#[ignore]`d: run
//! explicitly in release for resource numbers):
//!
//! ```text
//! cargo test --release --test gallery_perf -- --ignored --nocapture
//! ```
//!
//! For every gallery screen at 1280x800 it reports the cold
//! first render, the median rebuild+render cost, the
//! per-phase split (layout/composition/raster) from the
//! frame stats, and the display-list size — the resource
//! footprint of the gallery as the widget manager's
//! heaviest screens.

use std::time::{Duration, Instant};

use kairux::app::AppConfig;
use kairux::gallery::{GalleryApp, GalleryScreen};
use kairux::runtime::Runtime;

fn median(mut samples: Vec<Duration>) -> Duration {
    samples.sort();
    samples[samples.len() / 2]
}

#[test]
#[ignore = "performance probe: run in release with --ignored"]
fn gallery_resource_profile() {
    let config: AppConfig =
        "width = 1280\nheight = 800\ntheme = light\nfont = roboto\nbackend = cpu"
            .parse()
            .unwrap();

    println!(
        "{:<24} {:>9} {:>10} {:>9} {:>9} {:>9} {:>8} {:>9}",
        "screen", "cold ms", "med ms", "layout", "compose", "raster", "cmds", "list B"
    );
    struct Row {
        name: String,
        cold: Duration,
        med: Duration,
        layout: Duration,
        compose: Duration,
        raster: Duration,
        cmds: usize,
        bytes: usize,
    }

    let mut rows: Vec<Row> = Vec::new();
    for screen in GalleryScreen::ALL {
        let mut runtime = Runtime::new(config.clone(), GalleryApp::with_screen(screen)).unwrap();
        let cold_start = Instant::now();
        runtime.render().unwrap();
        let cold = cold_start.elapsed();

        let mut rebuilds = Vec::new();
        for _ in 0..10 {
            let start = Instant::now();
            runtime.rebuild().unwrap();
            runtime.render().unwrap();
            rebuilds.push(start.elapsed());
        }
        let stats = runtime.frame().frame_stats();
        rows.push(Row {
            name: format!("{screen:?}"),
            cold,
            med: median(rebuilds),
            layout: stats.layout_duration,
            compose: stats.composition_duration,
            raster: stats.raster_duration,
            cmds: stats.draw_commands,
            bytes: stats.display_list_bytes,
        });
    }
    rows.sort_by_key(|row| row.med);
    for row in &rows {
        println!(
            "{:<24} {:>9.3} {:>10.3} {:>9.3} {:>9.3} {:>9.3} {:>8} {:>9}",
            row.name,
            row.cold.as_secs_f64() * 1e3,
            row.med.as_secs_f64() * 1e3,
            row.layout.as_secs_f64() * 1e3,
            row.compose.as_secs_f64() * 1e3,
            row.raster.as_secs_f64() * 1e3,
            row.cmds,
            row.bytes,
        );
    }
    if let Some(row) = rows.iter().max_by_key(|r| r.med) {
        println!(
            "heaviest: {} cold={:.3} ms median={:.3} ms",
            row.name,
            row.cold.as_secs_f64() * 1e3,
            row.med.as_secs_f64() * 1e3
        );
    }
}
