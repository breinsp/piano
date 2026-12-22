//! The spectrum panel: a live spectrum with peak labels and partial ticks over a scrolling
//! spectrogram. Self-contained: the editor feeds it the tapped samples and the engine's snapshot
//! and gives it a rectangle to draw into. The maths is in `spectrum.rs`.

use nih_plug_egui::egui::{self, Align2, Color32, ColorImage, FontId, Mesh, Pos2, Rect, Sense, Shape, Stroke, TextureHandle, TextureOptions, TextureWrapMode, Ui, Vec2};
use piano_engine::{Instrument, VisSnapshot};

use crate::spectrum::{self, Analyser, Peak, Trace, FLOOR_DB};

/// Lowest level drawn, dB.
const BOTTOM_DB: f32 = -120.0;
/// Levels the spectrogram's colours span, dB.
const GRAM_LOW_DB: f32 = -100.0;
/// Seconds the spectrogram shows.
const GRAM_SECONDS: f32 = 10.0;
/// Columns per second of the spectrogram, and so its texture's width.
const GRAM_RATE: f32 = 60.0;
const GRAM_WIDTH: usize = (GRAM_SECONDS * GRAM_RATE) as usize;
/// Frequency rows of the spectrogram's texture.
const GRAM_HEIGHT: usize = 256;
/// Peaks labelled at most.
const MAX_LABELS: usize = 8;
/// Peaks under this are not labelled.
const LABEL_FLOOR_DB: f32 = -90.0;
/// Keys whose partials are marked, the ones pressed last.
const MAX_MARKED_KEYS: usize = 4;
/// Partials marked per key.
const MARKED_PARTIALS: usize = 16;
const KEY_COLOURS: [Color32; MAX_MARKED_KEYS] =
    [Color32::from_rgb(90, 200, 255), Color32::from_rgb(255, 110, 200), Color32::from_rgb(150, 230, 90), Color32::from_rgb(255, 200, 70)];
const GRID_HZ: [f32; 10] = [20.0, 50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10_000.0, 20_000.0];
/// Room left of the plot for the level labels and under it for the frequency labels.
const LEFT_MARGIN: f32 = 34.0;
const BOTTOM_MARGIN: f32 = 14.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolution {
    Fast,
    Normal,
    Fine,
}

impl Resolution {
    pub fn size(self) -> usize {
        match self {
            Resolution::Fast => 4096,
            Resolution::Normal => 16_384,
            Resolution::Fine => 65_536,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Range {
    Full,
    Low,
    Mid,
}

impl Range {
    /// Lowest and highest frequency shown, Hz.
    pub fn hz(self) -> (f32, f32) {
        match self {
            Range::Full => (20.0, 20_000.0),
            Range::Low => (20.0, 500.0),
            Range::Mid => (200.0, 5000.0),
        }
    }

    /// From a name, as `MODAL_GRAND_SPECTRUM_RANGE` gives it: "full", "low" or "mid".
    pub fn from_name(name: &str) -> Option<Range> {
        match name.trim().to_ascii_lowercase().as_str() {
            "full" => Some(Range::Full),
            "low" => Some(Range::Low),
            "mid" => Some(Range::Mid),
            _ => None,
        }
    }
}

/// The logarithmic frequency axis of a plot: frequency `lo` at `x0`, `hi` at `x0 + width`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FreqAxis {
    pub lo: f32,
    pub hi: f32,
    pub x0: f32,
    pub width: f32,
}

impl FreqAxis {
    pub fn new(range: Range, x0: f32, width: f32) -> Self {
        let (lo, hi) = range.hz();
        FreqAxis { lo, hi, x0, width }
    }

    pub fn x(&self, hz: f32) -> f32 {
        self.x0 + self.width * (hz / self.lo).ln() / (self.hi / self.lo).ln()
    }

    pub fn hz(&self, x: f32) -> f32 {
        self.lo * ((x - self.x0) / self.width * (self.hi / self.lo).ln()).exp()
    }

    pub fn contains(&self, hz: f32) -> bool {
        hz >= self.lo && hz <= self.hi
    }
}

/// How many rows below its own place a label may move to clear a stronger one.
const LABEL_SHIFTS: usize = 3;

/// Where the label rectangles, strongest peak first, get drawn: at their own place if that
/// overlaps no stronger label already placed, else up to `LABEL_SHIFTS` rows lower, inside
/// `bounds`. A label with no free place is not drawn.
pub fn place_labels(rects: &[Rect], bounds: Rect) -> Vec<Option<Rect>> {
    let mut placed: Vec<Rect> = Vec::new();
    rects
        .iter()
        .map(|r| {
            let spot = (0..=LABEL_SHIFTS)
                .map(|row| r.translate(Vec2::new(0.0, row as f32 * r.height())))
                .take_while(|c| c.max.y <= bounds.max.y)
                .find(|c| !placed.iter().any(|p| overlap(*p, *c)));
            if let Some(c) = spot {
                placed.push(c);
            }
            spot
        })
        .collect()
}

/// Whether two rectangles share more than an edge.
fn overlap(a: Rect, b: Rect) -> bool {
    a.min.x < b.max.x && b.min.x < a.max.x && a.min.y < b.max.y && b.min.y < a.max.y
}

/// What the engine plays for a key: its fundamental from the instrument's equal-tempered
/// frequency, the A4 and the stretch tuning, and its inharmonicity at the tension that gives that
/// fundamental, as the engine's tables compute them.
pub struct KeyTuning {
    instrument: Instrument,
    stretch_cents: [f64; 88],
}

impl KeyTuning {
    pub fn new() -> Self {
        let instrument = Instrument::concert_grand();
        let stretch_cents = instrument.stretch_cents();
        KeyTuning { instrument, stretch_cents }
    }

    /// Frequencies of partials 1 to `count` of key `key` (0 = A0) at `a4` Hz and stretch amount
    /// `stretch` (1 = the instrument's own).
    pub fn partials(&self, key: usize, a4: f32, stretch: f32, count: usize) -> Vec<f32> {
        let nd = &self.instrument.notes[key];
        let f1 = nd.et_freq * (a4 as f64 / 440.0) * 2f64.powf(self.stretch_cents[key] * stretch as f64 / 1200.0);
        // B·T depends only on the wire; the tension follows from the fundamental.
        let bt = nd.inharmonicity * nd.tension;
        let tension = 4.0 * nd.length * nd.length * f1 * f1 * nd.mu - bt;
        let b = bt / tension;
        let f0 = f1 / (1.0 + b).sqrt();
        spectrum::partials(f0 as f32, b as f32, count)
    }
}

impl Default for KeyTuning {
    fn default() -> Self {
        Self::new()
    }
}

/// The spectrogram's texture and where its next column goes.
struct Spectrogram {
    texture: Option<TextureHandle>,
    /// Column the next update writes; the oldest column is the one after it.
    next: usize,
    /// Columns owed for samples that arrived, fractional.
    due: f32,
    clear: bool,
    rows: Vec<f32>,
    column: ColorImage,
}

/// The panel's state, kept between frames.
pub struct SpectrumPanel {
    pub resolution: Resolution,
    pub range: Range,
    pub hold: bool,
    pub freeze: bool,
    pub show_partials: bool,
    analyser: Analyser,
    trace: Trace,
    /// Samples taken since the last update, and their rate.
    fresh: usize,
    rate: f32,
    spectrum: Vec<f32>,
    peaks: Vec<Peak>,
    columns: Vec<f32>,
    /// The range the traces and peaks were made for.
    shown_range: Range,
    /// Keys down, in the order they went down.
    held: Vec<usize>,
    tuning: KeyTuning,
    gram: Spectrogram,
}

impl SpectrumPanel {
    pub fn new() -> Self {
        SpectrumPanel {
            resolution: Resolution::Normal,
            range: Range::Full,
            hold: true,
            freeze: false,
            show_partials: true,
            analyser: Analyser::new(),
            trace: Trace::new(0),
            fresh: 0,
            rate: 0.0,
            spectrum: Vec::new(),
            peaks: Vec::new(),
            columns: Vec::new(),
            shown_range: Range::Full,
            held: Vec::new(),
            tuning: KeyTuning::new(),
            gram: Spectrogram { texture: None, next: 0, due: 0.0, clear: true, rows: vec![FLOOR_DB; GRAM_HEIGHT], column: ColorImage::new([1, GRAM_HEIGHT], Color32::BLACK) },
        }
    }

    /// The traces of the spectrum: level and peak hold per pixel column.
    pub fn trace(&self) -> &Trace {
        &self.trace
    }

    /// Samples from the tap at `rate`. While frozen they are dropped.
    pub fn feed(&mut self, samples: &[f32], rate: f32) {
        if self.freeze || samples.is_empty() || rate <= 0.0 {
            return;
        }
        if rate != self.rate {
            // A new host rate: what was there belongs to another axis.
            self.rate = rate;
            self.trace = Trace::new(self.trace.level.len());
            self.gram.clear = true;
        }
        self.analyser.push(samples);
        self.fresh += samples.len();
    }

    /// Recompute the spectrum, the traces for a plot `columns` pixels wide, the peaks and the
    /// spectrogram's due columns from the samples fed since the last update. When the width or
    /// the range changed, the traces and peaks are first redrawn from the stored spectrum, so a
    /// frozen spectrum can be zoomed. Otherwise nothing changes while frozen or when no sample
    /// came.
    pub fn update(&mut self, columns: usize) {
        if self.trace.level.len() != columns || self.shown_range != self.range {
            self.shown_range = self.range;
            self.redraw(columns);
        }
        if self.freeze || self.fresh == 0 || self.rate <= 0.0 {
            return;
        }
        let dt = self.fresh as f32 / self.rate;
        self.fresh = 0;
        if self.analyser.size() != self.resolution.size() {
            self.analyser.set_size(self.resolution.size());
        }
        self.spectrum.clear();
        self.spectrum.extend_from_slice(self.analyser.spectrum());
        let (lo, hi) = self.range.hz();
        self.view_columns(columns);
        self.trace.update(&self.columns, dt);
        if !self.hold {
            self.trace.clear_hold();
        }
        self.find_peaks();
        self.gram.due = (self.gram.due + dt * GRAM_RATE).min(GRAM_WIDTH as f32);
        spectrum::columns_into(&self.spectrum, self.rate, lo, hi, &mut self.gram.rows);
    }

    /// Traces and peaks for a new width or range, from the stored spectrum, without any fall;
    /// the hold starts again from the same levels. Empty traces when nothing is stored yet.
    fn redraw(&mut self, columns: usize) {
        self.trace = Trace::new(columns);
        self.peaks.clear();
        if self.spectrum.is_empty() || self.rate <= 0.0 {
            return;
        }
        self.view_columns(columns);
        self.trace.level.copy_from_slice(&self.columns);
        if self.hold {
            self.trace.hold.copy_from_slice(&self.columns);
        }
        self.find_peaks();
    }

    /// The stored spectrum as `columns` pixel columns of the current range.
    fn view_columns(&mut self, columns: usize) {
        let (lo, hi) = self.range.hz();
        self.columns.resize(columns, FLOOR_DB);
        spectrum::columns_into(&self.spectrum, self.rate, lo, hi, &mut self.columns);
    }

    /// The strongest peaks of the stored spectrum inside the current range.
    fn find_peaks(&mut self) {
        let (lo, hi) = self.range.hz();
        self.peaks = spectrum::peaks_between(&self.spectrum, self.rate, LABEL_FLOOR_DB, MAX_LABELS, lo, hi);
        // The refinement can move a peak on the edge just outside.
        self.peaks.retain(|p| p.hz >= lo && p.hz <= hi);
    }

    /// Forget all sound heard so far: the analyser's history, the stored spectrum, the traces,
    /// the peaks and the spectrogram. The settings stay.
    pub fn reset(&mut self) {
        let size = self.analyser.size();
        self.analyser = Analyser::new();
        self.analyser.set_size(size);
        self.fresh = 0;
        self.spectrum.clear();
        self.peaks.clear();
        self.trace = Trace::new(self.trace.level.len());
        self.gram.rows.fill(FLOOR_DB);
        self.gram.due = 0.0;
        self.gram.clear = true;
    }

    /// Follow which keys are down, from the engine's snapshot.
    pub fn follow_keys(&mut self, snap: &VisSnapshot) {
        for (k, pos) in snap.key_pos.iter().enumerate() {
            let down = *pos > 0.5;
            let known = self.held.iter().position(|h| *h == k);
            match (down, known) {
                (true, None) => self.held.push(k),
                (false, Some(i)) => {
                    self.held.remove(i);
                }
                _ => {}
            }
        }
    }

    /// Keys whose partials are marked, oldest first: at most the four pressed last.
    pub fn marked_keys(&self) -> &[usize] {
        &self.held[self.held.len().saturating_sub(MAX_MARKED_KEYS)..]
    }

    /// The tick positions for key `key`: its partials 1 to 16.
    pub fn ticks(&self, key: usize, a4: f32, stretch: f32) -> Vec<f32> {
        self.tuning.partials(key, a4, stretch, MARKED_PARTIALS)
    }

    fn set_range(&mut self, range: Range) {
        if range != self.range {
            // The traces and peaks follow in the next update; the spectrogram starts again.
            self.range = range;
            self.gram.clear = true;
        }
    }
}

impl Default for SpectrumPanel {
    fn default() -> Self {
        Self::new()
    }
}

/// Colour of level `db` in the spectrogram: dark at -100 dB, bright at 0 dB.
fn heat(db: f32) -> Color32 {
    let t = ((db - GRAM_LOW_DB) / -GRAM_LOW_DB).clamp(0.0, 1.0);
    // Black, deep blue, purple, orange, yellow, white.
    const STOPS: [(f32, [f32; 3]); 6] =
        [(0.0, [0.0, 0.0, 0.0]), (0.25, [20.0, 10.0, 90.0]), (0.5, [130.0, 20.0, 130.0]), (0.7, [230.0, 90.0, 30.0]), (0.88, [250.0, 210.0, 40.0]), (1.0, [255.0, 255.0, 230.0])];
    let i = STOPS.iter().position(|s| s.0 >= t).unwrap_or(STOPS.len() - 1).max(1);
    let (a, b) = (STOPS[i - 1], STOPS[i]);
    let u = (t - a.0) / (b.0 - a.0);
    let c = |j: usize| (a.1[j] + (b.1[j] - a.1[j]) * u) as u8;
    Color32::from_rgb(c(0), c(1), c(2))
}

fn y_of(db: f32, plot: Rect) -> f32 {
    let t = (db.clamp(BOTTOM_DB, 0.0) - 0.0) / BOTTOM_DB;
    plot.min.y + t * plot.height()
}

/// `v` moved into `lo..=hi`; when the span is empty (a label wider than the plot), `lo` wins.
fn keep_within(v: f32, lo: f32, hi: f32) -> f32 {
    v.min(hi).max(lo)
}

fn hz_text(hz: f32) -> String {
    if hz >= 1000.0 {
        format!("{}k", hz / 1000.0)
    } else {
        format!("{hz}")
    }
}

/// The controls, the spectrum and the spectrogram in `rect`. `a4` and `stretch` are the tuning
/// parameters, for the partial ticks.
pub fn show(ui: &mut Ui, rect: Rect, panel: &mut SpectrumPanel, a4: f32, stretch: f32) {
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)));
    let ui = &mut ui;
    controls(ui, panel);
    let rest = Rect::from_min_max(egui::pos2(rect.min.x, ui.cursor().min.y + 2.0), rect.max);
    let split = rest.min.y + 0.6 * rest.height();
    let plot_area = Rect::from_min_max(rest.min, egui::pos2(rest.max.x, split));
    let gram_area = Rect::from_min_max(egui::pos2(rest.min.x, split + 4.0), rest.max);
    let plot = Rect::from_min_max(egui::pos2(plot_area.min.x + LEFT_MARGIN, plot_area.min.y), egui::pos2(plot_area.max.x - 4.0, plot_area.max.y - BOTTOM_MARGIN));
    let gram = Rect::from_min_max(egui::pos2(plot.min.x, gram_area.min.y), egui::pos2(plot.max.x, gram_area.max.y));
    if plot.width() < 20.0 || plot.height() < 20.0 {
        return;
    }
    panel.update(plot.width().round() as usize);
    let axis = FreqAxis::new(panel.range, plot.min.x, plot.width());
    draw_plot(ui, panel, plot, &axis, a4, stretch);
    if gram.height() > 8.0 {
        draw_spectrogram(ui, panel, gram);
    }
}

fn controls(ui: &mut Ui, panel: &mut SpectrumPanel) {
    ui.horizontal_wrapped(|ui| {
        ui.label("Resolution");
        for (r, name) in [(Resolution::Fast, "Fast"), (Resolution::Normal, "Normal"), (Resolution::Fine, "Fine")] {
            ui.selectable_value(&mut panel.resolution, r, name).on_hover_text(format!("{} samples", r.size()));
        }
        ui.separator();
        ui.label("Range");
        let mut range = panel.range;
        for (r, name) in [(Range::Full, "Full"), (Range::Low, "Low"), (Range::Mid, "Mid")] {
            let (lo, hi) = r.hz();
            ui.selectable_value(&mut range, r, name).on_hover_text(format!("{} to {} Hz", hz_text(lo), hz_text(hi)));
        }
        panel.set_range(range);
        ui.separator();
        if ui.selectable_label(panel.hold, "Hold").on_hover_text("Peak hold; turning it off clears it").clicked() {
            panel.hold = !panel.hold;
            if !panel.hold {
                panel.trace.clear_hold();
            }
        }
        if ui.selectable_label(panel.freeze, "Freeze").clicked() {
            panel.freeze = !panel.freeze;
        }
        if ui.selectable_label(panel.show_partials, "Partials").on_hover_text("Ticks at the partials of the keys held").clicked() {
            panel.show_partials = !panel.show_partials;
        }
    });
}

fn draw_plot(ui: &mut Ui, panel: &SpectrumPanel, plot: Rect, axis: &FreqAxis, a4: f32, stretch: f32) {
    let painter = ui.painter_at(plot.expand2(Vec2::new(LEFT_MARGIN, BOTTOM_MARGIN)));
    let visuals = ui.visuals().clone();
    let grid = Stroke::new(1.0, visuals.widgets.noninteractive.bg_stroke.color);
    let text = visuals.weak_text_color();
    let small = FontId::proportional(10.0);
    painter.rect_filled(plot, 0.0, visuals.extreme_bg_color);

    // Level grid every 20 dB, frequency grid at 1, 2, 5 steps.
    for i in 0..=6 {
        let db = -20.0 * i as f32;
        let y = y_of(db, plot);
        painter.line_segment([egui::pos2(plot.min.x, y), egui::pos2(plot.max.x, y)], grid);
        let label = if i == 0 { "0 dB".to_owned() } else { format!("{db:.0}") };
        painter.text(egui::pos2(plot.min.x - 3.0, y), Align2::RIGHT_CENTER, label, small.clone(), text);
    }
    for hz in GRID_HZ.iter().filter(|h| axis.contains(**h)) {
        let x = axis.x(*hz);
        painter.line_segment([egui::pos2(x, plot.min.y), egui::pos2(x, plot.max.y)], grid);
        let align = if x - plot.min.x < 8.0 { Align2::LEFT_TOP } else if plot.max.x - x < 8.0 { Align2::RIGHT_TOP } else { Align2::CENTER_TOP };
        painter.text(egui::pos2(x, plot.max.y + 1.0), align, hz_text(*hz), small.clone(), text);
    }

    // The trace as a filled curve, the hold as a thin line.
    let fill = Color32::from_rgba_unmultiplied(232, 160, 64, 110);
    let line = Color32::from_rgb(232, 160, 64);
    let trace = panel.trace();
    let mut mesh = Mesh::default();
    let mut outline = Vec::with_capacity(trace.level.len());
    for (i, db) in trace.level.iter().enumerate() {
        let x = plot.min.x + i as f32 + 0.5;
        let y = y_of(*db, plot);
        let base = mesh.vertices.len() as u32;
        mesh.colored_vertex(egui::pos2(x, y), fill);
        mesh.colored_vertex(egui::pos2(x, plot.max.y), fill);
        if i > 0 {
            mesh.add_triangle(base - 2, base - 1, base);
            mesh.add_triangle(base - 1, base, base + 1);
        }
        outline.push(egui::pos2(x, y));
    }
    painter.add(Shape::mesh(mesh));
    painter.add(Shape::line(outline, Stroke::new(1.0, line)));
    if panel.hold {
        let hold: Vec<Pos2> = trace.hold.iter().enumerate().map(|(i, db)| egui::pos2(plot.min.x + i as f32 + 0.5, y_of(*db, plot))).collect();
        painter.add(Shape::line(hold, Stroke::new(1.0, visuals.strong_text_color().gamma_multiply(0.7))));
    }

    // Partial ticks along the top edge, a colour per key.
    if panel.show_partials {
        for (c, key) in panel.marked_keys().iter().enumerate() {
            let colour = KEY_COLOURS[c % KEY_COLOURS.len()];
            for (n, hz) in panel.ticks(*key, a4, stretch).iter().enumerate() {
                if axis.contains(*hz) {
                    let x = axis.x(*hz);
                    let len = if n == 0 { 14.0 } else { 9.0 };
                    painter.line_segment([egui::pos2(x, plot.min.y), egui::pos2(x, plot.min.y + len)], Stroke::new(2.0, colour));
                }
            }
            let (name, _) = spectrum::note_name(panel.ticks(*key, a4, stretch)[0]);
            painter.text(egui::pos2(plot.max.x - 4.0 - 34.0 * (panel.marked_keys().len() - 1 - c) as f32, plot.min.y + 16.0), Align2::RIGHT_TOP, name, small.clone(), colour);
        }
    }

    // Labels on the strongest peaks, a weaker one moved down below the stronger ones it would
    // overlap, or left out if there is no room.
    let label_font = FontId::proportional(11.0);
    let galleys: Vec<_> = panel
        .peaks
        .iter()
        .map(|p| {
            let (name, cents) = spectrum::note_name(p.hz);
            let s = format!("{:.1} Hz  {name} {cents:+}  {:.0} dB", p.hz, p.db);
            painter.layout_no_wrap(s, label_font.clone(), visuals.strong_text_color())
        })
        .collect();
    let rects: Vec<Rect> = panel
        .peaks
        .iter()
        .zip(&galleys)
        .map(|(p, g)| {
            let size = g.size() + Vec2::new(6.0, 2.0);
            let x = keep_within(axis.x(p.hz) - 0.5 * size.x, plot.min.x, plot.max.x - size.x);
            let y = keep_within(y_of(p.db, plot) - size.y - 4.0, plot.min.y + 16.0, plot.max.y - size.y);
            Rect::from_min_size(egui::pos2(x, y), size)
        })
        .collect();
    let label_area = Rect::from_min_max(egui::pos2(plot.min.x, plot.min.y + 16.0), plot.max);
    for ((p, g), spot) in panel.peaks.iter().zip(galleys).zip(place_labels(&rects, label_area)) {
        if let Some(r) = spot {
            // A thin leader from the label down to its peak.
            let peak = egui::pos2(axis.x(p.hz), y_of(p.db, plot));
            let foot = egui::pos2(keep_within(peak.x, r.min.x, r.max.x), r.max.y);
            if foot.y < peak.y {
                painter.line_segment([foot, peak], Stroke::new(1.0, visuals.weak_text_color()));
            }
            painter.rect_filled(r, 2.0, visuals.extreme_bg_color.gamma_multiply(0.85));
            painter.galley(r.min + Vec2::new(3.0, 1.0), g, visuals.strong_text_color());
        }
    }

    // The pointer: a vertical line and a readout.
    let response = ui.interact(plot, ui.id().with("spectrum-plot"), Sense::hover());
    if let Some(p) = response.hover_pos() {
        let hz = axis.hz(p.x);
        let col = ((p.x - plot.min.x) as usize).min(trace.level.len().saturating_sub(1));
        let level = trace.level.get(col).copied().unwrap_or(FLOOR_DB);
        painter.line_segment([egui::pos2(p.x, plot.min.y), egui::pos2(p.x, plot.max.y)], Stroke::new(1.0, visuals.text_color()));
        let (name, cents) = spectrum::note_name(hz);
        let s = format!("{hz:.1} Hz  {name} {cents:+}  {level:.1} dB");
        let align = if p.x > plot.center().x { Align2::RIGHT_BOTTOM } else { Align2::LEFT_BOTTOM };
        let at = egui::pos2(if p.x > plot.center().x { p.x - 4.0 } else { p.x + 4.0 }, plot.max.y - 3.0);
        let g = painter.layout_no_wrap(s, label_font, visuals.text_color());
        let r = align.anchor_size(at, g.size()).expand(2.0);
        painter.rect_filled(r, 2.0, visuals.extreme_bg_color);
        painter.galley(r.min + Vec2::splat(2.0), g, visuals.text_color());
    }
}

/// The texture coordinates that put the oldest column at the left. The texture repeats, so they
/// start at column `next`. Both edges sit on texel centres, from the oldest column's centre to the
/// newest one's, so linear filtering never blends the newest column into the oldest at the seam.
fn gram_uv(next: usize) -> Rect {
    let w = GRAM_WIDTH as f32;
    let u0 = (next as f32 + 0.5) / w;
    // The same vertically, so the top row does not blend with the bottom one either.
    let v0 = 0.5 / GRAM_HEIGHT as f32;
    Rect::from_min_max(egui::pos2(u0, v0), egui::pos2(u0 + (w - 1.0) / w, 1.0 - v0))
}

fn draw_spectrogram(ui: &mut Ui, panel: &mut SpectrumPanel, rect: Rect) {
    let gram = &mut panel.gram;
    let options = TextureOptions { wrap_mode: TextureWrapMode::Repeat, ..TextureOptions::LINEAR };
    let texture = gram.texture.get_or_insert_with(|| ui.ctx().load_texture("modal-grand-spectrogram", ColorImage::new([GRAM_WIDTH, GRAM_HEIGHT], Color32::BLACK), options));
    if gram.clear {
        texture.set(ColorImage::new([GRAM_WIDTH, GRAM_HEIGHT], Color32::BLACK), options);
        gram.clear = false;
        gram.next = 0;
    }
    // New columns for the samples that came: the same analysis repeated if more than one is due.
    if !panel.freeze {
        // Low frequencies at the bottom: row 0 of the image is the top.
        for (i, db) in gram.rows.iter().enumerate() {
            gram.column.pixels[GRAM_HEIGHT - 1 - i] = heat(*db);
        }
        while gram.due >= 1.0 {
            texture.set_partial([gram.next, 0], gram.column.clone(), options);
            gram.next = (gram.next + 1) % GRAM_WIDTH;
            gram.due -= 1.0;
        }
    }
    ui.painter().image(texture.id(), rect, gram_uv(gram.next), Color32::WHITE);
    let visuals = ui.visuals();
    ui.painter().rect_stroke(rect, 0.0, Stroke::new(1.0, visuals.widgets.noninteractive.bg_stroke.color), egui::StrokeKind::Inside);
    let axis = FreqAxis::new(panel.range, rect.min.y, rect.height());
    let small = FontId::proportional(10.0);
    for hz in GRID_HZ.iter().filter(|h| axis.contains(**h)) {
        // The vertical axis runs upwards.
        let y = rect.max.y - (axis.x(*hz) - rect.min.y);
        ui.painter().text(egui::pos2(rect.min.x - 3.0, y), Align2::RIGHT_CENTER, hz_text(*hz), small.clone(), visuals.weak_text_color());
    }
    ui.painter().text(egui::pos2(rect.max.x - 3.0, rect.max.y - 2.0), Align2::RIGHT_BOTTOM, format!("{GRAM_SECONDS:.0} s"), small, visuals.weak_text_color());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixels_and_frequencies_map_both_ways_for_every_range() {
        for range in [Range::Full, Range::Low, Range::Mid] {
            let a = FreqAxis::new(range, 40.0, 500.0);
            let (lo, hi) = range.hz();
            assert!((a.x(lo) - 40.0).abs() < 1.0e-3);
            assert!((a.x(hi) - 540.0).abs() < 1.0e-3);
            // Equal ratios are equal distances.
            let mid = (lo * hi).sqrt();
            assert!((a.x(mid) - 290.0).abs() < 1.0e-2, "{range:?}");
            for x in [40.0f32, 77.0, 290.0, 401.5, 540.0] {
                assert!((a.x(a.hz(x)) - x).abs() < 1.0e-2, "{range:?} at {x}");
            }
        }
        // In the low range 40 Hz and 60 Hz lie well apart on a 500-pixel plot.
        let low = FreqAxis::new(Range::Low, 0.0, 500.0);
        assert!(low.x(60.0) - low.x(40.0) > 50.0);
    }

    #[test]
    fn a_label_wider_than_the_plot_does_not_panic() {
        assert_eq!(keep_within(50.0, 100.0, 60.0), 100.0);
        assert_eq!(keep_within(50.0, 0.0, 60.0), 50.0);
        assert_eq!(keep_within(70.0, 0.0, 60.0), 60.0);
    }

    #[test]
    fn a_weaker_label_moves_below_a_stronger_one_or_is_dropped() {
        let r = |x: f32, y: f32| Rect::from_min_size(egui::pos2(x, y), Vec2::new(100.0, 14.0));
        let bounds = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(600.0, 100.0));
        // Strongest first. The second overlaps the first and moves down a row; the fourth
        // overlaps the first two rows and moves down again; the fifth would need a fourth row
        // and is dropped, as is anything that would leave the plot.
        let placed = place_labels(&[r(100.0, 50.0), r(150.0, 50.0), r(300.0, 50.0), r(120.0, 52.0), r(130.0, 50.0), r(320.0, 90.0)], bounds);
        let ys: Vec<Option<f32>> = placed.iter().map(|p| p.map(|r| r.min.y)).collect();
        assert_eq!(ys, vec![Some(50.0), Some(64.0), Some(50.0), Some(80.0), None, None]);
        // Nothing drawn overlaps anything else drawn.
        let drawn: Vec<Rect> = placed.iter().flatten().copied().collect();
        for (i, a) in drawn.iter().enumerate() {
            for b in &drawn[i + 1..] {
                assert!(!overlap(*a, *b), "{a:?} overlaps {b:?}");
            }
        }
    }

    #[test]
    fn the_ticks_of_c4_start_at_its_fundamental_and_stretch() {
        let t = KeyTuning::new();
        let key = 39;
        let ticks = t.partials(key, 440.0, 0.0, 16);
        // Without stretch tuning C4 is at its equal-tempered 261.63 Hz.
        assert!((ticks[0] - 261.626).abs() < 0.01, "{}", ticks[0]);
        for n in 1..16 {
            let ratio = ticks[n] / ticks[0] / (n + 1) as f32;
            let before = ticks[n - 1] / ticks[0] / n as f32;
            assert!(ratio > before, "partial {} is sharper than the one before", n + 1);
        }
        assert!(ticks[15] / ticks[0] > 16.0 * 1.001, "the 16th partial is noticeably sharp: {}", ticks[15] / ticks[0]);
        // C4 lies in the octave the stretch is anchored on, so stretch tuning leaves it; a key two
        // octaves up moves sharp by the instrument's stretch. A4 moves every key.
        assert_eq!(t.partials(key, 440.0, 1.0, 1)[0], ticks[0]);
        let (plain, stretched) = (t.partials(key + 24, 440.0, 0.0, 1)[0], t.partials(key + 24, 440.0, 1.0, 1)[0]);
        assert!(stretched > plain && stretched / plain < 1.01, "{plain} {stretched}");
        assert!((t.partials(key, 442.0, 0.0, 1)[0] / ticks[0] - 442.0 / 440.0).abs() < 1.0e-5);
    }

    #[test]
    fn freeze_leaves_the_traces_untouched_while_samples_keep_arriving() {
        let mut p = SpectrumPanel::new();
        let rate = 48_000.0;
        let tone: Vec<f32> = (0..20_000).map(|i| (2.0 * std::f32::consts::PI * 440.0 * i as f32 / rate).sin() * 0.5).collect();
        p.feed(&tone, rate);
        p.update(400);
        let before = (p.trace().level.clone(), p.trace().hold.clone());
        assert!(before.0.iter().any(|v| *v > -20.0), "the tone shows");
        p.freeze = true;
        let silence = vec![0.0f32; 48_000];
        for _ in 0..5 {
            p.feed(&silence, rate);
            p.update(400);
        }
        assert_eq!((p.trace().level.clone(), p.trace().hold.clone()), before);
        p.freeze = false;
        p.feed(&silence, rate);
        p.update(400);
        assert_ne!(p.trace().level, before.0, "unfrozen, the trace falls again");
    }

    fn tones(rate: f32, parts: &[(f32, f32)]) -> Vec<f32> {
        let tau = 2.0 * std::f32::consts::PI;
        (0..65_536).map(|i| parts.iter().map(|(hz, a)| a * (tau * hz * i as f32 / rate).sin()).sum()).collect()
    }

    fn frozen_panel() -> SpectrumPanel {
        let rate = 48_000.0;
        let mut p = SpectrumPanel::new();
        // Tones inside the Low range and above it.
        p.feed(&tones(rate, &[(130.8, 0.1), (261.6, 0.1), (1000.0, 0.1), (3000.0, 0.1)]), rate);
        p.update(400);
        p.freeze = true;
        p
    }

    fn assert_shows_the_low_range(p: &SpectrumPanel, columns: usize) {
        let (lo, hi) = Range::Low.hz();
        assert_eq!(p.trace().level.len(), columns);
        assert!(p.trace().level.iter().any(|v| *v > -40.0), "the frozen spectrum shows in the new view");
        assert!(!p.peaks.is_empty(), "the peaks are found again");
        for peak in &p.peaks {
            assert!(peak.hz >= lo && peak.hz <= hi, "peak at {} Hz is outside the range", peak.hz);
        }
        assert!(p.peaks.iter().any(|q| (q.hz - 130.8).abs() < 1.0), "{:?}", p.peaks);
    }

    #[test]
    fn a_range_change_while_frozen_redraws_the_stored_spectrum() {
        let mut p = frozen_panel();
        p.set_range(Range::Low);
        p.update(400);
        assert_shows_the_low_range(&p, 400);
        // Still frozen: nothing falls.
        let before = p.trace().level.clone();
        p.feed(&vec![0.0; 48_000], 48_000.0);
        p.update(400);
        assert_eq!(p.trace().level, before);
    }

    #[test]
    fn a_resize_while_frozen_redraws_the_stored_spectrum() {
        let mut p = frozen_panel();
        p.set_range(Range::Low);
        p.update(400);
        p.update(250);
        assert_shows_the_low_range(&p, 250);
    }

    #[test]
    fn a_reset_forgets_the_sound_but_keeps_the_settings() {
        let mut p = frozen_panel();
        p.freeze = false;
        p.range = Range::Mid;
        p.hold = false;
        p.reset();
        assert!(p.peaks.is_empty());
        assert!(p.trace().level.iter().all(|v| *v <= FLOOR_DB));
        p.update(400);
        assert!(p.trace().level.iter().all(|v| *v <= FLOOR_DB), "nothing old comes back");
        assert_eq!((p.range, p.hold), (Range::Mid, false));
    }

    #[test]
    fn weak_tones_inside_the_range_are_labelled_beside_many_strong_ones_above_it() {
        let rate = 48_000.0;
        let mut parts: Vec<(f32, f32)> = (0..40).map(|i| (600.0 * 1.08f32.powi(i), 0.02)).collect();
        parts.extend([(110.0, 0.002), (220.0, 0.002), (330.0, 0.002)]);
        let mut p = SpectrumPanel::new();
        p.set_range(Range::Low);
        p.feed(&tones(rate, &parts), rate);
        p.update(400);
        for hz in [110.0, 220.0, 330.0] {
            assert!(p.peaks.iter().any(|q| (q.hz - hz).abs() < 1.0), "{hz} Hz labelled: {:?}", p.peaks);
        }
    }

    #[test]
    fn the_spectrogram_edges_sit_on_texel_centres_of_the_oldest_and_newest_columns() {
        let w = GRAM_WIDTH as f32;
        for next in [0usize, 1, 299, GRAM_WIDTH - 1] {
            let uv = gram_uv(next);
            let left = uv.min.x * w - 0.5;
            let right = uv.max.x * w - 0.5;
            assert!((left - next as f32).abs() < 1.0e-3, "left edge on the oldest column");
            let newest = ((next + GRAM_WIDTH - 1) % GRAM_WIDTH) as f32;
            assert!((right.rem_euclid(w) - newest).abs() < 1.0e-3, "right edge on the newest column: {right}");
            let h = GRAM_HEIGHT as f32;
            assert!((uv.min.y * h - 0.5).abs() < 1.0e-3 && (uv.max.y * h - (h - 0.5)).abs() < 1.0e-2, "rows on texel centres");
        }
    }

    #[test]
    fn a_tone_is_found_at_its_frequency_at_every_host_rate() {
        for rate in [44_100.0f32, 48_000.0, 96_000.0, 192_000.0] {
            let mut p = SpectrumPanel::new();
            let tone: Vec<f32> = (0..65_536).map(|i| (2.0 * std::f32::consts::PI * 261.63 * i as f32 / rate).sin() * 0.25).collect();
            p.feed(&tone, rate);
            p.update(400);
            let top = p.peaks.first().unwrap_or_else(|| panic!("a peak at {rate} Hz"));
            assert!((top.hz - 261.63).abs() < 0.5, "{rate} Hz: peak at {} Hz", top.hz);
            assert!((top.db - 20.0 * 0.25f32.log10()).abs() < 1.0, "{rate} Hz: level {} dB", top.db);
        }
    }

    #[test]
    fn the_keys_pressed_last_are_marked() {
        let mut p = SpectrumPanel::new();
        let mut snap = VisSnapshot::default();
        for k in [10usize, 20, 30, 40, 50] {
            snap.key_pos[k] = 1.0;
            p.follow_keys(&snap);
        }
        assert_eq!(p.marked_keys(), &[20, 30, 40, 50]);
        snap.key_pos[40] = 0.0;
        p.follow_keys(&snap);
        assert_eq!(p.marked_keys(), &[10, 20, 30, 50]);
    }
}
