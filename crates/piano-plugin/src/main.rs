//! The standalone program. Without options for the audio device it first looks at the default
//! output device and picks a sample rate and period size that device can run, because nih-plug's
//! fixed 48 kHz and 512 samples fail on many Windows devices (shared-mode WASAPI only runs at the
//! device's own mix rate, and delivers callbacks larger than a small requested period).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use nih_plug::prelude::*;
use piano_plugin::ModalGrand;

/// Options that choose the device, its rate or its period; any of them turns the probe off.
const DEVICE_OPTIONS: [&str; 7] = ["--sample-rate", "--period-size", "--output-device", "--backend", "-r", "-p", "-b"];
/// Options after which the program does not run audio at all.
const INFO_OPTIONS: [&str; 4] = ["--help", "-h", "--version", "-V"];
/// Shortest period tried first, in seconds.
const FIRST_PERIOD_SECONDS: f64 = 0.010;
/// How long each probe stream runs.
const PROBE_TIME: Duration = Duration::from_millis(300);

fn main() {
    let mut args: Vec<String> = std::env::args().collect();
    if wants_probe(args.get(1..).unwrap_or(&[])) {
        if let Some(choice) = probe() {
            println!("{}: {}", piano_plugin::NAME, choice.describe());
            if let Some(line) = engine_line(choice.sample_rate) {
                println!("{}: {line}", piano_plugin::NAME);
            }
            args.extend(choice.args());
        }
    }
    nih_export_standalone_with_args::<ModalGrand, _>(args);
}

/// True when no option the user gave chooses the device, its rate or its period.
fn wants_probe(args: &[String]) -> bool {
    !args.iter().any(|a| {
        let name = a.split('=').next().unwrap_or(a);
        let short_with_value = a.len() > 2 && !a.starts_with("--") && DEVICE_OPTIONS[4..].iter().any(|o| a.starts_with(o));
        DEVICE_OPTIONS.contains(&name) || INFO_OPTIONS.contains(&name) || short_with_value
    })
}

/// At host rates where the engine runs at a base rate, a line saying so; `None` otherwise.
fn engine_line(host_rate: u32) -> Option<String> {
    let factor = piano_plugin::core::rate_factor(host_rate as f32) as u32;
    (factor > 1).then(|| format!("engine at {} Hz, interpolated to {host_rate} Hz", host_rate / factor))
}

/// The period to try first at `sample_rate`: the power of two that holds 10 ms.
fn first_period(sample_rate: u32) -> u32 {
    ((sample_rate as f64 * FIRST_PERIOD_SECONDS).ceil() as u32).next_power_of_two()
}

/// Given a requested period and the largest callback the device delivered for it, `None` if it
/// fits, else the next period to try: the power of two that holds the callback.
fn next_period(period: u32, largest_callback: u32) -> Option<u32> {
    (largest_callback > period).then(|| largest_callback.next_power_of_two())
}

struct Choice {
    device: String,
    /// The device is not the default one and must be named on the command line.
    named: bool,
    /// The default device's name, when another one was chosen.
    default: String,
    sample_rate: u32,
    period: u32,
}

impl Choice {
    /// The line printed at start: which device, whether it is the default one, rate and period.
    fn describe(&self) -> String {
        let device = if self.named {
            format!("the default device \"{}\" is not stereo, using \"{}\"", self.default, self.device)
        } else {
            format!("default device \"{}\"", self.device)
        };
        format!("{device} at {} Hz, period {} samples (chosen by probing; command-line options override this)", self.sample_rate, self.period)
    }

    fn args(&self) -> Vec<String> {
        let mut a = vec!["--sample-rate".to_string(), self.sample_rate.to_string(), "--period-size".to_string(), self.period.to_string()];
        if self.named {
            a.push("--output-device".to_string());
            a.push(self.device.clone());
        }
        a
    }
}

fn is_stereo(device: &cpal::Device) -> bool {
    device.default_output_config().map(|c| c.channels() == 2).unwrap_or(false)
}

/// Find a stereo output device (the default one if it is stereo), its mix rate, and a period
/// that holds every callback the device delivers. `None` leaves nih-plug's defaults alone.
fn probe() -> Option<Choice> {
    let host = cpal::default_host();
    let default = host.default_output_device()?;
    let default_name = default.name().unwrap_or_default();
    let (device, named) = if is_stereo(&default) { (default, false) } else { (host.output_devices().ok()?.find(is_stereo)?, true) };
    let name = device.name().ok()?;
    let sample_rate = device.default_output_config().ok()?.sample_rate().0;
    let mut period = first_period(sample_rate);
    for _ in 0..4 {
        let largest = largest_callback(&device, sample_rate, period)?;
        match next_period(period, largest) {
            None => return Some(Choice { device: name, named, default: default_name, sample_rate, period }),
            Some(p) => period = p,
        }
    }
    None
}

/// Open a silent stream as nih-plug will (stereo, `f32`, fixed buffer) for a moment and return
/// the largest callback in frames.
fn largest_callback(device: &cpal::Device, sample_rate: u32, period: u32) -> Option<u32> {
    let config = cpal::StreamConfig { channels: 2, sample_rate: cpal::SampleRate(sample_rate), buffer_size: cpal::BufferSize::Fixed(period) };
    let largest = Arc::new(AtomicUsize::new(0));
    let seen = largest.clone();
    let stream = device
        .build_output_stream(
            &config,
            move |data: &mut [f32], _| {
                data.fill(0.0);
                seen.fetch_max(data.len() / 2, Ordering::Relaxed);
            },
            |_| {},
            None,
        )
        .ok()?;
    stream.play().ok()?;
    std::thread::sleep(PROBE_TIME);
    drop(stream);
    match largest.load(Ordering::Relaxed) {
        0 => None,
        n => Some(n as u32),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn options_for_the_device_turn_the_probe_off() {
        assert!(wants_probe(&args(&[])));
        assert!(wants_probe(&args(&["--midi-input", "Piano", "--dpi-scale", "1.5"])));
        for given in [&["--sample-rate", "44100"][..], &["--period-size=1024"], &["--output-device", ""], &["--backend", "dummy"], &["-r", "44100"], &["-p2048"], &["-b", "wasapi"], &["--help"], &["-h"]] {
            assert!(!wants_probe(&args(given)), "{given:?}");
        }
    }

    #[test]
    fn the_printed_line_says_whether_the_device_is_the_default_one() {
        let mut c = Choice { device: "Speakers".into(), named: false, default: String::new(), sample_rate: 48_000, period: 512 };
        assert!(c.describe().starts_with("default device \"Speakers\" at 48000 Hz, period 512 samples"), "{}", c.describe());
        c.named = true;
        c.default = "Surround".into();
        assert!(c.describe().starts_with("the default device \"Surround\" is not stereo, using \"Speakers\" at 48000 Hz"), "{}", c.describe());
    }

    #[test]
    fn above_80_khz_a_second_line_names_the_engine_rate() {
        assert_eq!(engine_line(48_000), None);
        assert_eq!(engine_line(44_100), None);
        assert_eq!(engine_line(96_000).as_deref(), Some("engine at 48000 Hz, interpolated to 96000 Hz"));
        assert_eq!(engine_line(192_000).as_deref(), Some("engine at 48000 Hz, interpolated to 192000 Hz"));
        assert_eq!(engine_line(176_400).as_deref(), Some("engine at 44100 Hz, interpolated to 176400 Hz"));
    }

    #[test]
    fn the_period_grows_until_it_holds_the_callbacks() {
        assert_eq!(first_period(48_000), 512);
        assert_eq!(first_period(44_100), 512);
        assert_eq!(first_period(192_000), 2048);
        assert_eq!(next_period(512, 480), None);
        assert_eq!(next_period(512, 512), None);
        assert_eq!(next_period(512, 1056), Some(2048));
        assert_eq!(next_period(4096, 4224), Some(8192));
    }
}
