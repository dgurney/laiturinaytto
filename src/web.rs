use crate::{App, controls::Tab, demo, machine::Display};
use eframe::egui;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub async fn start(canvas: web_sys::HtmlCanvasElement) -> Result<(), JsValue> {
    eframe::WebRunner::new()
        .start(
            canvas,
            eframe::WebOptions::default(),
            Box::new(|cc| Ok(Box::new(App::from_context(cc, true)))),
        )
        .await
}

impl App {
    pub(super) fn handle_input(&mut self, ctx: &egui::Context) {
        let Some(file) = ctx.input(|i| i.raw.dropped_files.first().cloned()) else {
            return;
        };
        let Some(bytes) = file.bytes else {
            return;
        };
        self.demo = None;
        let extension = file.name.rsplit('.').next().unwrap().to_ascii_lowercase();
        if matches!(extension.as_str(), "zip" | "hex" | "bin") {
            match demo::Firmware::read(&*bytes) {
                Ok(firmware) => {
                    self.start_demo(firmware);
                    self.controls = false;
                }
                Err(error) => {
                    self.demo_error = format!("Could not load {} ({error})", file.name);
                    self.controls = true;
                    self.tab = Tab::Demo;
                }
            }
        } else {
            let frame = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
                .map(|image| Display::from_image(image, self.appearance.info_left));
            self.show_image(frame, false);
        }
    }
}
