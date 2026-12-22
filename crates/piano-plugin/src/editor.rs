//! The editor: parameter panels, meters, pedals and a keyboard to play on, and a live spectrum in
//! the right part of the central panel (where the 3D view will come back as a second tab).

use std::any::Any;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use nih_plug::prelude::{Editor, GuiContext, Param, ParamSetter, ParentWindowHandle};
use nih_plug_egui::egui::{self, Align2, Color32, FontId, Key, Modifiers, Rect, RichText, Sense, Stroke, StrokeKind, Ui, Vec2};
use nih_plug_egui::resizable_window::ResizableWindow;
use nih_plug_egui::{create_egui_editor, widgets};
use piano_engine::VisSnapshot;

use crate::keyboard::{key_offset_for, Layout, FIRST_NOTE, LAST_NOTE};
use crate::links::{GuiLinks, Meters};
use crate::aids::{self, Aids};
use crate::params::ModalGrandParams;
use crate::spectrum_view::{self, SpectrumPanel};
use crate::NAME;

/// The one colour not taken from egui's dark theme: pressed keys, sounding strings.
const ACCENT: Color32 = Color32::from_rgb(232, 160, 64);
const RED: Color32 = Color32::from_rgb(220, 60, 60);
const AMBER: Color32 = Color32::from_rgb(230, 170, 40);
/// Height of the strip above the keys that shows the strings and dampers.
const STRIP: f32 = 26.0;
const MIN_KEYS_HEIGHT: f32 = 80.0;
const PEDAL_NAMES: [&str; 3] = ["Sustain", "Sostenuto", "Una corda"];
const RELEASE_VELOCITY: f32 = 0.5;

fn lock(gui: &Mutex<GuiLinks>) -> MutexGuard<'_, GuiLinks> {
    gui.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct EditorState {
    gui: Arc<Mutex<GuiLinks>>,
    snapshot: VisSnapshot,
    /// Note held by the mouse.
    mouse_note: Option<u8>,
    /// Notes held by computer keys, by key.
    typed: Vec<(egui::Key, u8)>,
    /// MIDI note of the Z key. Default 48 (C3). Always a C between 24 and 72.
    pub base_note: u8,
    /// Velocity of notes played from the computer keyboard, 0..1. Default 0.6.
    pub typed_velocity: f32,
    /// Pedals latched on by their buttons: sustain, sostenuto, una corda.
    pub latched: [bool; 3],
    /// The computer keyboard is QWERTZ: Y and Z swap.
    pub qwertz: bool,
    space_down: bool,
    /// Modifier keys of the last frame; a change releases the typed notes.
    modifiers: Modifiers,
    /// The spectrum panel and what it keeps between frames.
    pub spectrum: SpectrumPanel,
    /// The debugging aids (autoplay, picture dump), from the environment.
    pub aids: Aids,
}

impl EditorState {
    pub fn new(gui: Arc<Mutex<GuiLinks>>) -> Self {
        EditorState {
            gui,
            snapshot: VisSnapshot::default(),
            mouse_note: None,
            typed: Vec::with_capacity(32),
            base_note: 48,
            typed_velocity: 0.6,
            latched: [false; 3],
            qwertz: false,
            space_down: false,
            modifiers: Modifiers::NONE,
            spectrum: SpectrumPanel::new(),
            aids: Aids::default(),
        }
    }

    /// The snapshot read at the top of the frame.
    pub fn snapshot(&self) -> &VisSnapshot {
        &self.snapshot
    }

    /// Where the keys lie inside `keys`.
    pub fn layout(&self, keys: Rect) -> Layout {
        Layout::new(keys.min.x, keys.min.y, keys.width(), keys.height())
    }

    /// How much key `key`'s first string moves, 0..1 on a log scale: 1 µm reads 0, 1 mm reads 1.
    pub fn string_level(&self, key: usize) -> f32 {
        let m = &self.snapshot.string_modes[key];
        let rms = (m.iter().map(|a| a * a).sum::<f32>() / m.len() as f32).sqrt().max(1.0e-12);
        ((20.0 * rms.log10() + 120.0) / 60.0).clamp(0.0, 1.0)
    }

    /// The GUI's ends of the links. Only the GUI thread takes this lock.
    fn gui(&self) -> MutexGuard<'_, GuiLinks> {
        lock(&self.gui)
    }

    /// Copy the newest snapshot and send releases that are still waiting.
    pub fn read_vis(&mut self) {
        let gui = self.gui.clone();
        let mut g = lock(&gui);
        g.flush();
        g.read_vis(&mut self.snapshot);
    }

    /// Hand the tapped output to the spectrum, and tell it which keys are down. Once per frame,
    /// after `read_vis`; the analysis runs on this (the GUI) thread.
    pub fn feed_spectrum(&mut self) {
        let gui = self.gui.clone();
        let mut g = lock(&gui);
        let rate = g.tap_rate();
        let spectrum = &mut self.spectrum;
        g.drain_tap(|s| spectrum.feed(s, rate));
        drop(g);
        self.spectrum.follow_keys(&self.snapshot);
    }

    /// The editor opens (again). Releases whatever was held when it last closed and forgets it.
    pub fn on_open(&mut self) {
        self.aids.on_open();
        // What the tap holds was played while the editor was closed: not news any more.
        lock(&self.gui).drain_tap(|_| {});
        self.spectrum.reset();
        self.forget_held();
        self.gui().release_all();
    }

    /// Forget what the mouse, the keys and the buttons held, without sending anything.
    fn forget_held(&mut self) {
        self.mouse_note = None;
        self.typed.clear();
        self.space_down = false;
        self.latched = [false; 3];
    }

    fn release_mouse(&mut self) {
        if let Some(note) = self.mouse_note.take() {
            self.gui().note_off(note, RELEASE_VELOCITY);
        }
    }

    fn release_typed(&mut self) {
        let gui = self.gui.clone();
        let mut g = lock(&gui);
        for (_, note) in self.typed.drain(..) {
            g.note_off(note, RELEASE_VELOCITY);
        }
    }

    fn release_space(&mut self) {
        if self.space_down {
            self.space_down = false;
            self.gui().pedal(0, false);
        }
    }

    /// Release the notes and the pedal the computer keyboard holds. The mouse is left alone: its
    /// button-up arrives even without the focus.
    fn release_keyboard(&mut self) {
        self.release_typed();
        self.release_space();
    }

    /// Every note off, every pedal up, latches and held notes cleared.
    fn all_notes_off(&mut self) {
        self.forget_held();
        self.gui().all_notes_off();
    }

    fn toggle_latch(&mut self, i: usize) {
        let down = !self.latched[i];
        // A latch that finds no room in the queue stays off.
        if self.gui().pedal(i, down) {
            self.latched[i] = down;
        }
    }

    /// Strike `note` and hold it, unless the queue has no room for it.
    fn strike(&mut self, note: u8, velocity: f32) -> bool {
        self.gui().note_on(note, velocity)
    }

    /// The mouse holds the key under `pointer`, or none.
    fn mouse(&mut self, layout: &Layout, pointer: Option<egui::Pos2>) {
        let under = pointer.and_then(|p| layout.hit(p.x, p.y));
        if under == self.mouse_note {
            return;
        }
        self.release_mouse();
        if let (Some(note), Some(p)) = (under, pointer) {
            if self.strike(note, layout.velocity(note, p.y)) {
                self.mouse_note = Some(note);
            }
        }
    }

    /// A press and its release fell into one frame: play the note briefly.
    fn tap(&mut self, layout: &Layout, p: egui::Pos2) {
        if let Some(note) = layout.hit(p.x, p.y) {
            if self.strike(note, layout.velocity(note, p.y)) {
                self.gui().note_off(note, RELEASE_VELOCITY);
            }
        }
    }

    /// A computer key went down or up (repeats already filtered out). `may_press` is false while
    /// a text field has the keyboard: then only releases count.
    fn key(&mut self, key: Key, pressed: bool, may_press: bool) {
        if pressed && !may_press {
            return;
        }
        match key {
            Key::Space => {
                if pressed && !self.space_down {
                    let down = self.gui().pedal(0, true);
                    self.space_down = down;
                } else if !pressed {
                    self.release_space();
                }
            }
            Key::ArrowDown if pressed => self.octave_down(),
            Key::ArrowUp if pressed => self.octave_up(),
            _ if pressed => {
                if self.typed.iter().any(|(k, _)| *k == key) {
                    return;
                }
                let Some(offset) = key_offset_for(key, self.qwertz) else { return };
                let note = self.base_note + offset;
                if (FIRST_NOTE..=LAST_NOTE).contains(&note) && self.strike(note, self.typed_velocity) {
                    self.typed.push((key, note));
                }
            }
            _ => {
                if let Some(i) = self.typed.iter().position(|(k, _)| *k == key) {
                    // The note this key started, even if the octave changed meanwhile.
                    let (_, note) = self.typed.remove(i);
                    self.gui().note_off(note, RELEASE_VELOCITY);
                }
            }
        }
    }

    fn octave_down(&mut self) {
        self.base_note = self.base_note.saturating_sub(12).max(24);
    }

    fn octave_up(&mut self) {
        self.base_note = (self.base_note + 12).min(72);
    }
}

/// Name of a C: 24 is C1, 60 is C4.
fn c_name(note: u8) -> String {
    format!("C{}", note as i32 / 12 - 1)
}

fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

/// The strip of strings and dampers and the keys below it. Called once per frame; returns the
/// rectangle of the keys.
/// Draws from the snapshot `EditorState::read_vis` read at the top of the frame.
pub fn keyboard_area(ui: &mut Ui, state: &mut EditorState) -> Rect {
    let width = ui.available_width();
    let keys_height = (ui.available_height() - STRIP).max(MIN_KEYS_HEIGHT);
    let (area, _) = ui.allocate_exact_size(Vec2::new(width, STRIP + keys_height), Sense::hover());
    let strip = Rect::from_min_size(area.min, Vec2::new(width, STRIP));
    let keys = Rect::from_min_max(egui::pos2(area.min.x, strip.max.y), area.max);
    let layout = state.layout(keys);
    let ctx = ui.ctx().clone();

    // Mouse: while the primary button is held on the keys, the key under the pointer sounds.
    let response = ui.interact(keys, ui.id().with("keys"), Sense::click_and_drag());
    // A widget event on a click lets egui-baseview's Windows workaround give the window the
    // keyboard focus, so that the computer keys reach it.
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "Keyboard"));
    if response.drag_started() {
        response.output_event(egui::output::OutputEvent::FocusGained(egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "Keyboard")));
    }
    let pointer = if response.is_pointer_button_down_on() { ctx.input(|i| i.pointer.interact_pos()) } else { None };
    let held_before = state.mouse_note.is_some();
    state.mouse(&layout, pointer);
    if response.clicked() && !held_before && state.mouse_note.is_none() {
        if let Some(p) = response.interact_pointer_pos() {
            state.tap(&layout, p);
        }
    }

    // Computer keyboard. While a text field has the keyboard, keys only let go.
    let may_press = !ctx.wants_keyboard_input();
    let (typed, modifiers, unfocused) = ctx.input(|i| {
        let typed: Vec<(Key, bool)> = i
            .events
            .iter()
            .filter_map(|e| match e {
                egui::Event::Key { key, pressed, repeat: false, .. } => Some((*key, *pressed)),
                _ => None,
            })
            .collect();
        let lost = i.events.iter().any(|e| matches!(e, egui::Event::WindowFocused(false)));
        (typed, i.modifiers, lost || !i.focused || i.viewport().focused == Some(false))
    });
    // A modifier changes the character a held key's release arrives as, so it would be lost.
    if modifiers != state.modifiers {
        state.modifiers = modifiers;
        state.release_typed();
    }
    for (key, pressed) in typed {
        state.key(key, pressed, may_press);
    }

    // The window lost the focus: the key-ups of held keys will go elsewhere.
    if unfocused {
        state.release_keyboard();
    }

    draw_keyboard(ui, state, &layout, strip, keys);
    keys
}

fn draw_keyboard(ui: &Ui, state: &EditorState, layout: &Layout, strip: Rect, keys: Rect) {
    let visuals = ui.visuals();
    let painter = ui.painter_at(strip.union(keys));
    let outline = Stroke::new(1.0, visuals.window_stroke.color);
    let white = visuals.strong_text_color();
    let black = visuals.extreme_bg_color;
    let snap = &state.snapshot;
    let ww = keys.width() / 52.0;
    let rect = |k: &crate::keyboard::KeyRect| Rect::from_min_max(egui::pos2(k.x0, k.y0), egui::pos2(k.x1, k.y1));

    painter.rect_filled(strip, 0.0, visuals.faint_bg_color);
    for k in layout.keys().filter(|k| !k.black) {
        let r = rect(&k);
        painter.rect_filled(r, 0.0, lerp(white, ACCENT, snap.key_pos[(k.note - FIRST_NOTE) as usize]));
        painter.rect_stroke(r, 0.0, outline, StrokeKind::Inside);
        if k.note % 12 == 0 && ww >= 14.0 {
            painter.text(egui::pos2(r.center().x, r.max.y - 9.0), Align2::CENTER_BOTTOM, c_name(k.note), FontId::proportional(10.0), black);
        }
        if k.note == 60 {
            painter.circle_filled(egui::pos2(r.center().x, r.max.y - 24.0), 2.5, black);
        }
    }
    for k in layout.keys().filter(|k| k.black) {
        let r = rect(&k);
        painter.rect_filled(r, 0.0, lerp(black, ACCENT, snap.key_pos[(k.note - FIRST_NOTE) as usize]));
        painter.rect_stroke(r, 0.0, outline, StrokeKind::Inside);
    }

    // Strings and dampers above each key.
    for k in layout.keys() {
        let i = (k.note - FIRST_NOTE) as usize;
        let x = 0.5 * (k.x0 + k.x1);
        let level = state.string_level(i);
        let bar_h = level * (STRIP - 8.0);
        if bar_h > 0.0 {
            let w = (0.3 * ww).max(1.0);
            let bar = Rect::from_min_max(egui::pos2(x - 0.5 * w, strip.max.y - bar_h), egui::pos2(x + 0.5 * w, strip.max.y));
            painter.rect_filled(bar, 0.0, lerp(visuals.weak_text_color(), ACCENT, level));
        }
        let lit = snap.damper_lift[i] > 0.5;
        let mark = Rect::from_center_size(egui::pos2(x, strip.min.y + 3.0), Vec2::new((0.4 * ww).max(1.0), 3.0));
        painter.rect_filled(mark, 0.0, if lit { ACCENT } else { visuals.widgets.noninteractive.bg_stroke.color });
    }

    // The notes the computer keys cover: a faint bracket under them.
    let lo = state.base_note.max(FIRST_NOTE);
    let hi = (state.base_note + 28).min(LAST_NOTE);
    if lo <= hi {
        let (a, b) = (layout.key(lo), layout.key(hi));
        let (x0, x1, y) = (a.x0 + 1.0, b.x1 - 1.0, keys.max.y - 2.0);
        let faint = Stroke::new(1.5, visuals.weak_text_color().gamma_multiply(0.6));
        painter.line_segment([egui::pos2(x0, y), egui::pos2(x1, y)], faint);
        painter.line_segment([egui::pos2(x0, y), egui::pos2(x0, y - 5.0)], faint);
        painter.line_segment([egui::pos2(x1, y), egui::pos2(x1, y - 5.0)], faint);
    }
}

/// Pedal buttons, the typed velocity, the octave and layout of the computer keys and
/// "All notes off".
fn pedals_row(ui: &mut Ui, state: &mut EditorState) {
    ui.horizontal(|ui| {
        for (i, name) in PEDAL_NAMES.iter().enumerate() {
            ui.vertical(|ui| {
                let button = egui::Button::new(*name).selected(state.latched[i]).min_size(Vec2::new(90.0, 0.0));
                if ui.add(button).clicked() {
                    state.toggle_latch(i);
                }
                // Where the pedal is, also when MIDI moved it.
                ui.add(egui::ProgressBar::new(state.snapshot.pedals[i].clamp(0.0, 1.0)).desired_width(90.0).desired_height(6.0));
            });
        }
        ui.separator();
        ui.label("Typed velocity");
        ui.add(egui::Slider::new(&mut state.typed_velocity, 0.1..=1.0).fixed_decimals(2));
        ui.separator();
        ui.label("Keys from");
        if ui.button("-").clicked() {
            state.octave_down();
        }
        ui.label(c_name(state.base_note));
        if ui.button("+").clicked() {
            state.octave_up();
        }
        let mut qwertz = state.qwertz;
        ui.selectable_value(&mut qwertz, false, "QWERTY");
        ui.selectable_value(&mut qwertz, true, "QWERTZ");
        if qwertz != state.qwertz {
            // Notes held under the old layout are let go first.
            state.release_typed();
            state.qwertz = qwertz;
        }
        ui.separator();
        if ui.button("All notes off").clicked() {
            state.all_notes_off();
        }
    });
}

/// Output level, load and the number of strings and modes awake.
fn meters_row(ui: &mut Ui, meters: &Meters) {
    let peak = meters.peak();
    let db = if peak > 0.0 { 20.0 * peak.log10() } else { -120.0 };
    ui.label("Level");
    ui.add(egui::ProgressBar::new(((db + 60.0) / 60.0).clamp(0.0, 1.0)).desired_width(160.0).fill(if db > -1.0 { RED } else { ACCENT }));
    let load = meters.load() * 100.0;
    let colour = if load > 90.0 {
        RED
    } else if load > 70.0 {
        AMBER
    } else {
        ui.visuals().text_color()
    };
    ui.label(RichText::new(format!("Load {load:.0} %")).color(colour));
    ui.label(format!("Strings {} · Modes {}", meters.strings_awake(), meters.modes_awake()));
}

fn slider<P: Param>(ui: &mut Ui, param: &P, setter: &ParamSetter) {
    ui.label(param.name());
    ui.add(widgets::ParamSlider::for_param(param, setter));
}

/// Width of a parameter group's contents.
const GROUP_WIDTH: f32 = 160.0;

fn group(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    ui.group(|ui| {
        ui.vertical(|ui| {
            ui.set_width(GROUP_WIDTH);
            ui.strong(title);
            add(ui);
        });
    });
}

type Group<'a> = (&'static str, Box<dyn Fn(&mut Ui) + 'a>);

/// The parameters in groups of equal width, as many to a row as the width holds. egui's wrapping
/// layout wraps single widgets, not groups, so the rows are made here.
fn panels(ui: &mut Ui, p: &ModalGrandParams, setter: &ParamSetter) {
    let groups: [Group; 6] = [
        ("Sound", Box::new(|ui: &mut Ui| {
            slider(ui, &p.volume, setter);
            slider(ui, &p.velocity_curve, setter);
            slider(ui, &p.hardness, setter);
            slider(ui, &p.strike_scale, setter);
        })),
        ("Tuning", Box::new(|ui: &mut Ui| {
            slider(ui, &p.a4, setter);
            slider(ui, &p.stretch, setter);
            slider(ui, &p.unison_cents, setter);
        })),
        ("Resonance", Box::new(|ui: &mut Ui| {
            slider(ui, &p.string_decay, setter);
            slider(ui, &p.board_damping, setter);
            slider(ui, &p.bridge_coupling, setter);
        })),
        ("Microphones", Box::new(|ui: &mut Ui| {
            slider(ui, &p.mic_player, setter);
            slider(ui, &p.mic_close, setter);
            slider(ui, &p.mic_room, setter);
            slider(ui, &p.stereo_width, setter);
        })),
        ("Room and noise", Box::new(|ui: &mut Ui| {
            slider(ui, &p.reverb, setter);
            slider(ui, &p.action_noise, setter);
            slider(ui, &p.pedal_noise, setter);
        })),
        ("Quality", Box::new(|ui: &mut Ui| {
            slider(ui, &p.quality, setter);
        })),
    ];
    // A group is its contents plus the frame's margins and the spacing between groups.
    let per_row = (((ui.available_width() + 8.0) / (GROUP_WIDTH + 22.0)) as usize).max(1);
    for row in groups.chunks(per_row) {
        ui.horizontal_top(|ui| {
            for (title, add) in row {
                group(ui, title, |ui| add(ui));
            }
        });
    }
}

/// The area right of the parameters: the spectrum panel. The 3D view will come back here as a
/// second tab.
fn view_area(ui: &mut Ui, rect: Rect, state: &mut EditorState, params: &ModalGrandParams) {
    spectrum_view::show(ui, rect, &mut state.spectrum, params.a4.value(), params.stretch.value());
}

/// What the editor's window handle carries: when the host closes the editor and drops the
/// handle, the window closes and everything the GUI held is released.
struct ReleaseOnClose {
    inner: Option<Box<dyn Any + Send>>,
    gui: Arc<Mutex<GuiLinks>>,
}

impl Drop for ReleaseOnClose {
    fn drop(&mut self) {
        drop(self.inner.take());
        // On Windows and macOS the window is gone once the inner handle is dropped. On Linux/X11
        // baseview runs the editor on a thread of its own and closing only sets a flag, so this
        // takes the GuiLinks lock on the host's thread while a last frame may still run there. A
        // key-down in that last frame comes after this release and stays held until the editor
        // opens again, when `on_open` releases it.
        let mut gui = lock(&self.gui);
        gui.release_all();
        // Everything the GUI can hold fits into the queue's reserve: nothing is left behind.
        debug_assert_eq!(gui.pending(), 0, "releases left unsent at close");
    }
}

/// The egui editor, wrapped so that closing it releases held notes and pedals; nih_plug_egui has
/// no close hook of its own.
struct ModalGrandEditor {
    inner: Box<dyn Editor>,
    gui: Arc<Mutex<GuiLinks>>,
}

impl Editor for ModalGrandEditor {
    fn spawn(&self, parent: ParentWindowHandle, context: Arc<dyn GuiContext>) -> Box<dyn Any + Send> {
        let inner = self.inner.spawn(parent, context);
        Box::new(ReleaseOnClose { inner: Some(inner), gui: self.gui.clone() })
    }

    fn size(&self) -> (u32, u32) {
        self.inner.size()
    }

    fn set_scale_factor(&self, factor: f32) -> bool {
        self.inner.set_scale_factor(factor)
    }

    fn param_value_changed(&self, id: &str, normalized_value: f32) {
        self.inner.param_value_changed(id, normalized_value)
    }

    fn param_modulation_changed(&self, id: &str, modulation_offset: f32) {
        self.inner.param_modulation_changed(id, modulation_offset)
    }

    fn param_values_changed(&self) {
        self.inner.param_values_changed()
    }
}

pub fn create(params: Arc<ModalGrandParams>, gui: Arc<Mutex<GuiLinks>>) -> Option<Box<dyn Editor>> {
    let egui_state = params.editor_state.clone();
    let mut state = EditorState::new(gui.clone());
    state.aids = Aids::from_env();
    if let Some(range) = state.aids.range {
        state.spectrum.range = range;
    }
    let inner = create_egui_editor(
        params.editor_state.clone(),
        state,
        // nih_plug_egui keeps the state across openings: let go of what was held at the last close.
        |_, state| state.on_open(),
        move |ctx, setter, state| {
            // Once per frame, before anything draws from it.
            state.read_vis();
            state.feed_spectrum();
            let due = state.aids.due(ctx.input(|i| i.time));
            for note in due.strike {
                // The on-screen keyboard's path: counted as held, released when the editor closes.
                state.strike(note, aids::AUTOPLAY_VELOCITY);
            }
            state.qwertz = params.keyboard_qwertz.load(Ordering::Relaxed);
            ResizableWindow::new("modal-grand").min_size(Vec2::new(900.0, 520.0)).show(ctx, egui_state.as_ref(), |ui| {
                egui::TopBottomPanel::top("top").show_inside(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.heading(NAME);
                        ui.separator();
                        meters_row(ui, state.gui().meters());
                    });
                });
                egui::TopBottomPanel::bottom("keys").exact_height(190.0).show_inside(ui, |ui| {
                    pedals_row(ui, state);
                    keyboard_area(ui, state);
                });
                egui::CentralPanel::default().show_inside(ui, |ui| {
                    // Two fixed rectangles side by side: the parameters wrap inside theirs and
                    // scroll if they must, the spectrum takes the rest.
                    let area = ui.available_rect_before_wrap();
                    let panels_width = (0.5 * area.width()).max(420.0).min(area.width());
                    let left = Rect::from_min_size(area.min, Vec2::new(panels_width, area.height()));
                    let right = Rect::from_min_max(egui::pos2(left.max.x + 8.0, area.min.y), area.max);
                    ui.allocate_rect(area, Sense::hover());
                    let mut left_ui = ui.new_child(egui::UiBuilder::new().max_rect(left).layout(egui::Layout::top_down(egui::Align::Min)));
                    egui::ScrollArea::vertical().id_salt("parameters").auto_shrink([false, false]).show(&mut left_ui, |ui| {
                        ui.set_max_width(left.width() - 12.0);
                        panels(ui, &params, setter);
                    });
                    if right.width() > 40.0 {
                        view_area(ui, right, state, &params);
                    }
                });
            });
            params.keyboard_qwertz.store(state.qwertz, Ordering::Relaxed);
            // The meters and the keys move with the sound.
            ctx.request_repaint();
            if let Some(path) = due.dump {
                aids::dump_frame(ctx, path);
            }
        },
    )?;
    Some(Box::new(ModalGrandEditor { inner, gui }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::CoreEvent;
    use crate::links::links;
    use nih_plug_egui::egui::{self, pos2, vec2, Event, Key, Modifiers, PointerButton, RawInput, Rect};
    use piano_engine::{EngineConfig, LiveParams, Pedal};

    /// One frame of only the keyboard area in a fixed 1040 x 140 panel; returns where the keys lie.
    fn frame(ctx: &egui::Context, state: &mut EditorState, events: Vec<Event>) -> Rect {
        let input = RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1040.0, 140.0))), events, focused: true, ..Default::default() };
        let mut keys = Rect::NOTHING;
        let _ = ctx.run(input, |ctx| {
            state.read_vis();
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| keys = keyboard_area(ui, state));
        });
        keys
    }

    /// The events the GUI sent, as the audio thread receives them.
    fn sent(audio: &mut crate::links::AudioLinks) -> Vec<CoreEvent> {
        let mut out = Vec::new();
        while let Ok(e) = audio.gui_events.pop() {
            out.push(e);
        }
        out
    }

    fn state() -> (EditorState, crate::links::AudioLinks) {
        let l = links();
        (EditorState::new(std::sync::Arc::new(std::sync::Mutex::new(l.gui))), l.audio)
    }

    #[test]
    fn pressing_and_releasing_the_mouse_on_a_key_plays_and_stops_it() {
        let ctx = egui::Context::default();
        let (mut st, mut audio) = state();
        let keys = frame(&ctx, &mut st, vec![]);
        let layout = st.layout(keys);
        let k = layout.key(60);
        let p = pos2(0.5 * (k.x0 + k.x1), k.y1 - 4.0);
        frame(&ctx, &mut st, vec![Event::PointerMoved(p), Event::PointerButton { pos: p, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }]);
        let on = sent(&mut audio);
        assert!(matches!(on.as_slice(), [CoreEvent::NoteOn { note: 60, velocity }] if *velocity > 0.8), "{on:?}");
        frame(&ctx, &mut st, vec![Event::PointerButton { pos: p, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }]);
        let off = sent(&mut audio);
        assert!(matches!(off.as_slice(), [CoreEvent::NoteOff { note: 60, .. }]), "{off:?}");
    }

    #[test]
    fn dragging_across_keys_plays_each_and_releases_the_one_left() {
        let ctx = egui::Context::default();
        let (mut st, mut audio) = state();
        let keys = frame(&ctx, &mut st, vec![]);
        let layout = st.layout(keys);
        let at = |note: u8| { let k = layout.key(note); pos2(0.5 * (k.x0 + k.x1), k.y1 - 4.0) };
        frame(&ctx, &mut st, vec![Event::PointerMoved(at(60)), Event::PointerButton { pos: at(60), button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }]);
        frame(&ctx, &mut st, vec![Event::PointerMoved(at(62))]);
        let ev = sent(&mut audio);
        assert!(matches!(ev.as_slice(), [CoreEvent::NoteOn { note: 60, .. }, CoreEvent::NoteOff { note: 60, .. }, CoreEvent::NoteOn { note: 62, .. }]), "{ev:?}");
    }

    #[test]
    fn computer_keys_play_notes_and_space_holds_the_sustain_pedal() {
        let ctx = egui::Context::default();
        let (mut st, mut audio) = state();
        frame(&ctx, &mut st, vec![]);
        let key = |key: Key, pressed: bool, repeat: bool| Event::Key { key, physical_key: None, pressed, repeat, modifiers: Modifiers::NONE };
        frame(&ctx, &mut st, vec![key(Key::Q, true, false)]);
        frame(&ctx, &mut st, vec![key(Key::Q, true, true)]);
        frame(&ctx, &mut st, vec![key(Key::Q, false, false)]);
        let ev = sent(&mut audio);
        // The lowest playable C is C3 (48) by default, so Q is C4.
        assert!(matches!(ev.as_slice(), [CoreEvent::NoteOn { note: 60, .. }, CoreEvent::NoteOff { note: 60, .. }]), "a held key must not retrigger: {ev:?}");
        frame(&ctx, &mut st, vec![key(Key::Space, true, false)]);
        frame(&ctx, &mut st, vec![key(Key::Space, false, false)]);
        let ev = sent(&mut audio);
        assert_eq!(ev, vec![CoreEvent::Pedal { pedal: piano_engine::Pedal::Sustain, value: 1.0 }, CoreEvent::Pedal { pedal: piano_engine::Pedal::Sustain, value: 0.0 }]);
    }

    #[test]
    fn losing_focus_releases_everything_that_is_held() {
        let ctx = egui::Context::default();
        let (mut st, mut audio) = state();
        frame(&ctx, &mut st, vec![]);
        frame(&ctx, &mut st, vec![Event::Key { key: Key::Z, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
        sent(&mut audio);
        // egui-baseview reports focus changes as events, not through `RawInput::focused`.
        let input = RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1040.0, 140.0))), events: vec![Event::WindowFocused(false)], ..Default::default() };
        let _ = ctx.run(input, |ctx| { st.read_vis(); egui::CentralPanel::default().show(ctx, |ui| { keyboard_area(ui, &mut st); }); });
        let ev = sent(&mut audio);
        assert!(ev.contains(&CoreEvent::NoteOff { note: 48, velocity: 0.5 }), "{ev:?}");
    }

    /// One frame of the keyboard area in a window that does not have the focus.
    fn unfocused_frame(ctx: &egui::Context, state: &mut EditorState, events: Vec<Event>) -> Rect {
        let mut events = events;
        events.insert(0, Event::WindowFocused(false));
        let input = RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1040.0, 140.0))), events, focused: false, ..Default::default() };
        let mut keys = Rect::NOTHING;
        let _ = ctx.run(input, |ctx| {
            state.read_vis();
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| keys = keyboard_area(ui, state));
        });
        keys
    }

    #[test]
    fn a_key_held_by_the_mouse_in_an_unfocused_window_sounds_once_until_let_go() {
        // On macOS a click does not always bring the focus back; the mouse has its own button-up.
        let ctx = egui::Context::default();
        let (mut st, mut audio) = state();
        let keys = unfocused_frame(&ctx, &mut st, vec![]);
        let k = st.layout(keys).key(60);
        let p = pos2(0.5 * (k.x0 + k.x1), k.y1 - 4.0);
        unfocused_frame(&ctx, &mut st, vec![Event::PointerMoved(p), Event::PointerButton { pos: p, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }]);
        for _ in 0..5 {
            unfocused_frame(&ctx, &mut st, vec![]);
        }
        let ev = sent(&mut audio);
        assert!(matches!(ev.as_slice(), [CoreEvent::NoteOn { note: 60, .. }]), "{ev:?}");
        unfocused_frame(&ctx, &mut st, vec![Event::PointerButton { pos: p, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }]);
        assert!(matches!(sent(&mut audio).as_slice(), [CoreEvent::NoteOff { note: 60, .. }]));
    }

    #[test]
    fn the_keys_show_what_the_engine_reports() {
        // A held note must reach the snapshot the keyboard draws from.
        let l = links();
        let mut core = crate::core::AudioCore::new(48_000.0, &EngineConfig::default(), l.audio);
        let mut st = EditorState::new(std::sync::Arc::new(std::sync::Mutex::new(l.gui)));
        let (mut left, mut right) = (vec![0.0f32; 4800], vec![0.0f32; 4800]);
        core.begin_block(&LiveParams::default());
        core.render(&[(0, CoreEvent::NoteOn { note: 60, velocity: 0.9 })], &mut left, &mut right);
        core.end_block(4800, std::time::Duration::from_millis(1));
        let ctx = egui::Context::default();
        frame(&ctx, &mut st, vec![]);
        assert!(st.snapshot().key_pos[39] > 0.5);
        assert!(st.string_level(39) > st.string_level(10), "the struck note's string moves, a far one does not");
    }

    #[test]
    fn the_spectrum_hears_what_the_core_plays_and_marks_the_key() {
        let l = links();
        let mut core = crate::core::AudioCore::new(96_000.0, &EngineConfig::default(), l.audio);
        let mut st = EditorState::new(std::sync::Arc::new(std::sync::Mutex::new(l.gui)));
        let (mut left, mut right) = (vec![0.0f32; 9600], vec![0.0f32; 9600]);
        core.begin_block(&LiveParams::default());
        core.render(&[(0, CoreEvent::NoteOn { note: 60, velocity: 0.9 })], &mut left, &mut right);
        core.end_block(9600, std::time::Duration::from_millis(1));
        st.read_vis();
        st.feed_spectrum();
        st.spectrum.update(500);
        assert!(st.spectrum.trace().level.iter().any(|v| *v > -60.0), "the note shows in the spectrum");
        assert_eq!(st.spectrum.marked_keys(), &[39], "C4 is held");
    }

    #[test]
    fn what_played_while_the_editor_was_closed_is_not_shown_when_it_reopens() {
        let l = links();
        let mut core = crate::core::AudioCore::new(48_000.0, &EngineConfig::default(), l.audio);
        let mut st = EditorState::new(std::sync::Arc::new(std::sync::Mutex::new(l.gui)));
        let (mut left, mut right) = (vec![0.0f32; 4800], vec![0.0f32; 4800]);
        // A note sounds and the editor shows it.
        core.begin_block(&LiveParams::default());
        core.render(&[(0, CoreEvent::NoteOn { note: 60, velocity: 0.9 })], &mut left, &mut right);
        core.end_block(4800, std::time::Duration::from_millis(1));
        st.read_vis();
        st.feed_spectrum();
        st.spectrum.update(500);
        assert!(st.spectrum.trace().level.iter().any(|v| *v > -60.0), "the note shows");
        // The editor closes; the note keeps sounding into the tap.
        for _ in 0..5 {
            core.begin_block(&LiveParams::default());
            core.render(&[], &mut left, &mut right);
            core.end_block(4800, std::time::Duration::from_millis(1));
        }
        // On reopening nothing of that is shown.
        st.on_open();
        st.read_vis();
        st.feed_spectrum();
        st.spectrum.update(500);
        assert!(st.spectrum.trace().level.iter().all(|v| *v <= crate::spectrum::FLOOR_DB), "nothing old shows");
        assert_eq!(lock(&st.gui).drain_tap(|_| {}), 0, "the tap was emptied");
    }

    fn key(key: Key, pressed: bool) -> Event {
        Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE }
    }

    /// One frame with a text field above the keys; `focus_text` puts the keyboard focus on it.
    fn frame_with_text(ctx: &egui::Context, state: &mut EditorState, events: Vec<Event>, focus_text: bool) {
        let input = RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1040.0, 200.0))), events, ..Default::default() };
        let _ = ctx.run(input, |ctx| {
            state.read_vis();
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
                let mut text = String::new();
                let field = ui.text_edit_singleline(&mut text);
                if focus_text {
                    field.request_focus();
                }
                keyboard_area(ui, state);
            });
        });
    }

    #[test]
    fn a_change_of_modifiers_releases_the_typed_notes() {
        let ctx = egui::Context::default();
        let (mut st, mut audio) = state();
        frame(&ctx, &mut st, vec![]);
        frame(&ctx, &mut st, vec![key(Key::Z, true)]);
        sent(&mut audio);
        // Shift goes down: the key-up of Z would come as another character and be lost.
        let input = RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1040.0, 140.0))), modifiers: Modifiers::SHIFT, ..Default::default() };
        let _ = ctx.run(input, |ctx| { st.read_vis(); egui::CentralPanel::default().show(ctx, |ui| { keyboard_area(ui, &mut st); }); });
        assert_eq!(sent(&mut audio), vec![CoreEvent::NoteOff { note: 48, velocity: 0.5 }]);
    }

    #[test]
    fn releases_get_through_while_a_text_field_has_the_keyboard() {
        let ctx = egui::Context::default();
        let (mut st, mut audio) = state();
        frame_with_text(&ctx, &mut st, vec![], false);
        frame_with_text(&ctx, &mut st, vec![key(Key::Q, true), key(Key::Space, true)], false);
        assert_eq!(sent(&mut audio).len(), 2, "Q and Space went down");
        frame_with_text(&ctx, &mut st, vec![], true);
        frame_with_text(&ctx, &mut st, vec![key(Key::W, true), key(Key::Q, false), key(Key::Space, false)], false);
        assert_eq!(
            sent(&mut audio),
            vec![CoreEvent::NoteOff { note: 60, velocity: 0.5 }, CoreEvent::Pedal { pedal: Pedal::Sustain, value: 0.0 }],
            "no new note while typing, but the releases come through"
        );
    }

    #[test]
    fn a_tap_within_one_frame_still_plays_the_note() {
        let ctx = egui::Context::default();
        let (mut st, mut audio) = state();
        let keys = frame(&ctx, &mut st, vec![]);
        let k = st.layout(keys).key(60);
        let p = pos2(0.5 * (k.x0 + k.x1), k.y1 - 4.0);
        frame(
            &ctx,
            &mut st,
            vec![
                Event::PointerMoved(p),
                Event::PointerButton { pos: p, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
                Event::PointerButton { pos: p, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
            ],
        );
        frame(&ctx, &mut st, vec![]);
        let ev = sent(&mut audio);
        assert!(matches!(ev.as_slice(), [CoreEvent::NoteOn { note: 60, .. }, CoreEvent::NoteOff { note: 60, .. }]), "{ev:?}");
    }

    #[test]
    fn a_note_held_by_the_mouse_and_a_key_sounds_until_both_let_go() {
        let ctx = egui::Context::default();
        let (mut st, mut audio) = state();
        let keys = frame(&ctx, &mut st, vec![]);
        let k = st.layout(keys).key(60);
        let p = pos2(0.5 * (k.x0 + k.x1), k.y1 - 4.0);
        frame(&ctx, &mut st, vec![Event::PointerMoved(p), Event::PointerButton { pos: p, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }]);
        frame(&ctx, &mut st, vec![key(Key::Q, true)]);
        frame(&ctx, &mut st, vec![Event::PointerButton { pos: p, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }]);
        let ev = sent(&mut audio);
        assert!(matches!(ev.as_slice(), [CoreEvent::NoteOn { note: 60, .. }, CoreEvent::NoteOn { note: 60, .. }]), "still held by Q: {ev:?}");
        frame(&ctx, &mut st, vec![key(Key::Q, false)]);
        assert_eq!(sent(&mut audio), vec![CoreEvent::NoteOff { note: 60, velocity: 0.5 }]);
    }

    #[test]
    fn on_a_qwertz_keyboard_y_and_z_swap() {
        let ctx = egui::Context::default();
        let (mut st, mut audio) = state();
        st.qwertz = true;
        frame(&ctx, &mut st, vec![]);
        frame(&ctx, &mut st, vec![key(Key::Y, true), key(Key::Z, true)]);
        let ev = sent(&mut audio);
        assert!(matches!(ev.as_slice(), [CoreEvent::NoteOn { note: 48, .. }, CoreEvent::NoteOn { note: 69, .. }]), "{ev:?}");
    }

    #[test]
    fn opening_the_editor_again_releases_what_was_held_when_it_closed() {
        let ctx = egui::Context::default();
        let (mut st, mut audio) = state();
        frame(&ctx, &mut st, vec![]);
        frame(&ctx, &mut st, vec![key(Key::Z, true), key(Key::Space, true)]);
        sent(&mut audio);
        // The window closed with Z and Space down; their key-ups never came.
        st.on_open();
        let ev = sent(&mut audio);
        assert_eq!(ev, vec![CoreEvent::NoteOff { note: 48, velocity: 0.5 }, CoreEvent::Pedal { pedal: Pedal::Sustain, value: 0.0 }]);
        frame(&ctx, &mut st, vec![key(Key::Z, false), key(Key::Space, false)]);
        assert_eq!(sent(&mut audio), vec![], "nothing is released twice");
    }

    #[test]
    fn closing_the_editor_releases_what_is_held() {
        let ctx = egui::Context::default();
        let l = links();
        let mut audio = l.audio;
        let gui = std::sync::Arc::new(std::sync::Mutex::new(l.gui));
        let mut st = EditorState::new(gui.clone());
        frame(&ctx, &mut st, vec![]);
        frame(&ctx, &mut st, vec![key(Key::X, true)]);
        sent(&mut audio);
        // What the editor's window handle does when the host closes the editor.
        drop(ReleaseOnClose { inner: None, gui });
        assert_eq!(sent(&mut audio), vec![CoreEvent::NoteOff { note: 50, velocity: 0.5 }]);
    }

    #[test]
    fn closing_with_a_full_queue_sends_every_release() {
        let l = links();
        let mut audio = l.audio;
        let gui = std::sync::Arc::new(std::sync::Mutex::new(l.gui));
        {
            // The audio side is stalled; the GUI holds every key and pedal and fills the queue.
            let mut g = lock(&gui);
            for note in FIRST_NOTE..=LAST_NOTE {
                assert!(g.note_on(note, 0.5));
            }
            for i in 0..3 {
                assert!(g.pedal(i, true));
            }
            while g.note_on(60, 0.5) {}
            // Let go of everything one by one, then All notes off: the queue is full to the brim.
            for note in FIRST_NOTE..=LAST_NOTE {
                while g.held(note) > 0 {
                    g.note_off(note, 0.5);
                }
            }
            for i in 0..3 {
                g.pedal(i, false);
            }
            g.all_notes_off();
            assert_eq!(g.pending(), 0);
        }
        // The audio side takes a little, the GUI holds a note again as far as it may.
        for _ in 0..200 {
            let _ = audio.gui_events.pop();
        }
        while lock(&gui).note_on(61, 0.5) {}
        drop(ReleaseOnClose { inner: None, gui: gui.clone() });
        assert_eq!(lock(&gui).pending(), 0);
        let ev = sent(&mut audio);
        assert_eq!(ev.last(), Some(&CoreEvent::NoteOff { note: 61, velocity: 0.5 }));
    }
}
