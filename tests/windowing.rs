mod common;

use common::{arguments, array, load_suite, object, replay_suite, required, string, version};
use parhelion::windowing::{
    ContentBlock, NoteSpan, RenderKey, Window, cached_render, cached_render_all, own_pair,
    ownership_loop, split_by, split_windows,
};
use serde_json::{Value, json};

fn note_span(value: &Value) -> Result<NoteSpan, String> {
    let fields = object(value)?;
    Ok(NoteSpan {
        id: string(required(fields, "id")?)?,
        start_tick: version(required(fields, "startTick")?)?,
        end_tick: version(required(fields, "endTick")?)?,
    })
}

fn note_spans(value: &Value) -> Result<Vec<NoteSpan>, String> {
    array(value)?.iter().map(note_span).collect()
}

fn content_block(value: &Value) -> Result<ContentBlock, String> {
    let fields = object(value)?;
    Ok(ContentBlock {
        start_tick: version(required(fields, "startTick")?)?,
        end_tick: version(required(fields, "endTick")?)?,
        notes: note_spans(required(fields, "notes")?)?,
    })
}

fn content_blocks(value: &Value) -> Result<Vec<ContentBlock>, String> {
    array(value)?.iter().map(content_block).collect()
}

fn window_json(window: &Window) -> Value {
    json!({
        "startTick": window.start_tick,
        "endTick": window.end_tick,
        "noteIds": window.note_ids,
    })
}

fn windows_json(windows: &[Window]) -> Value {
    Value::Array(windows.iter().map(window_json).collect())
}

fn content_block_json(block: &ContentBlock) -> Value {
    json!({
        "startTick": block.start_tick,
        "endTick": block.end_tick,
        "notes": block.notes.iter().map(|note| json!({
            "id": note.id,
            "startTick": note.start_tick,
            "endTick": note.end_tick,
        })).collect::<Vec<_>>(),
    })
}

fn content_blocks_json(blocks: &[ContentBlock]) -> Value {
    Value::Array(blocks.iter().map(content_block_json).collect())
}

type TestRenderKey = RenderKey<(u64, u64), u64>;

fn render_key(value: &Value) -> Result<TestRenderKey, String> {
    let fields = object(value)?;
    let [window, model] = arguments(required(fields, "inputs")?)?;
    Ok(RenderKey {
        inputs: (version(window)?, version(model)?),
        noise: version(required(fields, "noise")?)?,
    })
}

fn render_keys(value: &Value) -> Result<Vec<TestRenderKey>, String> {
    array(value)?.iter().map(render_key).collect()
}

fn contents(value: &Value) -> Result<Vec<(NoteSpan, String)>, String> {
    array(value)?
        .iter()
        .map(|content| {
            let [span, lyric] = arguments(content)?;
            Ok((note_span(span)?, string(lyric)?))
        })
        .collect()
}

fn demo_render(key: &TestRenderKey) -> u64 {
    key.inputs.0 * 100 + key.inputs.1 * 10 + key.noise
}

fn demo_cache(key: &TestRenderKey) -> Option<u64> {
    if key.inputs == (1, 2) && key.noise == 3 {
        Some(demo_render(key))
    } else {
        None
    }
}

fn call(op: &str, value: &Value) -> Result<Value, String> {
    match op {
        "NeumeCore.splitWindows" => {
            let [beat, notes] = arguments(value)?;
            Ok(windows_json(&split_windows(
                version(beat)?,
                &note_spans(notes)?,
            )))
        }
        "NeumeCore.Windowing.ownPair" => {
            let [threshold, beat, left, right] = arguments(value)?;
            let (left, right) = own_pair(
                version(threshold)?,
                version(beat)?,
                &content_block(left)?,
                &content_block(right)?,
            );
            Ok(json!([
                content_block_json(&left),
                content_block_json(&right)
            ]))
        }
        "NeumeCore.Windowing.ownershipLoop" => {
            let [threshold, beat, left, rights] = arguments(value)?;
            Ok(content_blocks_json(&ownership_loop(
                version(threshold)?,
                version(beat)?,
                &content_block(left)?,
                &content_blocks(rights)?,
            )))
        }
        "NeumeCore.Windowing.splitBy" => {
            let [beat, contents] = arguments(value)?;
            let contents = self::contents(contents)?;
            Ok(windows_json(&split_by(
                |(span, _lyric)| span.clone(),
                version(beat)?,
                &contents,
            )))
        }
        "NeumeCore.Replay.cachedRender" => Ok(json!(cached_render(
            demo_render,
            demo_cache,
            &render_key(value)?,
        ))),
        "NeumeCore.Replay.cachedRenderAll" => Ok(json!(cached_render_all(
            demo_render,
            demo_cache,
            &render_keys(value)?,
        ))),
        _ => Err(format!("unsupported op `{op}`")),
    }
}

#[test]
fn windowing_vectors_pass() {
    let expected_fixtures = vec![json!("toSpan"), json!("demoRender"), json!("demoCache")];
    for vector in load_suite("Windowing") {
        let fixtures = vector
            .get("fixtures")
            .and_then(Value::as_array)
            .expect("Windowing vector must declare fixtures");
        assert_eq!(
            fixtures, &expected_fixtures,
            "unknown Windowing fixture set"
        );
    }
    let (op_count, trace_count) = replay_suite("Windowing", 20, call);
    assert_eq!((op_count, trace_count), (14, 6));
    eprintln!("Windowing: 20/20 vectors passed (14 op, 6 trace)");
}
