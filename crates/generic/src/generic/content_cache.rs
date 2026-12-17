//! 内容寻址缓存与纯函数执行契约。
//!
//! 缓存键由实现身份、投影事实摘要、父节点产物摘要及白名单选项摘要共同决定；
//! 命中前必须确认引用仍然存活，未命中时稳定化、脱水并写入两级存储。

#![allow(clippy::type_complexity)]

use super::stage_graph::{StageOutcome, StageSpec};

/// 内容寻址引用；`storeId` 区分多会话/多租户存储。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BlobRef<Key> {
    pub store_id: String,
    pub hash: Key,
}

/// 步骤缓存键：实现身份 + 投影事实摘要 + 父节点产物摘要 + 白名单选项摘要。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StepKey<Key> {
    pub impl_id: String,
    pub facts_digest: Key,
    pub parent_digests: Vec<Key>,
    pub opts_digest: Key,
}

/// 纯函数键值仓库参考实现。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KvStore<Key, Value> {
    pub entries: Vec<(Key, Value)>,
}

impl<Key, Value> Default for KvStore<Key, Value> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
        }
    }
}

impl<Key: Eq, Value> KvStore<Key, Value> {
    pub fn get(&self, key: &Key) -> Option<&Value> {
        self.entries
            .iter()
            .find(|(candidate, _)| candidate == key)
            .map(|(_, value)| value)
    }

    pub fn contains(&self, key: &Key) -> bool {
        self.get(key).is_some()
    }
}

impl<Key: Eq + Clone, Value: Clone> KvStore<Key, Value> {
    /// 新值前置并移除同键旧条目；不驱逐任何其他键。
    pub fn put(&self, key: Key, value: Value) -> Self {
        let mut entries = vec![(key.clone(), value)];
        entries.extend(
            self.entries
                .iter()
                .filter(|(candidate, _)| candidate != &key)
                .cloned(),
        );
        Self { entries }
    }
}

/// 脱水后的节点输出：已验证值以内容引用保存，被拒绝的候选只保留问题列表。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DehydratedOutcome<Key, Issue> {
    Verified(BlobRef<Key>),
    Rejected(Vec<Issue>),
}

/// Meta Store 条目：记录步骤键与脱水后的输出。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MetaEntry<Key, Issue> {
    pub key: StepKey<Key>,
    pub output: DehydratedOutcome<Key, Issue>,
}

/// 会话级缓存状态；跨多次求值复用。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CacheState<Key, Value, Issue> {
    pub store_id: String,
    pub meta_store: KvStore<StepKey<Key>, MetaEntry<Key, Issue>>,
    pub blobs: KvStore<Key, Value>,
}

impl<Key, Value, Issue> Default for CacheState<Key, Value, Issue> {
    fn default() -> Self {
        Self {
            store_id: "default".to_owned(),
            meta_store: KvStore::default(),
            blobs: KvStore::default(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CacheError<Key> {
    MissingBlob(BlobRef<Key>),
}

/// 输出内容的缓存指纹。
pub fn outcome_digest<Value, Issue, Key: Clone>(
    digest_value: &impl Fn(&Value) -> Key,
    digest_issues: &impl Fn(&[Issue]) -> Key,
    outcome: &StageOutcome<Value, Issue>,
) -> Key {
    match outcome {
        Ok(verified) => digest_value(&verified.value),
        Err(issues) => digest_issues(issues),
    }
}

/// 将已验证值规范化为稳定表示；命中与未命中返回同一表示。
pub fn stabilize_outcome<Value: Clone, Issue: Clone>(
    stabilize: &impl Fn(&Value) -> Value,
    outcome: &StageOutcome<Value, Issue>,
) -> StageOutcome<Value, Issue> {
    match outcome {
        Ok(verified) => Ok(crate::generic::artifact::Verified {
            value: stabilize(&verified.value),
        }),
        Err(issues) => Err(issues.clone()),
    }
}

/// 稳定化并脱水：先经 `stabilize` 转为自包含纯值，再摘要入库。
pub fn dehydrate<Value, Issue, Key: Clone + Eq>(
    store_id: &str,
    stabilize: &impl Fn(&Value) -> Value,
    digest_value: &impl Fn(&Value) -> Key,
    blobs: &KvStore<Key, Value>,
    outcome: &StageOutcome<Value, Issue>,
) -> (KvStore<Key, Value>, DehydratedOutcome<Key, Issue>)
where
    Value: Clone,
    Issue: Clone,
{
    match outcome {
        Err(issues) => (blobs.clone(), DehydratedOutcome::Rejected(issues.clone())),
        Ok(verified) => {
            let stable = stabilize(&verified.value);
            let hash = digest_value(&stable);
            let blobs = blobs.put(hash.clone(), stable);
            (
                blobs,
                DehydratedOutcome::Verified(BlobRef {
                    store_id: store_id.to_owned(),
                    hash,
                }),
            )
        }
    }
}

/// 水合：引用指向的 blob 已逐出时返回显式错误，交由上层按 miss 重算。
pub fn hydrate<Key: Clone + Eq, Value: Clone, Issue: Clone>(
    store_id: &str,
    blobs: &KvStore<Key, Value>,
    outcome: &DehydratedOutcome<Key, Issue>,
) -> Result<StageOutcome<Value, Issue>, CacheError<Key>> {
    match outcome {
        DehydratedOutcome::Rejected(issues) => Ok(Err(issues.clone())),
        DehydratedOutcome::Verified(reference) => {
            if reference.store_id != store_id {
                return Err(CacheError::MissingBlob(reference.clone()));
            }
            match blobs.get(&reference.hash) {
                Some(value) => Ok(Ok(crate::generic::artifact::Verified {
                    value: value.clone(),
                })),
                None => Err(CacheError::MissingBlob(reference.clone())),
            }
        }
    }
}

/// 内容缓存策略：只有 `projectOpts` 选出的选项参与键计算。
pub struct CachePolicy<Context, Facts, Value, Issue, Opts, Key> {
    pub impl_id: Box<dyn Fn(usize) -> String>,
    pub digest_facts: Box<dyn Fn(&Facts) -> Key>,
    pub digest_value: Box<dyn Fn(&Value) -> Key>,
    pub digest_issues: Box<dyn Fn(&[Issue]) -> Key>,
    pub project_opts: Box<dyn Fn(&Context, usize) -> Opts>,
    pub digest_opts: Box<dyn Fn(&Opts) -> Key>,
    pub stabilize: Option<Box<dyn Fn(&Value) -> Value>>,
}

impl<Context, Facts, Value, Issue, Opts, Key> CachePolicy<Context, Facts, Value, Issue, Opts, Key> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        impl_id: impl Fn(usize) -> String + 'static,
        digest_facts: impl Fn(&Facts) -> Key + 'static,
        digest_value: impl Fn(&Value) -> Key + 'static,
        digest_issues: impl Fn(&[Issue]) -> Key + 'static,
        project_opts: impl Fn(&Context, usize) -> Opts + 'static,
        digest_opts: impl Fn(&Opts) -> Key + 'static,
    ) -> Self {
        Self {
            impl_id: Box::new(impl_id),
            digest_facts: Box::new(digest_facts),
            digest_value: Box::new(digest_value),
            digest_issues: Box::new(digest_issues),
            project_opts: Box::new(project_opts),
            digest_opts: Box::new(digest_opts),
            stabilize: None,
        }
    }

    fn stabilize_value(&self, value: &Value) -> Value
    where
        Value: Clone,
    {
        match &self.stabilize {
            Some(stabilize) => stabilize(value),
            None => value.clone(),
        }
    }
}

/// 派生节点缓存键。
#[allow(clippy::too_many_arguments)]
pub fn step_key<Context, Facts, Value, Issue, Opts, Key: Clone>(
    spec: &StageSpec<Context, Facts, Value, Issue>,
    policy: &CachePolicy<Context, Facts, Value, Issue, Opts, Key>,
    ctx: &Context,
    node: usize,
    parents: &[StageOutcome<Value, Issue>],
) -> StepKey<Key> {
    let facts = (spec.project)(ctx, node);
    let digest_value = &policy.digest_value;
    let digest_issues = &policy.digest_issues;
    StepKey {
        impl_id: (policy.impl_id)(node),
        facts_digest: (policy.digest_facts)(&facts),
        parent_digests: parents
            .iter()
            .map(|parent| outcome_digest(digest_value, digest_issues, parent))
            .collect(),
        opts_digest: (policy.digest_opts)(&(policy.project_opts)(ctx, node)),
    }
}

/// 未命中时执行结果稳定化、脱水并写入 Meta/Blob 两级存储。
#[allow(clippy::too_many_arguments)]
pub fn store_fresh<Context, Facts, Value: Clone, Issue: Clone, Opts, Key: Clone + Eq>(
    spec: &StageSpec<Context, Facts, Value, Issue>,
    policy: &CachePolicy<Context, Facts, Value, Issue, Opts, Key>,
    ctx: &Context,
    node: usize,
    parents: &[StageOutcome<Value, Issue>],
    cache: &CacheState<Key, Value, Issue>,
    fresh: &StageOutcome<Value, Issue>,
) -> (
    StageOutcome<Value, Issue>,
    CacheState<Key, Value, Issue>,
    bool,
) {
    let digest_value = &policy.digest_value;
    let dehydrate_stabilize = |value: &Value| policy.stabilize_value(value);
    let (blobs, output) = dehydrate(
        &cache.store_id,
        &dehydrate_stabilize,
        digest_value,
        &cache.blobs,
        fresh,
    );
    let key = step_key(spec, policy, ctx, node, parents);
    let meta_store = cache.meta_store.put(key.clone(), MetaEntry { key, output });
    let next_cache = CacheState {
        store_id: cache.store_id.clone(),
        meta_store,
        blobs,
    };
    let stabilized = stabilize_outcome(&dehydrate_stabilize, fresh);
    (stabilized, next_cache, false)
}

/// 单步缓存查找：命中且 blob 存活则直接复用，否则执行节点函数、稳定化并脱水入库。
#[allow(clippy::too_many_arguments)]
pub fn cached_step<Context, Facts, Value: Clone, Issue: Clone, Opts, Key: Clone + Eq>(
    spec: &StageSpec<Context, Facts, Value, Issue>,
    policy: &CachePolicy<Context, Facts, Value, Issue, Opts, Key>,
    ctx: &Context,
    node: usize,
    parents: &[StageOutcome<Value, Issue>],
    cache: &CacheState<Key, Value, Issue>,
) -> (
    StageOutcome<Value, Issue>,
    CacheState<Key, Value, Issue>,
    bool,
) {
    let key = step_key(spec, policy, ctx, node, parents);
    let fresh = spec.host(node, ctx, parents);
    match cache.meta_store.get(&key) {
        Some(entry) => match hydrate(&cache.store_id, &cache.blobs, &entry.output) {
            Ok(outcome) => (outcome, cache.clone(), true),
            Err(_) => store_fresh(spec, policy, ctx, node, parents, cache, &fresh),
        },
        None => store_fresh(spec, policy, ctx, node, parents, cache, &fresh),
    }
}

/// 带缓存的链式求值：按拓扑序先求父节点，再执行单步缓存查找。
pub fn cached_run<Context, Facts, Value: Clone, Issue: Clone, Opts, Key: Clone + Eq>(
    spec: &StageSpec<Context, Facts, Value, Issue>,
    policy: &CachePolicy<Context, Facts, Value, Issue, Opts, Key>,
    ctx: &Context,
    node: usize,
    cache: &CacheState<Key, Value, Issue>,
) -> (
    StageOutcome<Value, Issue>,
    CacheState<Key, Value, Issue>,
    bool,
) {
    if node > 0 {
        let (previous, cache1, _) = cached_run(spec, policy, ctx, node - 1, cache);
        cached_step(spec, policy, ctx, node, &[previous], &cache1)
    } else {
        cached_step(spec, policy, ctx, node, &[], cache)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generic::artifact::Verified;

    #[test]
    fn kv_put_prepends_and_replaces_same_key_without_touching_others() {
        let store = KvStore {
            entries: vec![(1_u64, "a"), (2, "b")],
        };
        let updated = store.put(1, "c");
        assert_eq!(updated.entries, vec![(1, "c"), (2, "b")]);
        let inserted = store.put(3, "d");
        assert_eq!(inserted.entries, vec![(3, "d"), (1, "a"), (2, "b")]);
        assert_eq!(store.get(&2), Some(&"b"));
        assert!(store.contains(&1));
        assert!(!store.contains(&9));
    }

    #[test]
    fn hydrate_rejects_missing_blob_and_keeps_rejected_outcomes() {
        let empty: KvStore<u64, u64> = KvStore::default();
        let reference = BlobRef {
            store_id: "s1".to_owned(),
            hash: 7,
        };
        let verified: StageOutcome<u64, String> = Ok(Verified { value: 7 });
        let dehydrated: DehydratedOutcome<u64, String> =
            DehydratedOutcome::Verified(reference.clone());
        assert_eq!(
            hydrate("s1", &empty, &dehydrated),
            Err(CacheError::MissingBlob(reference.clone()))
        );
        assert_eq!(
            hydrate(
                "s1",
                &empty,
                &DehydratedOutcome::<u64, String>::Rejected(vec!["bad".to_owned()])
            ),
            Ok(Err(vec!["bad".to_owned()]))
        );
        let (blobs, output) = dehydrate(
            "s1",
            &|value: &u64| *value,
            &|value: &u64| *value,
            &empty,
            &verified,
        );
        assert_eq!(hydrate("s1", &blobs, &output), Ok(verified));
        assert_eq!(
            hydrate("s2", &blobs, &output),
            Err(CacheError::MissingBlob(BlobRef {
                store_id: "s1".to_owned(),
                hash: 7
            }))
        );
    }
}
