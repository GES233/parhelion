use super::{DagSpec, Edit, ExtraValue, GraphInstance};
use parhelion_app::GenerationGraphRef;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub mod pin_kinds {
    use parhelion_app::PinKind;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[serde(remote = "PinKind")]
    enum Kind {
        PitchOffset,
        ScorePitch,
        PitchCurve,
        Duration,
        ModelOutput,
    }

    #[derive(Serialize, Deserialize)]
    struct Saved(#[serde(with = "Kind")] PinKind);

    pub fn serialize<Writer: Serializer>(
        pins: &[PinKind],
        writer: Writer,
    ) -> Result<Writer::Ok, Writer::Error> {
        pins.iter()
            .copied()
            .map(Saved)
            .collect::<Vec<_>>()
            .serialize(writer)
    }

    pub fn deserialize<'de, Reader: Deserializer<'de>>(
        reader: Reader,
    ) -> Result<Vec<PinKind>, Reader::Error> {
        Ok(Vec::<Saved>::deserialize(reader)?
            .into_iter()
            .map(|saved| saved.0)
            .collect())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Template {
    pub provider: String,
    pub version: String,
    pub resources: BTreeMap<String, String>,
    pub spec: DagSpec,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Revision {
    parent: u64,
    edits: Vec<Edit>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedGraph {
    graph_id: u64,
    template: Template,
    revisions: Vec<Revision>,
    current: u64,
}

impl SavedGraph {
    pub fn restore(self) -> Result<GraphArchive, String> {
        let mut graph = GraphArchive::new(self.graph_id, self.template)?;
        for revision in self.revisions {
            graph
                .append(revision.parent, revision.edits)?
                .ok_or("生成图版本不允许空变更")?;
        }
        graph.select(self.current)?;
        Ok(graph)
    }
}

#[derive(Clone, Debug)]
pub struct GraphArchive {
    saved: SavedGraph,
    instances: Vec<GraphInstance>,
}

impl GraphArchive {
    pub fn resolve(&self, reference: GenerationGraphRef) -> Result<&GraphInstance, String> {
        if self.saved.graph_id != reference.graph_id {
            return Err(format!("生成图身份不匹配：{}", reference.graph_id));
        }
        self.instance(reference.revision)
    }

    pub fn saved_at(&self, reference: GenerationGraphRef) -> Result<SavedGraph, String> {
        self.resolve(reference)?;
        let mut saved = self.saved.clone();
        saved.current = reference.revision;
        Ok(saved)
    }

    pub fn new(graph_id: u64, template: Template) -> Result<Self, String> {
        if template.provider.trim().is_empty()
            || template.version.trim().is_empty()
            || template
                .resources
                .iter()
                .any(|(key, value)| key.trim().is_empty() || value.trim().is_empty())
        {
            return Err("生成图模板缺少提供者、版本或资源身份".into());
        }
        let root = template.spec.instantiate()?;
        Ok(Self {
            saved: SavedGraph {
                graph_id,
                template,
                revisions: Vec::new(),
                current: 0,
            },
            instances: vec![root],
        })
    }

    pub fn provider(&self) -> &str {
        &self.saved.template.provider
    }

    pub fn reference(&self) -> GenerationGraphRef {
        GenerationGraphRef {
            graph_id: self.saved.graph_id,
            revision: self.saved.current,
        }
    }

    pub fn saved(&self) -> &SavedGraph {
        &self.saved
    }

    pub fn current(&self) -> &GraphInstance {
        &self.instances[self.saved.current as usize]
    }

    /// 全部已持久化图 revision 引用（按 revision 升序确定顺序）。
    pub fn revision_refs(&self) -> Vec<GenerationGraphRef> {
        (0..self.instances.len())
            .map(|index| GenerationGraphRef {
                graph_id: self.saved.graph_id,
                revision: index as u64,
            })
            .collect()
    }

    fn instance(&self, revision: u64) -> Result<&GraphInstance, String> {
        usize::try_from(revision)
            .ok()
            .and_then(|index| self.instances.get(index))
            .ok_or_else(|| format!("未知生成图版本 {}@{revision}", self.saved.graph_id))
    }

    pub fn select(&mut self, revision: u64) -> Result<(), String> {
        self.instance(revision)?;
        self.saved.current = revision;
        Ok(())
    }

    pub fn append(
        &mut self,
        parent: u64,
        edits: Vec<Edit>,
    ) -> Result<Option<GenerationGraphRef>, String> {
        let mut next = self.instance(parent)?.clone();
        let Some(change) = next.commit(edits)? else {
            return Ok(None);
        };
        let invalid =
            |value: &ExtraValue| matches!(value, ExtraValue::Float(number) if !number.is_finite());
        if change.edits.iter().any(|edit| match edit {
            Edit::Add(node) | Edit::Replace(node) => node.params.values().any(invalid),
            Edit::Parameter { value, .. } => value.as_ref().is_some_and(invalid),
            _ => false, // Seam 已由 commit 中的 draft.validate() 校验
        }) {
            return Err("生成图变更含非有限参数".into());
        }
        self.saved.current = self.instances.len() as u64;
        self.saved.revisions.push(Revision {
            parent,
            edits: change.edits,
        });
        self.instances.push(next);
        Ok(Some(self.reference()))
    }
}

#[cfg(test)]
pub fn test_archive() -> GraphArchive {
    use crate::adapter::{AcousticAdapter, chimera::ChimeraAdapter};
    GraphArchive::new(
        7,
        Template {
            provider: "chimera".into(),
            version: "1".into(),
            resources: BTreeMap::from([("voice".into(), "voice-v2".into())]),
            spec: ChimeraAdapter::new().dag_spec(),
        },
    )
    .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_preserves_siblings_and_unregistered_kinds() {
        let mut archive = test_archive();
        let mut node = archive.current().spec().stages[0].clone();
        node.kind = "external:predictor".into();
        archive
            .append(0, vec![Edit::Replace(node.clone())])
            .unwrap();
        archive
            .append(
                0,
                vec![Edit::Parameter {
                    stage: node.id.clone(),
                    key: "weight".into(),
                    value: Some(ExtraValue::Float(0.12345678901234568)),
                }],
            )
            .unwrap();
        let sibling = archive.current().spec().clone();
        archive.select(1).unwrap();
        let json = serde_json::to_string(archive.saved()).unwrap();
        let mut restored = serde_json::from_str::<SavedGraph>(&json)
            .unwrap()
            .restore()
            .unwrap();
        assert_eq!(restored.reference(), archive.reference());
        assert_eq!(restored.current().spec().stages[0], node);
        assert_eq!(restored.saved().template.resources["voice"], "voice-v2");
        restored.select(2).unwrap();
        assert_eq!(restored.current().spec(), &sibling);
    }

    #[test]
    fn rejects_invalid_revisions_and_transient_nonfinite_values() {
        let mut archive = test_archive();
        let mut node = archive.current().spec().stages[0].clone();
        node.params
            .insert("weight".into(), ExtraValue::Float(f64::NAN));
        let fix = Edit::Parameter {
            stage: node.id.clone(),
            key: "weight".into(),
            value: Some(ExtraValue::Int(1)),
        };
        assert!(
            archive
                .append(0, vec![Edit::Replace(node), fix.clone()])
                .is_err()
        );
        assert_eq!(archive.reference().revision, 0);
        archive.append(0, vec![fix]).unwrap();
        let mut saved = archive.saved().clone();
        saved.current = 2;
        assert!(saved.clone().restore().is_err());
        saved.current = 0;
        saved.revisions[0].parent = 1;
        assert!(saved.clone().restore().is_err());
        saved.revisions[0].parent = 0;
        saved.revisions[0].edits.clear();
        assert!(saved.restore().is_err());
    }
}
