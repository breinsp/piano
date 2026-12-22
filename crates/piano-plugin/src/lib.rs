//! Modal Grand: the piano engine as a CLAP plugin (and VST3, with the feature `vst3`) and a
//! standalone program.

pub mod aids;
pub mod core;
pub mod editor;
pub mod keyboard;
pub mod links;
pub mod params;
pub mod spectrum;
pub mod spectrum_view;
pub mod upsample;

use std::num::NonZeroU32;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use nih_plug::prelude::*;
use piano_engine::EngineConfig;

use crate::core::{cc_event, AudioCore, CoreEvent, Overflow};
use crate::links::{links, AudioLinks, GuiLinks, PartsSlot, RebuildLinks, Task};
use crate::params::ModalGrandParams;

pub const NAME: &str = "Modal Grand";

/// Most events taken from the host in one block; more than a block can sensibly hold.
const MAX_EVENTS: usize = 1024;

pub struct ModalGrand {
    params: Arc<ModalGrandParams>,
    core: Option<AudioCore>,
    /// The audio links while no core holds them (before `initialize`).
    spare_links: Option<AudioLinks>,
    /// The GUI's ends, handed to the editor.
    gui: Arc<Mutex<GuiLinks>>,
    rebuild: Arc<Mutex<RebuildLinks>>,
    /// Hands a new engine's parts to the background task without waiting for a build.
    parts: PartsSlot,
    events: Vec<(u32, CoreEvent)>,
    /// Events beyond `MAX_EVENTS`; releases and pedals are kept, applied at the block end.
    overflow: Box<Overflow>,
}

impl Default for ModalGrand {
    fn default() -> Self {
        let l = links();
        let parts = l.rebuild.parts_slot();
        ModalGrand {
            params: Arc::new(ModalGrandParams::default()),
            core: None,
            spare_links: Some(l.audio),
            gui: Arc::new(Mutex::new(l.gui)),
            rebuild: Arc::new(Mutex::new(l.rebuild)),
            parts,
            events: Vec::with_capacity(MAX_EVENTS),
            overflow: Box::default(),
        }
    }
}

impl Plugin for ModalGrand {
    const NAME: &'static str = NAME;
    const VENDOR: &'static str = "Modal Grand";
    const URL: &'static str = env!("CARGO_PKG_REPOSITORY");
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[AudioIOLayout {
        main_input_channels: None,
        main_output_channels: NonZeroU32::new(2),
        ..AudioIOLayout::const_default()
    }];
    const MIDI_INPUT: MidiConfig = MidiConfig::MidiCCs;
    const SAMPLE_ACCURATE_AUTOMATION: bool = false;

    type SysExMessage = ();
    type BackgroundTask = Task;

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        editor::create(self.params.clone(), self.gui.clone())
    }

    fn task_executor(&mut self) -> TaskExecutor<Self> {
        let rebuild = self.rebuild.clone();
        Box::new(move |task: Task| {
            // The audio thread never takes this lock. A panic in an earlier build must not stop
            // all later ones, so a poisoned lock is taken over.
            rebuild.lock().unwrap_or_else(PoisonError::into_inner).run(task);
        })
    }

    fn initialize(&mut self, _layout: &AudioIOLayout, config: &BufferConfig, context: &mut impl InitContext<Self>) -> bool {
        // Same sample rate: keep the engine and its tables, only silence it. Changed tables
        // parameters are then requested by the first block as usual.
        if let Some(core) = self.core.as_mut() {
            if core.sample_rate() == config.sample_rate {
                core.reset();
                context.set_latency_samples(core.latency_samples());
                return true;
            }
        }
        let mut links = match self.core.take() {
            Some(core) => core.into_links(),
            None => match self.spare_links.take() {
                Some(l) => l,
                None => return false,
            },
        };
        // Answers for the old engine are of no use to the new one; the core is not processing.
        links.discard_answers();
        let cfg = EngineConfig { tables: self.params.tables(), live: self.params.live() };
        let core = AudioCore::new(config.sample_rate, &cfg, links);
        // The limiter looks 1.5 ms ahead. At 88.2 kHz and above the engine runs at half or a
        // quarter of the host rate and the interpolation filters add a fraction of a millisecond.
        context.set_latency_samples(core.latency_samples());
        // Through the slot, not the rebuild lock: no waiting for a build that is under way.
        self.parts.set(core.parts());
        self.core = Some(core);
        true
    }

    fn reset(&mut self) {
        if let Some(core) = self.core.as_mut() {
            core.reset();
        }
    }

    fn process(&mut self, buffer: &mut Buffer, _aux: &mut AuxiliaryBuffers, context: &mut impl ProcessContext<Self>) -> ProcessStatus {
        let Some(core) = self.core.as_mut() else { return ProcessStatus::Normal };
        let started = Instant::now();

        self.events.clear();
        while let Some(event) = context.next_event() {
            let e = match event {
                NoteEvent::NoteOn { timing, note, velocity, .. } => Some((timing, CoreEvent::NoteOn { note, velocity })),
                NoteEvent::NoteOff { timing, note, velocity, .. } => Some((timing, CoreEvent::NoteOff { note, velocity })),
                NoteEvent::MidiCC { timing, cc, value, .. } => cc_event(cc, value).map(|e| (timing, e)),
                _ => None,
            };
            if let Some(e) = e {
                // The buffer never grows past its reserved capacity, so `push` does not allocate.
                if self.events.len() < MAX_EVENTS {
                    self.events.push(e);
                } else {
                    self.overflow.push(e.1);
                }
            }
        }

        core.set_room(self.params.room());
        core.begin_block(&self.params.live());
        if let Some(request) = core.tables_to_request(&self.params.tables()) {
            context.execute_background(Task::Build(request));
        }

        let n = buffer.samples();
        let channels = buffer.as_slice();
        let rendered = if channels.len() >= 2 {
            let (left, right) = channels.split_at_mut(1);
            core.render(&self.events, &mut left[0][..n], &mut right[0][..n]);
            n
        } else {
            // A host that ignores the stereo layout gets silence rather than a panic; the events
            // still take effect, so that no note is left hanging.
            core.render(&self.events, &mut [], &mut []);
            for channel in channels.iter_mut() {
                channel.fill(0.0);
            }
            0
        };
        core.apply_overflow(&mut self.overflow);
        if core.free_task_due() {
            context.execute_background(Task::FreeOld);
        }
        core.end_block(rendered, started.elapsed());
        // Strings ring on (sustain pedal) with no input at all: the host must keep calling.
        ProcessStatus::KeepAlive
    }
}

impl ClapPlugin for ModalGrand {
    const CLAP_ID: &'static str = "com.modal-grand.piano";
    const CLAP_DESCRIPTION: Option<&'static str> = Some("A physically modelled concert grand piano");
    const CLAP_MANUAL_URL: Option<&'static str> = None;
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = &[ClapFeature::Instrument, ClapFeature::Synthesizer, ClapFeature::Stereo];
}

#[cfg(feature = "vst3")]
impl Vst3Plugin for ModalGrand {
    const VST3_CLASS_ID: [u8; 16] = *b"ModalGrandPiano1";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Instrument, Vst3SubCategory::Piano, Vst3SubCategory::Stereo];
}

nih_export_clap!(ModalGrand);
#[cfg(feature = "vst3")]
nih_export_vst3!(ModalGrand);
