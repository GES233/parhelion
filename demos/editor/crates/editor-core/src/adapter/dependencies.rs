//! Installed, immutable resources for the built-in provider. No project data is trusted as evidence.
use super::execution::Identity;
use std::{collections::BTreeMap, sync::OnceLock};

/// 修改 Chimera G2P 读音映射规则时必须递增本版本戳（规则在代码里，词典文件哈希盖不到）。
pub const CHIMERA_G2P_VERSION: &str = "chimera-g2p/2";
/// Chimera 物理建模声库参数资产版本；声库模型参数本身不变时不随宿主二进制重编译变化。
pub const CHIMERA_VOICEBANK_ASSET_VERSION: &str = "chimera-voicebank/1";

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

fn mandarin_base_hashes() -> (&'static str, &'static str) {
    static HASHES: OnceLock<(String, String)> = OnceLock::new();
    let (full, builtin) = HASHES.get_or_init(|| {
        let full = parhelion_host::tagged_sha256(
            "parhelion.mandarin-full.v1",
            include_str!("../audio/mandarin_full.tsv").as_bytes(),
        );
        let builtin = parhelion_host::tagged_sha256(
            "parhelion.mandarin-builtin.v1",
            include_str!("../audio/mandarin_builtin.tsv").as_bytes(),
        );
        (full, builtin)
    });
    (full.as_str(), builtin.as_str())
}

fn mandarin_resource_hashes() -> Result<(&'static str, &'static str, &'static str), String> {
    static OVERLAY: OnceLock<Result<String, String>> = OnceLock::new();
    let overlay = OVERLAY
        .get_or_init(|| {
            Ok(parhelion_host::tagged_sha256(
                "parhelion.mandarin-overlay.v1",
                dictionary()?.as_bytes(),
            ))
        })
        .as_ref()
        .map(String::as_str)
        .map_err(Clone::clone)?;
    let (full, builtin) = mandarin_base_hashes();
    Ok((full, builtin, overlay))
}

/// 窄化音系契约摘要：full/builtin 静态词表哈希 + 指定 overlay 内容哈希 + G2P 版本戳。
/// 不含 `builtin-executable`、不含节点 id，同一词表内容在不同节点得到同一 digest。
pub fn mandarin_phonology_digest_for_overlay(overlay_text: &str) -> String {
    let (full, builtin) = mandarin_base_hashes();
    let overlay_hash =
        parhelion_host::tagged_sha256("parhelion.mandarin-overlay.v1", overlay_text.as_bytes());
    phonology_digest_of(full, builtin, &overlay_hash, CHIMERA_G2P_VERSION)
}

/// 节点的窄化音系契约摘要：仅支持 `chimera.phonemize` 节点；显式 `mandarin_overlay` 自包含、
/// 无参数节点使用进程 `dictionary()` 文本（与 `phonology_digest()` 相等）。
pub fn phonology_digest_for_node(node: &super::StageNodeSpec) -> Result<String, String> {
    if node.kind != "chimera.phonemize" {
        return Err(format!(
            "节点 {}（{}）不是 chimera.phonemize，不能作为词表来源",
            node.id, node.kind
        ));
    }
    let overlay = crate::synth::mandarin_overlay_for_node(node)?;
    Ok(mandarin_phonology_digest_for_overlay(&overlay))
}

pub fn phonology_digest_of(
    full_hash: &str,
    builtin_hash: &str,
    overlay_hash: &str,
    g2p_version: &str,
) -> String {
    let joined = format!("{full_hash}\0{builtin_hash}\0{overlay_hash}\0{g2p_version}");
    parhelion_host::tagged_sha256("parhelion.phonology-resources.v2", joined.as_bytes())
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
    // DAG 执行 Identity 保留完整二进制哈希用于节点缓存失效与依赖核验；
    // pin 冲突用的 phonology_digest 另行窄化，不从这里读取 builtin-executable。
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
        let (full, builtin, overlay) = mandarin_resource_hashes()?;
        resources.insert("mandarin-lexicon-full".into(), full.into());
        resources.insert("mandarin-builtin".into(), builtin.into());
        resources.insert("mandarin-overlay".into(), overlay.into());
        resources.insert(
            "g2p-algorithm".into(),
            parhelion_host::tagged_sha256(
                "parhelion.g2p-algorithm.v1",
                CHIMERA_G2P_VERSION.as_bytes(),
            ),
        );
        return Ok(Identity {
            version: CHIMERA_G2P_VERSION.into(),
            resources,
        });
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
            Some(parhelion_host::tagged_sha256(
                "parhelion.voicebank-assets.v2",
                CHIMERA_VOICEBANK_ASSET_VERSION.as_bytes(),
            ))
        })
        .as_deref()
}

pub fn phonology_digest() -> Option<&'static str> {
    static DIGEST: OnceLock<Option<String>> = OnceLock::new();
    DIGEST
        .get_or_init(|| {
            let (full, builtin, overlay) = mandarin_resource_hashes().ok()?;
            Some(phonology_digest_of(
                full,
                builtin,
                overlay,
                CHIMERA_G2P_VERSION,
            ))
        })
        .as_deref()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_digests_ignore_executable_hash_but_track_lexicon_and_g2p_version() {
        let a = phonology_digest_of("full1", "builtin1", "overlay1", CHIMERA_G2P_VERSION);
        let b = phonology_digest_of("full1", "builtin1", "overlay1", CHIMERA_G2P_VERSION);
        assert_eq!(a, b);
        assert_ne!(
            a,
            phonology_digest_of("full2", "builtin1", "overlay1", CHIMERA_G2P_VERSION)
        );
        assert_ne!(
            a,
            phonology_digest_of("full1", "builtin1", "overlay1", "chimera-g2p/other")
        );
        let vb = voicebank_digest().unwrap();
        let identity = installed("chimera.phonemize").unwrap();
        assert_ne!(
            Some(vb),
            identity
                .resources
                .get("builtin-executable")
                .map(String::as_str)
        );
        assert_eq!(identity.version, CHIMERA_G2P_VERSION);
        assert!(identity.resources.contains_key("mandarin-lexicon-full"));
        assert!(identity.resources.contains_key("g2p-algorithm"));
        assert!(identity.resources.contains_key("builtin-executable"));
        assert_ne!(
            Some(phonology_digest().unwrap()),
            identity
                .resources
                .get("builtin-executable")
                .map(String::as_str)
        );
    }
}
