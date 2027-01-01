//! `SeamSchema` 的可 serde 纯数据镜像，供 `DagSpec` 随 `GraphArchive`/`GeneratedArchive` 持久化。
//! 内核类型不派生 serde，边界只在这里做双向转换。

use parhelion::seam::{SeamInputSlot, SeamSchema};

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeamInputSlotSpec {
    pub name: String,
    pub value_schema: String,
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

impl SeamInputSlotSpec {
    pub fn to_kernel(&self) -> SeamInputSlot {
        SeamInputSlot {
            name: self.name.clone(),
            value_schema: self.value_schema.clone(),
            required: self.required,
            source: self.source.clone(),
        }
    }

    pub fn from_kernel(slot: &SeamInputSlot) -> Self {
        Self {
            name: slot.name.clone(),
            value_schema: slot.value_schema.clone(),
            required: slot.required,
            source: slot.source.clone(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeamSchemaSpec {
    pub id: String,
    pub version: u64,
    pub inputs: Vec<SeamInputSlotSpec>,
}

impl SeamSchemaSpec {
    pub fn to_kernel(&self) -> SeamSchema {
        SeamSchema {
            id: self.id.clone(),
            version: self.version,
            inputs: self
                .inputs
                .iter()
                .map(SeamInputSlotSpec::to_kernel)
                .collect(),
        }
    }

    pub fn from_kernel(schema: &SeamSchema) -> Self {
        Self {
            id: schema.id.clone(),
            version: schema.version,
            inputs: schema
                .inputs
                .iter()
                .map(SeamInputSlotSpec::from_kernel)
                .collect(),
        }
    }
}

impl From<&SeamSchema> for SeamSchemaSpec {
    fn from(schema: &SeamSchema) -> Self {
        Self::from_kernel(schema)
    }
}

impl From<&SeamSchemaSpec> for SeamSchema {
    fn from(spec: &SeamSchemaSpec) -> Self {
        spec.to_kernel()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirror_roundtrips_and_preserves_explicit_none_source() {
        let kernel = SeamSchema {
            id: "mix".into(),
            version: 3,
            inputs: vec![
                SeamInputSlot {
                    name: "a".into(),
                    value_schema: "v1".into(),
                    required: true,
                    source: Some("srcA".into()),
                },
                SeamInputSlot {
                    name: "b".into(),
                    value_schema: "v2".into(),
                    required: false,
                    source: None,
                },
            ],
        };
        let spec = SeamSchemaSpec::from_kernel(&kernel);
        assert_eq!(spec.to_kernel(), kernel);
        assert_eq!(
            SeamSchemaSpec::from_kernel(&SeamSchema::from(&spec)).to_kernel(),
            kernel
        );
        let json = serde_json::to_string(&spec).unwrap();
        assert!(!json.contains("\"source\":null"));
        assert_eq!(serde_json::from_str::<SeamSchemaSpec>(&json).unwrap(), spec);
        assert!(
            serde_json::from_str::<SeamSchemaSpec>(
                r#"{"id":"mix","version":1,"inputs":[],"extra":1}"#
            )
            .is_err()
        );
    }
}
