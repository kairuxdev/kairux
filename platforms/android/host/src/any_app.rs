//! Named application type for projects that declare
//! `fn app() -> impl Application`.
//!
//! The JNI entries need a type they can name, and `Application`
//! has an `async fn`, so it cannot be a trait object itself.
//! `on_init` is not forwarded: only `run_async` calls it.

// Unused when the project exposes its own `App`.
#![allow(dead_code)]

use std::io;
use std::time::Duration;

use kairux::app::{AppConfig, Application};
use kairux::material::MaterialTheme;
use kairux::runtime::{FocusCommand, ServiceRegistry, TickOutcome};
use kairux::widgets::BuildContext;
use kairux::{ButtonId, VectorRasterMode, View};

/// Object-safe mirror of `Application`.
trait DynApplication {
    fn config(&self) -> io::Result<AppConfig>;
    fn build(&self, theme: &MaterialTheme) -> View;
    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View;
    fn tick(&mut self, elapsed: Duration) -> TickOutcome;
    fn wants_periodic_ticks(&self) -> bool;
    fn on_click(&mut self, id: ButtonId);
    fn vector_raster_mode(&self) -> Option<VectorRasterMode>;
    fn save_reload_state(&self) -> Option<Vec<u8>>;
    fn restore_reload_state(&mut self, bytes: &[u8]);
    fn live_value(&self, name: &str) -> Option<String>;
    fn services(&self, registry: &mut ServiceRegistry);
    fn on_back(&mut self) -> bool;
    fn take_focus_command(&mut self) -> Option<FocusCommand>;
    fn on_pause(&mut self);
    fn on_resume(&mut self);
    fn on_terminate(&mut self);
}

impl<A: Application> DynApplication for A {
    fn config(&self) -> io::Result<AppConfig> {
        Application::config(self)
    }

    fn build(&self, theme: &MaterialTheme) -> View {
        Application::build(self, theme)
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        Application::build_with_context(self, theme, ctx)
    }

    fn tick(&mut self, elapsed: Duration) -> TickOutcome {
        Application::tick(self, elapsed)
    }

    fn wants_periodic_ticks(&self) -> bool {
        Application::wants_periodic_ticks(self)
    }

    fn on_click(&mut self, id: ButtonId) {
        Application::on_click(self, id)
    }

    fn vector_raster_mode(&self) -> Option<VectorRasterMode> {
        Application::vector_raster_mode(self)
    }

    fn save_reload_state(&self) -> Option<Vec<u8>> {
        Application::save_reload_state(self)
    }

    fn restore_reload_state(&mut self, bytes: &[u8]) {
        Application::restore_reload_state(self, bytes)
    }

    fn live_value(&self, name: &str) -> Option<String> {
        Application::live_value(self, name)
    }

    fn services(&self, registry: &mut ServiceRegistry) {
        Application::services(self, registry)
    }

    fn on_back(&mut self) -> bool {
        Application::on_back(self)
    }

    fn take_focus_command(&mut self) -> Option<FocusCommand> {
        Application::take_focus_command(self)
    }

    fn on_pause(&mut self) {
        Application::on_pause(self)
    }

    fn on_resume(&mut self) {
        Application::on_resume(self)
    }

    fn on_terminate(&mut self) {
        Application::on_terminate(self)
    }
}

/// Any application behind one concrete type.
pub(crate) struct AnyApp(Box<dyn DynApplication>);

impl AnyApp {
    pub(crate) fn new(app: impl Application + 'static) -> Self {
        Self(Box::new(app))
    }
}

impl Application for AnyApp {
    fn config(&self) -> io::Result<AppConfig> {
        self.0.config()
    }

    fn build(&self, theme: &MaterialTheme) -> View {
        self.0.build(theme)
    }

    fn build_with_context(&self, theme: &MaterialTheme, ctx: &mut BuildContext) -> View {
        self.0.build_with_context(theme, ctx)
    }

    fn tick(&mut self, elapsed: Duration) -> TickOutcome {
        self.0.tick(elapsed)
    }

    fn wants_periodic_ticks(&self) -> bool {
        self.0.wants_periodic_ticks()
    }

    fn on_click(&mut self, id: ButtonId) {
        self.0.on_click(id)
    }

    fn vector_raster_mode(&self) -> Option<VectorRasterMode> {
        self.0.vector_raster_mode()
    }

    fn save_reload_state(&self) -> Option<Vec<u8>> {
        self.0.save_reload_state()
    }

    fn restore_reload_state(&mut self, bytes: &[u8]) {
        self.0.restore_reload_state(bytes)
    }

    fn live_value(&self, name: &str) -> Option<String> {
        self.0.live_value(name)
    }

    fn services(&self, registry: &mut ServiceRegistry) {
        self.0.services(registry)
    }

    fn on_back(&mut self) -> bool {
        self.0.on_back()
    }

    fn take_focus_command(&mut self) -> Option<FocusCommand> {
        self.0.take_focus_command()
    }

    fn on_pause(&mut self) {
        self.0.on_pause()
    }

    fn on_resume(&mut self) {
        self.0.on_resume()
    }

    fn on_terminate(&mut self) {
        self.0.on_terminate()
    }
}
