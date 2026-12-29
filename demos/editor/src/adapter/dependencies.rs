//! Installed, immutable resources for the built-in provider. No project data is trusted as evidence.
use super::execution::Identity;
use std::{collections::BTreeMap, sync::OnceLock};

pub fn dictionary() -> Result<&'static str, String> {
    static LOADED: OnceLock<Result<String, String>> = OnceLock::new();
    LOADED
        .get_or_init(|| match std::env::var_os("CHIMERA_MANDARIN_DICT") {
            None => Ok(String::new()),
            Some(path) => std::fs::read_to_string(&path)
                .map_err(|error| format!("普通话词典 {:?} 不可用：{error}", path)),
        })
        .as_deref()
        .map_err(Clone::clone)
}

pub fn installed(kind: &str) -> Result<Identity, String> {
    if !matches!(
        kind,
        "chimera.phonemize"
            | "chimera.duration_predict"
            | "chimera.duration_pins"
            | "chimera.timeline"
            | "chimera.artic_plan"
            | "chimera.pitch_stage"
            | "chimera.pitch_pins"
            | "chimera.vocal_tract_render"
            | "chimera.stepped"
            | "chimera.default"
            | "chimera.portamento"
    ) {
        return Err(format!("未安装节点实现：{kind}"));
    }
    // Chimera is statically linked. The running executable covers its code and built-in tables.
    // Keep this snapshot for the process lifetime, just like a loaded plugin/module.
    static BINARY: OnceLock<Result<String, String>> = OnceLock::new();
    let digest = BINARY
        .get_or_init(|| {
            let path = std::env::current_exe().map_err(|error| error.to_string())?;
            let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
            Ok(parhelion_host::tagged_sha256(
                "parhelion.builtin-executable.v1",
                &bytes,
            ))
        })
        .as_ref()
        .map_err(Clone::clone)?;
    let mut resources = BTreeMap::from([("builtin-executable".into(), digest.clone())]);
    if kind == "chimera.phonemize" {
        resources.insert(
            "mandarin-overlay".into(),
            parhelion_host::tagged_sha256(
                "parhelion.mandarin-overlay.v1",
                dictionary()?.as_bytes(),
            ),
        );
    }
    Ok(Identity {
        version: "chimera.v1".into(),
        resources,
    })
}

/// An explicit graph edit, never an automatic repair during load/render.
pub fn select_installed(node: &super::StageNodeSpec) -> Result<super::StageNodeSpec, String> {
    let mut next = node.clone();
    next.dependency = Some(installed(&node.kind)?);
    Ok(next)
}

pub fn voicebank_digest() -> Option<&'static str> {
    static DIGEST: OnceLock<Option<String>> = OnceLock::new();
    DIGEST
        .get_or_init(|| {
            installed("chimera.vocal_tract_render")
                .ok()
                .map(|identity| identity.resources["builtin-executable"].clone())
        })
        .as_deref()
}

pub fn phonology_digest() -> Option<&'static str> {
    static DIGEST: OnceLock<Option<String>> = OnceLock::new();
    DIGEST
        .get_or_init(|| {
            installed("chimera.phonemize").ok().map(|identity| {
                parhelion_host::tagged_sha256(
                    "parhelion.phonology-resources.v1",
                    &serde_json::to_vec(&identity).expect("string identity"),
                )
            })
        })
        .as_deref()
}
