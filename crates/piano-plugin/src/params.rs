use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use nih_plug::prelude::*;
use nih_plug_egui::EguiState;
use piano_engine::{LiveParams, Quality, TableParams};

#[derive(Enum, Clone, Copy, PartialEq, Eq, Debug)]
pub enum QualityParam {
    Eco,
    Standard,
    Ultra,
}

#[derive(Params)]
pub struct ModalGrandParams {
    #[id = "volume"]
    pub volume: FloatParam,
    #[id = "velcurve"]
    pub velocity_curve: FloatParam,
    #[id = "hardness"]
    pub hardness: FloatParam,
    #[id = "strike"]
    pub strike_scale: FloatParam,
    #[id = "unison"]
    pub unison_cents: FloatParam,
    #[id = "stretch"]
    pub stretch: FloatParam,
    #[id = "a4"]
    pub a4: FloatParam,
    #[id = "decay"]
    pub string_decay: FloatParam,
    #[id = "boarddamp"]
    pub board_damping: FloatParam,
    #[id = "bridge"]
    pub bridge_coupling: FloatParam,
    #[id = "micplayer"]
    pub mic_player: FloatParam,
    #[id = "micclose"]
    pub mic_close: FloatParam,
    #[id = "microom"]
    pub mic_room: FloatParam,
    #[id = "width"]
    pub stereo_width: FloatParam,
    #[id = "actionnoise"]
    pub action_noise: FloatParam,
    #[id = "pedalnoise"]
    pub pedal_noise: FloatParam,
    /// The room around the piano; "Mic: Room" is a microphone further away.
    #[id = "reverb"]
    pub reverb: FloatParam,
    #[id = "quality"]
    pub quality: EnumParam<QualityParam>,
    /// The editor's window size, saved with the parameters.
    #[persist = "editor-state"]
    pub editor_state: Arc<EguiState>,
    /// The computer keyboard is QWERTZ (Y and Z swapped), saved with the parameters.
    #[persist = "keyboard-qwertz"]
    pub keyboard_qwertz: Arc<AtomicBool>,
}

/// Plain values for every parameter, in the units the user sees. Default: the engine's defaults.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ParamValues {
    pub volume_db: f32,
    pub velocity_curve: f32,
    pub hardness: f32,
    pub strike_scale: f32,
    pub unison_cents: f32,
    pub stretch: f32,
    pub a4: f32,
    pub string_decay: f32,
    pub board_damping: f32,
    pub bridge_coupling: f32,
    pub mic_player: f32,
    pub mic_close: f32,
    pub mic_room: f32,
    pub stereo_width: f32,
    pub action_noise: f32,
    pub pedal_noise: f32,
    pub reverb: f32,
    pub quality: QualityParam,
}

impl Default for ParamValues {
    fn default() -> Self {
        // The microphone levels are the engine's own defaults, not stated here again.
        let [mic_player, mic_close, mic_room] = LiveParams::default().mic_levels;
        ParamValues {
            volume_db: 0.0,
            velocity_curve: 2.1,
            hardness: 1.0,
            strike_scale: 1.0,
            unison_cents: 2.0,
            stretch: 1.0,
            a4: 440.0,
            string_decay: 1.0,
            board_damping: 1.0,
            bridge_coupling: 1.0,
            mic_player,
            mic_close,
            mic_room,
            stereo_width: 1.0,
            action_noise: 1.0,
            pedal_noise: 1.0,
            reverb: 1.0,
            quality: QualityParam::Standard,
        }
    }
}

fn linear(name: &'static str, default: f32, min: f32, max: f32) -> FloatParam {
    FloatParam::new(name, default, FloatRange::Linear { min, max }).with_step_size(0.01)
}

/// 0.25 to 4 with 1 in the middle of the control's travel.
fn ratio(name: &'static str, default: f32) -> FloatParam {
    // Normalised position = ((x - min) / (max - min))^factor; x = 1 sits at 0.5 when factor = ln 0.5 / ln 0.2.
    FloatParam::new(name, default, FloatRange::Skewed { min: 0.25, max: 4.0, factor: 0.5f32.ln() / 0.2f32.ln() }).with_step_size(0.01)
}

impl Default for ModalGrandParams {
    fn default() -> Self {
        Self::with_values(&ParamValues::default())
    }
}

impl ModalGrandParams {
    /// The parameters with `v` as their defaults (and so as their values).
    pub(crate) fn with_values(v: &ParamValues) -> Self {
        ModalGrandParams {
            volume: FloatParam::new("Volume", v.volume_db, FloatRange::Linear { min: -30.0, max: 12.0 }).with_unit(" dB").with_step_size(0.1),
            velocity_curve: linear("Velocity curve", v.velocity_curve, 0.5, 3.0),
            hardness: linear("Hammer hardness", v.hardness, 0.5, 2.0),
            strike_scale: linear("Strike point", v.strike_scale, 0.7, 1.4),
            unison_cents: linear("Unison width", v.unison_cents, 0.0, 4.0).with_unit(" cents"),
            stretch: linear("Stretch tuning", v.stretch, 0.0, 1.2),
            a4: FloatParam::new("A4", v.a4, FloatRange::Linear { min: 415.0, max: 466.0 }).with_unit(" Hz").with_step_size(0.1),
            string_decay: ratio("String decay", v.string_decay),
            board_damping: ratio("Soundboard damping", v.board_damping),
            bridge_coupling: ratio("Bridge coupling", v.bridge_coupling),
            mic_player: linear("Mic: Player", v.mic_player, 0.0, 1.5),
            mic_close: linear("Mic: Close", v.mic_close, 0.0, 1.5),
            mic_room: linear("Mic: Room", v.mic_room, 0.0, 1.5),
            stereo_width: linear("Stereo width", v.stereo_width, 0.0, 1.0),
            action_noise: linear("Action noise", v.action_noise, 0.0, 2.0),
            pedal_noise: linear("Pedal noise", v.pedal_noise, 0.0, 2.0),
            reverb: linear("Reverb", v.reverb, 0.0, 3.0),
            quality: EnumParam::new("Quality", v.quality),
            editor_state: EguiState::from_size(1180, 640),
            keyboard_qwertz: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn live(&self) -> LiveParams {
        LiveParams {
            volume: 10.0f32.powf(self.volume.value() / 20.0),
            velocity_curve: self.velocity_curve.value(),
            hardness: self.hardness.value(),
            bridge_coupling: self.bridge_coupling.value(),
            mic_levels: [self.mic_player.value(), self.mic_close.value(), self.mic_room.value()],
            stereo_width: self.stereo_width.value(),
            action_noise: self.action_noise.value(),
            pedal_noise: self.pedal_noise.value(),
        }
    }

    /// Loudness of the room around the piano, see [`crate::core::AudioCore::set_room`].
    pub fn room(&self) -> f32 {
        self.reverb.value()
    }

    pub fn tables(&self) -> TableParams {
        TableParams {
            a4: self.a4.value(),
            stretch: self.stretch.value(),
            unison_cents: self.unison_cents.value(),
            strike_scale: self.strike_scale.value(),
            string_decay: self.string_decay.value(),
            board_damping: self.board_damping.value(),
            quality: match self.quality.value() {
                QualityParam::Eco => Quality::Eco,
                QualityParam::Standard => Quality::Standard,
                QualityParam::Ultra => Quality::Ultra,
            },
            ..TableParams::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use piano_engine::{LiveParams, TableParams};

    #[test]
    fn the_defaults_are_the_engines_defaults() {
        let p = ModalGrandParams::default();
        let (live, want) = (p.live(), LiveParams::default());
        assert!((live.volume - want.volume).abs() < 1.0e-6);
        assert_eq!(live.velocity_curve, want.velocity_curve);
        assert_eq!(live.hardness, want.hardness);
        assert_eq!(live.bridge_coupling, want.bridge_coupling);
        assert_eq!(live.mic_levels, want.mic_levels);
        assert_eq!(live.stereo_width, want.stereo_width);
        assert_eq!(live.action_noise, want.action_noise);
        assert_eq!(live.pedal_noise, want.pedal_noise);
        assert_eq!(p.tables(), TableParams::default());
        assert_eq!(p.room(), 1.0, "the piano stands in a room unless told otherwise");
    }

    #[test]
    fn volume_is_in_decibels() {
        let p = ModalGrandParams::default();
        assert_eq!(p.volume.value(), 0.0);
        assert_eq!(p.volume.unit(), " dB");
    }

    #[test]
    fn a_ratio_of_one_sits_in_the_middle_of_the_travel() {
        let p = ModalGrandParams::default();
        for param in [&p.string_decay, &p.board_damping, &p.bridge_coupling] {
            let at = param.unmodulated_normalized_value();
            assert!((at - 0.5).abs() < 0.01, "{} sits at {at}", param.name());
        }
    }

    #[test]
    fn every_parameter_reaches_its_own_field() {
        let v = ParamValues {
            volume_db: -6.0,
            velocity_curve: 1.7,
            hardness: 1.3,
            strike_scale: 1.2,
            unison_cents: 2.5,
            stretch: 0.7,
            a4: 432.0,
            string_decay: 1.5,
            board_damping: 2.8,
            bridge_coupling: 3.5,
            mic_player: 0.2,
            mic_close: 0.4,
            mic_room: 0.6,
            stereo_width: 0.8,
            action_noise: 1.1,
            pedal_noise: 1.9,
            reverb: 1.4,
            quality: QualityParam::Eco,
        };
        let all = [
            v.volume_db, v.velocity_curve, v.hardness, v.strike_scale, v.unison_cents, v.stretch, v.a4, v.string_decay,
            v.board_damping, v.bridge_coupling, v.mic_player, v.mic_close, v.mic_room, v.stereo_width, v.action_noise, v.pedal_noise,
            v.reverb,
        ];
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(a, b, "two parameters share a value, so a swap of them would pass");
            }
        }
        let p = ModalGrandParams::with_values(&v);
        let live = p.live();
        assert!((live.volume - 0.501).abs() < 0.001, "-6 dB is {}", live.volume);
        assert_eq!(live.velocity_curve, 1.7);
        assert_eq!(live.hardness, 1.3);
        assert_eq!(live.bridge_coupling, 3.5);
        assert_eq!(live.mic_levels, [0.2, 0.4, 0.6]);
        assert_eq!(live.stereo_width, 0.8);
        assert_eq!(live.action_noise, 1.1);
        assert_eq!(live.pedal_noise, 1.9);
        assert_eq!(p.room(), 1.4);
        let t = p.tables();
        assert_eq!(t.strike_scale, 1.2);
        assert_eq!(t.unison_cents, 2.5);
        assert_eq!(t.stretch, 0.7);
        assert_eq!(t.a4, 432.0);
        assert_eq!(t.string_decay, 1.5);
        assert_eq!(t.board_damping, 2.8);
        assert_eq!(t.quality, Quality::Eco);
        assert_eq!(t.tension_scale, TableParams::default().tension_scale);
        let ultra = ModalGrandParams::with_values(&ParamValues { quality: QualityParam::Ultra, ..v });
        assert_eq!(ultra.tables().quality, Quality::Ultra);
    }
}
