mod common;

use common::*;
use piano_engine::{Engine, EngineConfig, Pedal};

/// A short performance with notes and pedal, rendered in blocks of `block` samples.
fn play(block: usize) -> (Vec<f32>, Vec<f32>) {
    let mut e = Engine::new(SR, &EngineConfig::default());
    let n = (1.0 * SR) as usize;
    let (mut l, mut r) = (vec![0.0f32; n], vec![0.0f32; n]);
    let mut pos = 0;
    // (sample position, action)
    let script: [(usize, fn(&mut Engine)); 6] = [
        (0, |e| e.note_on(60, 0.7)),
        (9_600, |e| e.set_pedal(Pedal::Sustain, 1.0)),
        (9_600, |e| e.note_on(72, 0.9)),
        (24_000, |e| e.note_off(60, 0.4)),
        (24_000, |e| e.note_off(72, 0.4)),
        (33_600, |e| e.set_pedal(Pedal::Sustain, 0.0)),
    ];
    let mut next = 0;
    while pos < n {
        while next < script.len() && script[next].0 <= pos {
            (script[next].1)(&mut e);
            next += 1;
        }
        let until = if next < script.len() { script[next].0.min(n) } else { n };
        let end = (pos + block).min(until);
        e.process(&mut l[pos..end], &mut r[pos..end]);
        pos = end;
    }
    (l, r)
}

fn same_bits(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
}

#[test]
fn rendering_is_deterministic() {
    let (a, b) = (play(256), play(256));
    assert!(a.0.iter().any(|v| *v != 0.0));
    assert!(same_bits(&a.0, &b.0) && same_bits(&a.1, &b.1));
}

#[test]
fn block_size_does_not_change_the_output() {
    let (a, b) = (play(256), play(37));
    assert!(same_bits(&a.0, &b.0) && same_bits(&a.1, &b.1));
}

#[test]
fn engine_falls_asleep_after_the_last_note() {
    let mut e = Engine::new(SR, &EngineConfig::default());
    e.note_on(60, 0.8);
    run(&mut e, 0.5);
    e.note_off(60, 0.5);
    let out = run(&mut e, 12.0);
    assert_eq!(e.active_strings(), 0, "strings still awake");
    assert!(out[out.len() - 4800..].iter().all(|v| *v == 0.0), "output has not reached silence");
}
