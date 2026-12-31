//! Rust Blender — iPhone/desktop GUI entry point.
mod app;
mod ios;
mod node_canvas;
mod viewport;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: eframe::egui::ViewportBuilder::default().with_title("Rust Blender").with_inner_size([1280.0, 820.0]),
        ..Default::default()
    };
    eframe::run_native("Rust Blender", options, Box::new(|cc| Ok(Box::new(app::RbApp::new(cc)))))
}
