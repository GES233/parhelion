mod common;

use common::*;
use parhelion::temporal::{coord, warp::Warp};
use serde_json::{Value, json};

fn arguments<const N: usize>(value: &Value) -> Result<[&Value; N], String> {
    let items = value
        .as_array()
        .ok_or_else(|| format!("expected {N} arguments, got {value}"))?;
    if items.len() != N {
        return Err(format!(
            "expected {N} arguments, got {} in {value}",
            items.len()
        ));
    }
    let mut items = items.iter();
    Ok(std::array::from_fn(|_| {
        items.next().expect("argument length was checked")
    }))
}

fn call(op: &str, value: &Value) -> Result<Value, String> {
    match op {
        "Rat.divInt" => {
            let [num, den] = arguments(value)?;
            Ok(coord_json(&coord::div_int(big_int(num)?, big_int(den)?)))
        }
        "Rat.add" => {
            let [lhs, rhs] = arguments(value)?;
            Ok(coord_json(&coord::add(
                &coord_value(lhs)?,
                &coord_value(rhs)?,
            )))
        }
        "Rat.mul" => {
            let [lhs, rhs] = arguments(value)?;
            Ok(coord_json(&coord::mul(
                &coord_value(lhs)?,
                &coord_value(rhs)?,
            )))
        }
        "Rat.div" => {
            let [lhs, rhs] = arguments(value)?;
            Ok(coord_json(&coord::div(
                &coord_value(lhs)?,
                &coord_value(rhs)?,
            )))
        }
        "NeumeCore.Coord.ofFraction" => {
            let [num, den] = arguments(value)?;
            Ok(match coord::of_fraction(big_int(num)?, big_int(den)?) {
                Ok(value) => json!({ "ok": coord_json(&value) }),
                Err(coord::CoordError::ZeroDenominator) => {
                    json!({ "error": tag("NeumeCore.CoordError.zeroDenominator", vec![]) })
                }
            })
        }
        "NeumeCore.Coord.wire" => Ok(Value::String(coord::wire(&coord_value(value)?))),
        "NeumeCore.Warp.Valid" => Ok(Value::Bool(warp(value)?.valid())),
        "NeumeCore.Warp.evalAt" => {
            let [warp_value, coord_arg] = arguments(value)?;
            let result = warp(warp_value)?.eval_at(&coord_value(coord_arg)?);
            Ok(result.as_ref().map_or(Value::Null, coord_json))
        }
        "NeumeCore.Warp.compose" => {
            let [outer, inner] = arguments(value)?;
            Ok(warp_json(&Warp::compose(&warp(outer)?, &warp(inner)?)))
        }
        "NeumeCore.Warp.invert" => Ok(warp_json(&warp(value)?.invert())),
        "NeumeCore.Warp.fromSegments" => match Warp::from_segments(&segments(value)?) {
            Ok(value) => Ok(json!({ "ok": warp_json(&value) })),
            Err(error) => Ok(json!({ "error": assembly_error_json(error) })),
        },
        "NeumeCore.Warp.fromSpan" => {
            // 单个 `Interval × Interval` 参数按 Lean 的右结合 Prod 展平。
            let [old_span, new_start, new_stop] = arguments(value)?;
            let new_span = (coord_value(new_start)?, coord_value(new_stop)?);
            match Warp::from_span(&interval(old_span)?, &new_span) {
                Ok(value) => Ok(json!({ "ok": warp_json(&value) })),
                Err(error) => Ok(json!({ "error": assembly_error_json(error) })),
            }
        }
        "NeumeCore.Warp.mapInterval" => {
            let [warp_value, start, stop] = arguments(value)?;
            let result = warp(warp_value)?.map_interval(&coord_value(start)?, &coord_value(stop)?);
            Ok(match result {
                Ok(coverage) => json!({ "ok": coverage_json(&coverage) }),
                Err(error) => json!({ "error": interval_error_json(error) }),
            })
        }
        _ => Err(format!("unsupported op `{op}`")),
    }
}

#[test]
fn coord_warp_vectors_pass() {
    let (op_count, trace_count) = replay_suite("CoordWarp", 46, call);
    assert_eq!((op_count, trace_count), (43, 3));
    eprintln!("CoordWarp: 46/46 vectors passed (43 op, 3 trace)");
}
