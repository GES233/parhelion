use num_bigint::BigInt;
use num_traits::One;
use parhelion::temporal::{
    coord::{self, Coord},
    warp::{AssemblyError, Coverage, Interval, IntervalError, Piece, Warp},
};
use serde_json::{Map, Number, Value};
use std::str::FromStr;

pub type Call = fn(&str, &Value) -> Result<Value, String>;

pub fn load_suite(suite: &str) -> Vec<Value> {
    let root: Value =
        serde_json::from_str(include_str!("../../conformance/vectors/neumecore.json"))
            .expect("conformance vector JSON must be valid");
    assert_eq!(
        root.get("format").and_then(Value::as_str),
        Some("neumecore-conformance/1")
    );
    let vectors = root
        .get("vectors")
        .and_then(Value::as_array)
        .expect("vectors must be an array");
    assert_eq!(
        root.get("count").and_then(Value::as_u64),
        Some(vectors.len() as u64),
        "top-level vector count must match the payload"
    );
    vectors
        .iter()
        .filter(|vector| vector.get("suite").and_then(Value::as_str) == Some(suite))
        .cloned()
        .collect()
}

pub fn replay_suite(suite: &str, expected_count: usize, call: Call) -> (usize, usize) {
    let vectors = load_suite(suite);
    assert_eq!(
        vectors.len(),
        expected_count,
        "unexpected {suite} vector count"
    );

    let mut op_count = 0;
    let mut trace_count = 0;
    for vector in vectors {
        let id = vector.get("id").and_then(Value::as_str).unwrap_or("?");
        match vector.get("level").and_then(Value::as_str) {
            Some("op") => {
                op_count += 1;
                let op = required_string(&vector, "op");
                let args = vector.get("args").expect("op vector must contain args");
                let actual =
                    call(op, args).unwrap_or_else(|error| panic!("[{suite} {id}] {op}: {error}"));
                let expected = vector.get("expect").expect("op vector must contain expect");
                assert_values_equal(&format!("[{suite} {id}] {op}"), expected, &actual);
            }
            Some("trace") => {
                trace_count += 1;
                let steps = vector
                    .get("steps")
                    .and_then(Value::as_array)
                    .expect("trace vector must contain steps");
                for (index, step) in steps.iter().enumerate() {
                    let op = required_string(step, "op");
                    let args = step.get("args").expect("trace step must contain args");
                    let actual = call(op, args).unwrap_or_else(|error| {
                        panic!("[{suite} {id} step {index}] {op}: {error}")
                    });
                    let expected = step
                        .get("result")
                        .expect("trace step must contain a recorded result");
                    assert_values_equal(
                        &format!("[{suite} {id} step {index}] {op}"),
                        expected,
                        &actual,
                    );
                }
            }
            other => panic!("[{suite} {id}] unsupported vector level: {other:?}"),
        }
    }
    (op_count, trace_count)
}

fn required_string<'a>(value: &'a Value, field: &str) -> &'a str {
    value
        .get(field)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("missing string field `{field}`"))
}

fn assert_values_equal(location: &str, expected: &Value, actual: &Value) {
    assert_eq!(
        normalized(expected),
        normalized(actual),
        "{location}\nexpected: {expected}\n  actual: {actual}"
    );
}

fn normalized(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(normalized).collect()),
        Value::Object(fields) => {
            if fields.get("$args").is_none() {
                match fields.get("$tag").and_then(Value::as_str) {
                    Some("true") => return Value::Bool(true),
                    Some("false") => return Value::Bool(false),
                    _ => {}
                }
            }
            Value::Object(
                fields
                    .iter()
                    .map(|(key, value)| (key.clone(), normalized(value)))
                    .collect(),
            )
        }
        _ => value.clone(),
    }
}

pub fn big_int(value: &Value) -> Result<BigInt, String> {
    match value {
        Value::Number(number) => number
            .to_string()
            .parse()
            .map_err(|error| format!("invalid BigInt in {value}: {error}")),
        _ => Err(format!("expected integer, got {value}")),
    }
}

pub fn coord_value(value: &Value) -> Result<Coord, String> {
    if value.is_number() {
        return Ok(Coord::from_integer(big_int(value)?));
    }
    let fields = value
        .as_object()
        .ok_or_else(|| format!("expected coordinate, got {value}"))?;
    let num = big_int(fields.get("num").ok_or("coordinate is missing `num`")?)?;
    let den = big_int(fields.get("den").ok_or("coordinate is missing `den`")?)?;
    Ok(coord::div_int(num, den))
}

pub fn coord_json(value: &Coord) -> Value {
    if value.denom().is_one() {
        Value::Number(
            Number::from_str(&value.numer().to_string()).expect("BigInt must be a JSON integer"),
        )
    } else {
        let mut fields = Map::new();
        fields.insert(
            "num".into(),
            Value::Number(
                Number::from_str(&value.numer().to_string())
                    .expect("BigInt must be a JSON integer"),
            ),
        );
        fields.insert(
            "den".into(),
            Value::Number(
                Number::from_str(&value.denom().to_string())
                    .expect("BigInt must be a JSON integer"),
            ),
        );
        Value::Object(fields)
    }
}

pub fn tag(name: &str, args: Vec<Value>) -> Value {
    let mut fields = Map::new();
    fields.insert("$tag".into(), Value::String(name.into()));
    if !args.is_empty() {
        fields.insert("$args".into(), Value::Array(args));
    }
    Value::Object(fields)
}

pub fn interval(value: &Value) -> Result<Interval, String> {
    let items = array(value)?;
    if items.len() != 2 {
        return Err(format!("expected two interval endpoints, got {value}"));
    }
    Ok((coord_value(&items[0])?, coord_value(&items[1])?))
}

pub fn interval_json(value: &Interval) -> Value {
    Value::Array(vec![coord_json(&value.0), coord_json(&value.1)])
}

pub fn segments(value: &Value) -> Result<Vec<(Interval, Interval)>, String> {
    array(value)?
        .iter()
        .map(|segment| {
            let parts = array(segment)?;
            if parts.len() != 3 {
                return Err(format!(
                    "expected a flattened pair of intervals, got {segment}"
                ));
            }
            Ok((
                interval(&parts[0])?,
                (coord_value(&parts[1])?, coord_value(&parts[2])?),
            ))
        })
        .collect()
}

pub fn warp(value: &Value) -> Result<Warp, String> {
    let fields = value
        .as_object()
        .ok_or_else(|| format!("expected tagged Warp, got {value}"))?;
    match fields.get("$tag").and_then(Value::as_str) {
        Some("NeumeCore.Warp.identity") => Ok(Warp::Identity),
        Some("NeumeCore.Warp.pieces") => {
            let args = fields
                .get("$args")
                .and_then(Value::as_array)
                .ok_or("Warp.pieces is missing `$args`")?;
            if args.len() != 1 {
                return Err(format!("Warp.pieces expects one argument, got {value}"));
            }
            let pieces = array(&args[0])?
                .iter()
                .map(piece)
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Warp::Pieces(pieces))
        }
        other => Err(format!("unknown Warp constructor: {other:?}")),
    }
}

fn piece(value: &Value) -> Result<Piece, String> {
    let fields = value
        .as_object()
        .ok_or_else(|| format!("expected Piece object, got {value}"))?;
    let coordinate = |name: &str| -> Result<Coord, String> {
        coord_value(
            fields
                .get(name)
                .ok_or_else(|| format!("Piece is missing `{name}`"))?,
        )
    };
    Ok(Piece {
        old_start: coordinate("oldStart")?,
        old_stop: coordinate("oldStop")?,
        new_start: coordinate("newStart")?,
        new_stop: coordinate("newStop")?,
    })
}

pub fn warp_json(value: &Warp) -> Value {
    match value {
        Warp::Identity => tag("NeumeCore.Warp.identity", vec![]),
        Warp::Pieces(pieces) => tag(
            "NeumeCore.Warp.pieces",
            vec![Value::Array(pieces.iter().map(piece_json).collect())],
        ),
    }
}

fn piece_json(piece: &Piece) -> Value {
    let mut fields = Map::new();
    fields.insert("oldStart".into(), coord_json(&piece.old_start));
    fields.insert("oldStop".into(), coord_json(&piece.old_stop));
    fields.insert("newStart".into(), coord_json(&piece.new_start));
    fields.insert("newStop".into(), coord_json(&piece.new_stop));
    Value::Object(fields)
}

pub fn assembly_error_json(error: AssemblyError) -> Value {
    let name = match error {
        AssemblyError::InvalidSegment => "invalidSegment",
        AssemblyError::SegmentsOverlap => "segmentsOverlap",
        AssemblyError::NonMonotone => "nonMonotone",
    };
    tag(&format!("NeumeCore.AssemblyError.{name}"), vec![])
}

pub fn interval_error_json(error: IntervalError) -> Value {
    match error {
        IntervalError::InvalidInterval => tag("NeumeCore.IntervalError.invalidInterval", vec![]),
    }
}

pub fn coverage_json(coverage: &Coverage) -> Value {
    match coverage {
        Coverage::Ok(interval) => tag("NeumeCore.Coverage.ok", vec![interval_json(interval)]),
        Coverage::Clip { covered, lost } => tag(
            "NeumeCore.Coverage.clip",
            vec![intervals_json(covered), intervals_json(lost)],
        ),
        Coverage::Undefined => tag("NeumeCore.Coverage.undefined", vec![]),
    }
}

fn intervals_json(intervals: &[Interval]) -> Value {
    Value::Array(intervals.iter().map(interval_json).collect())
}

fn array(value: &Value) -> Result<&[Value], String> {
    value
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| format!("expected array, got {value}"))
}
