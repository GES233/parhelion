//! Host-boundary pitch projections for the demo.
//!
//! The authoritative note and pin values keep exact [`Pitch`] / [`PitchValue`].
//! Display, audio and MIDI key-number code in this workspace should pass through
//! these explicit projections instead of storing a rounded value back into the
//! session. A pure-ratio pitch uses A4 = 440 Hz (MIDI 69) as the reference for
//! the semitone display/audio grid.

use num_bigint::BigInt;
use parhelion::{pin_lifecycle::PitchValue, pitch::Pitch, temporal::coord::Coord};
use parhelion_app::{CurvePoint, LocalPoint};
use serde_json::{Value, json};

pub const REFERENCE_MIDI: f64 = 69.0;

fn coord_f64(value: &Coord) -> f64 {
    let numerator = value.numer().to_string().parse::<f64>().unwrap_or(f64::NAN);
    let denominator = value.denom().to_string().parse::<f64>().unwrap_or(f64::NAN);
    numerator / denominator
}

fn ratio_f64(value: &Pitch) -> Option<f64> {
    match value {
        Pitch::Midi(semitones) => Some(coord_f64(semitones)),
        Pitch::Ratio(ratio) => {
            let ratio = coord_f64(ratio);
            (ratio > 0.0).then(|| REFERENCE_MIDI + 12.0 * ratio.log2())
        }
    }
}

/// Display/audio semitone coordinate. Ratio values are projected relative to A4.
pub fn semitone_f64(value: &Pitch) -> f64 {
    ratio_f64(value).unwrap_or(f64::NAN)
}

pub fn semitone_f32(value: &Pitch) -> f32 {
    semitone_f64(value) as f32
}

/// Explicit MIDI key-number projection for the demo's numeric exchange paths.
///
/// Integer MIDI values round exactly to themselves. Non-integer and ratio
/// pitches are rounded to the nearest key and must not be treated as a lossless
/// persistence or import representation.
pub fn midi_key(value: &Pitch) -> i64 {
    let projected = semitone_f64(value);
    if projected.is_nan() {
        69
    } else {
        projected.round() as i64
    }
}

/// Semitone-grid transposition preserving the MIDI domain.
///
/// A ratio has no exact rational result for a semitone multiplier, so the UI's
/// grid operation deliberately leaves it untouched. Exact ratio editing belongs
/// to a ratio-aware host path.
pub fn transpose_semitones(value: &Pitch, delta: i64) -> Pitch {
    match value {
        Pitch::Midi(semitones) => Pitch::Midi(semitones + Coord::from_integer(BigInt::from(delta))),
        Pitch::Ratio(_) => value.clone(),
    }
}

/// Clamp a MIDI-domain pitch to the roll's visible key range; ratio pitches are
/// not on that grid and are returned unchanged.
pub fn clamp_semitones(value: &Pitch, low: i64, high: i64) -> Pitch {
    match value {
        Pitch::Midi(semitones) => {
            let projected = coord_f64(semitones);
            if projected < low as f64 {
                Pitch::from(low)
            } else if projected > high as f64 {
                Pitch::from(high)
            } else {
                value.clone()
            }
        }
        Pitch::Ratio(_) => value.clone(),
    }
}

fn value_semitone_f64(value: &PitchValue) -> f64 {
    match value {
        PitchValue::Absolute(pitch) => semitone_f64(pitch),
        PitchValue::Offset(offset) => coord_f64(offset),
    }
}

/// Display/audio milli-semitones; exact integers are preserved, ratio uses the
/// explicit A4 projection above.
pub fn local_milli(point: &LocalPoint) -> i64 {
    point
        .value_milli()
        .unwrap_or_else(|| (value_semitone_f64(&point.value) * 1000.0).round() as i64)
}

pub fn curve_milli(point: &CurvePoint) -> i64 {
    point
        .value_milli()
        .unwrap_or_else(|| (value_semitone_f64(&point.value) * 1000.0).round() as i64)
}

pub fn local_semitone_f32(point: &LocalPoint) -> f32 {
    local_milli(point) as f32 / 1000.0
}

pub fn curve_semitone_f32(point: &CurvePoint) -> f32 {
    curve_milli(point) as f32 / 1000.0
}

/// Offset-channel value from milli-semitones.
pub fn offset_value_milli(value_milli: i64) -> PitchValue {
    PitchValue::Offset(Coord::new(BigInt::from(value_milli), BigInt::from(1000)))
}

fn coord_json(value: &Coord) -> Value {
    json!({
        "num": value.numer().to_string(),
        "den": value.denom().to_string(),
    })
}

/// Lossless exact encoding of a `Pitch` for source fingerprints and caches.
/// Unlike display/MIDI projections, this never rounds semitone coordinates and
/// keeps the MIDI and ratio domains distinct.
pub fn pitch_json(value: &Pitch) -> Value {
    match value {
        Pitch::Midi(semitones) => json!({ "kind": "midi", "value": coord_json(semitones) }),
        Pitch::Ratio(ratio) => json!({ "kind": "ratio", "value": coord_json(ratio) }),
    }
}

/// Lossless exact encoding of a `PitchValue` for source fingerprints.
pub fn pitch_value_json(value: &PitchValue) -> Value {
    match value {
        PitchValue::Absolute(pitch) => {
            json!({ "domain": "absolute", "value": pitch_json(pitch) })
        }
        PitchValue::Offset(offset) => {
            json!({ "domain": "offset", "value": coord_json(offset) })
        }
    }
}
