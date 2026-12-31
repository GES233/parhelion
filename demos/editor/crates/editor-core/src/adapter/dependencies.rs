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

fn mandarin_resource_hashes() -> Result<(&'static str, &'static str, &'static str), String> {
    static HASHES: OnceLock<Result<(String, String, String), String>> = OnceLock::new();
    HASHES
        .get_or_init(|| {
            let full = parhelion_host::tagged_sha256(
                "parhelion.mandarin-full.v1",
                include_str!("../audio/mandarin_full.tsv").as_bytes(),
            );
            let builtin = parhelion_host::tagged_sha256(
                "parhelion.mandarin-builtin.v1",
                include_str!("../audio/mandarin_builtin.tsv").as_bytes(),
            );
            let overlay = parhelion_host::tagged_sha256(
                "parhelion.mandarin-overlay.v1",
                dictionary()?.as_bytes(),
            );
            Ok((full, builtin, overlay))
        })
        .as_ref()
        .map(|(a, b, c)| (a.as_str(), b.as_str(), c.as_str()))
        .map_err(Clone::clone)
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
