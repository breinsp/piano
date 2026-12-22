//! Debugging aids, switched on by environment variables:
//! - `MODAL_GRAND_AUTOPLAY`: MIDI notes, comma-separated, struck at velocity 0.7 half a second
//!   after the editor opens, through the on-screen keyboard's path, and held until it closes.
//! - `MODAL_GRAND_UI_DUMP`: a file name; 2.5 s after the editor opens the whole editor as drawn is
//!   written there once as a PNG.
//! - `MODAL_GRAND_UI_DUMP_AFTER`: seconds to wait for that picture instead of the 2.5.
//! - `MODAL_GRAND_SPECTRUM_RANGE`: "full", "low" or "mid", the spectrum's range at start.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use nih_plug::nih_log;
use nih_plug_egui::egui;

use crate::spectrum_view::Range;

/// Seconds after opening when the autoplay notes are struck.
pub const AUTOPLAY_AFTER: f64 = 0.5;
/// Seconds after opening when the picture is taken, unless `Aids::dump_after` says otherwise.
pub const DUMP_AFTER: f64 = 2.5;
pub const AUTOPLAY_VELOCITY: f32 = 0.7;

/// MIDI note numbers from a comma-separated list; anything that is not a note is skipped.
pub fn parse_notes(list: &str) -> Vec<u8> {
    list.split(',').filter_map(|s| s.trim().parse::<u8>().ok()).filter(|n| *n < 128).collect()
}

/// What the aids do, and how far they got since the editor opened.
#[derive(Default)]
pub struct Aids {
    pub autoplay: Vec<u8>,
    pub dump: Option<PathBuf>,
    pub dump_after: Option<f64>,
    pub range: Option<Range>,
    /// egui's time of the first frame since the editor opened.
    opened: Option<f64>,
    played: bool,
    dumped: bool,
}

/// What a frame should do, from [`Aids::due`].
#[derive(Debug, Default, PartialEq)]
pub struct Due {
    pub strike: Vec<u8>,
    pub dump: Option<PathBuf>,
}

impl Aids {
    pub fn from_env() -> Self {
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        Aids {
            autoplay: var("MODAL_GRAND_AUTOPLAY").map(|v| parse_notes(&v)).unwrap_or_default(),
            dump: var("MODAL_GRAND_UI_DUMP").map(PathBuf::from),
            dump_after: var("MODAL_GRAND_UI_DUMP_AFTER").and_then(|v| v.trim().parse().ok()),
            range: var("MODAL_GRAND_SPECTRUM_RANGE").and_then(|v| Range::from_name(&v)),
            ..Aids::default()
        }
    }

    /// The editor opened (again): start the clock anew.
    pub fn on_open(&mut self) {
        self.opened = None;
        self.played = false;
        self.dumped = false;
    }

    /// What is due at egui time `now`; each aid happens once per opening.
    pub fn due(&mut self, now: f64) -> Due {
        let opened = *self.opened.get_or_insert(now);
        let mut due = Due::default();
        if !self.played && now - opened >= AUTOPLAY_AFTER {
            self.played = true;
            due.strike = self.autoplay.clone();
        }
        if !self.dumped && now - opened >= self.dump_after.unwrap_or(DUMP_AFTER) {
            self.dumped = true;
            due.dump = self.dump.clone();
        }
        due
    }
}

/// Write the whole editor as drawn this frame to `path` as a PNG: a paint callback on the topmost
/// layer, so that it runs after everything else is drawn, reads the framebuffer back.
pub fn dump_frame(ctx: &egui::Context, path: PathBuf) {
    let path = Arc::new(Mutex::new(Some(path)));
    let callback = egui_glow::CallbackFn::new(move |info, painter| {
        let Some(path) = path.lock().ok().and_then(|mut p| p.take()) else { return };
        let [w, h] = info.screen_size_px;
        let mut pixels = vec![0u8; w as usize * h as usize * 4];
        // SAFETY: a read of the bound framebuffer into a buffer of exactly its size.
        unsafe {
            use glow::HasContext;
            let gl = painter.gl();
            gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
            gl.read_pixels(0, 0, w as i32, h as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut pixels)));
        }
        match write_png(&path, w, h, &pixels) {
            Ok(()) => nih_log!("UI dump: wrote {} ({w} x {h})", path.display()),
            Err(e) => nih_log!("UI dump: could not write {}: {e}", path.display()),
        }
    });
    let layer = egui::LayerId::new(egui::Order::Debug, egui::Id::new("modal-grand-ui-dump"));
    ctx.layer_painter(layer).add(egui::PaintCallback { rect: ctx.screen_rect(), callback: Arc::new(callback) });
}

/// `pixels` are RGBA rows bottom first, as OpenGL reads them; the PNG gets them top first and
/// opaque.
fn write_png(path: &std::path::Path, w: u32, h: u32, pixels: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
    let row = w as usize * 4;
    let mut flipped = Vec::with_capacity(pixels.len());
    for r in pixels.chunks_exact(row).rev() {
        flipped.extend_from_slice(r);
    }
    for a in flipped.iter_mut().skip(3).step_by(4) {
        *a = 255;
    }
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut encoder = png::Encoder::new(file, w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header()?.write_image_data(&flipped)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_read_from_a_comma_separated_list() {
        assert_eq!(parse_notes("48,60, 64 ,67"), vec![48, 60, 64, 67]);
        assert_eq!(parse_notes("60,x,,200,61"), vec![60, 61]);
        assert!(parse_notes("").is_empty());
    }

    #[test]
    fn the_aids_happen_once_at_their_times_and_again_after_reopening() {
        let mut a = Aids { autoplay: vec![48, 60], dump: Some(PathBuf::from("ui/x.png")), ..Aids::default() };
        assert_eq!(a.due(10.0), Due::default(), "first frame: the clock starts");
        assert_eq!(a.due(10.4), Due::default());
        assert_eq!(a.due(10.5).strike, vec![48, 60]);
        assert_eq!(a.due(11.0), Due::default(), "struck once");
        assert_eq!(a.due(12.5).dump, Some(PathBuf::from("ui/x.png")));
        assert_eq!(a.due(20.0), Due::default(), "written once");
        a.on_open();
        assert_eq!(a.due(30.0), Due::default());
        assert_eq!(a.due(30.6).strike, vec![48, 60], "again after reopening");
    }

    #[test]
    fn the_picture_can_be_taken_later() {
        let mut a = Aids { dump: Some(PathBuf::from("x.png")), dump_after: Some(9.0), ..Aids::default() };
        assert_eq!(a.due(0.0), Due::default());
        assert_eq!(a.due(8.9).dump, None);
        assert_eq!(a.due(9.0).dump, Some(PathBuf::from("x.png")));
    }

    #[test]
    fn nothing_is_due_without_the_variables() {
        let mut a = Aids::default();
        assert_eq!(a.due(0.0), Due::default());
        assert_eq!(a.due(5.0), Due::default());
    }

    #[test]
    fn rows_are_flipped_and_made_opaque() {
        // Under the workspace's own target directory.
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target").join(format!("modal-grand-dump-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("t.png");
        // Two rows of one pixel, bottom row red, top row blue, both half transparent.
        write_png(&path, 1, 2, &[255, 0, 0, 128, 0, 0, 255, 128]).expect("written");
        let decoder = png::Decoder::new(std::fs::File::open(&path).expect("open"));
        let mut reader = decoder.read_info().expect("info");
        let mut buf = vec![0; reader.output_buffer_size()];
        reader.next_frame(&mut buf).expect("frame");
        assert_eq!(&buf[..8], &[0, 0, 255, 255, 255, 0, 0, 255]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
