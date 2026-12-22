//! Physically modelled grand piano: real-time engine.
//!
//! ```
//! use piano_engine::{Engine, EngineConfig, Pedal};
//!
//! let mut piano = Engine::new(48_000.0, &EngineConfig::default());
//! piano.set_pedal(Pedal::Sustain, 1.0);
//! piano.note_on(60, 0.6); // middle C, velocity 0 to 1
//!
//! let (mut left, mut right) = (vec![0.0f32; 512], vec![0.0f32; 512]);
//! piano.process(&mut left, &mut right);
//! assert!(left.iter().any(|v| *v != 0.0));
//! ```
//!
//! `docs/how-it-works.md` explains the model.

pub mod action;
pub mod along;
pub mod board;
pub mod engine;
pub mod geometry;
pub mod hammer;
pub mod instrument;
pub mod kernels;
pub mod limiter;
pub mod rng;
pub mod room;
pub mod soundboard_data;
pub mod tables;
pub mod vis;

pub use action::Pedal;
pub use engine::{Engine, EngineConfig, LiveParams};
pub use instrument::Instrument;
pub use limiter::Limiter;
pub use room::Room;
pub use soundboard_data::SoundboardData;
pub use tables::{Quality, TableParams, Tables};
pub use vis::VisSnapshot;
