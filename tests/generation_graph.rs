mod common;

use common::{arguments, load_suite, string, svs::*, tag, version};
use parhelion::{
    editing::command::execute_replay_default,
    generation_graph::{self, Error},
    history::lookup_node,
    pin_lifecycle::SvsHistory,
};
use serde_json::{Value, json};

fn call(op: &str, args: &Value) -> Result<Value, String> {
    let result = match op {
        "NeumeCore.GenerationGraph.set" => {
            let [state, expected, track, target] = arguments(args)?;
            match generation_graph::set(
                &history(state)?,
                version(expected)?,
                &string(track)?,
                graph_ref(target)?,
            ) {
                Ok(next) => json!({"ok":history_json(&next)}),
                Err(Error::History(reason)) => {
                    json!({"error":tag("NeumeCore.GenerationGraph.Error.history", vec![history_error_json(&reason)])})
                }
                Err(Error::NotVocal(id)) => {
                    json!({"error":tag("NeumeCore.GenerationGraph.Error.notVocal", vec![json!(id)])})
                }
            }
        }
        "NeumeCore.History.undo" => {
            json!({"ok":history_json(&history(args)?.undo(execute_replay_default).map_err(|reason|format!("{reason:?}"))?)})
        }
        "NeumeCore.History.restore" => {
            json!({"ok":history_json(&history_snapshot(args)?.restore(execute_replay_default).map_err(|reason|format!("{reason:?}"))?)})
        }
        "NeumeCore.History.stateAt" => {
            let [state, index] = arguments(args)?;
            json!({"ok":workspace_json(&history(state)?.state_at(version(index)?,execute_replay_default).map_err(|reason|format!("{reason:?}"))?)})
        }
        _ => return Err(format!("unknown operation {op}")),
    };
    Ok(result)
}

fn lead(state: &SvsHistory) -> Value {
    extras_json(generation_graph::read(&state.present, "lead").unwrap())
}

#[test]
fn generation_graph_vectors() {
    let vectors = load_suite("GenerationGraph");
    assert_eq!(vectors.len(), 6);
    for vector in vectors {
        assert_eq!(vector["fixtures"], json!(["defaultPatchIdMinter"]));
        assert_eq!(vector["level"], "trace");
        let mut results = Vec::new();
        for step in vector["steps"].as_array().unwrap() {
            let actual = call(step["op"].as_str().unwrap(), &step["args"]).unwrap();
            assert_eq!(actual, step["result"], "{}", vector["id"]);
            results.push(actual);
        }
        let state = |index: usize| history(&results[index]["ok"]).unwrap();
        let actual = match vector["id"].as_str().unwrap() {
            "GG01" => json!([state(0).seq,state(0).cursor,{"ok":lead(&state(0))}]),
            "GG02" | "GG03" | "GG04" => results[0].clone(),
            "GG05" => {
                let restored = state(2);
                let sibling = workspace(&results[3]["ok"]).unwrap();
                let parent = lookup_node(&restored.nodes, 2).unwrap().parent;
                json!([
                    restored.cursor,
                    parent,
                    [
                        lead(&state(0)),
                        extras_json(generation_graph::read(&sibling, "lead").unwrap()),
                        lead(&restored)
                    ]
                ])
            }
            "GG06" => json!([state(0).seq,{"ok":lead(&state(0))}]),
            other => panic!("unknown trace {other}"),
        };
        assert_eq!(actual, vector["expect"]);
    }
}
