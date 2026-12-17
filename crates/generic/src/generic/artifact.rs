//! 候选产物与已验证产物。
//!
//! 计算节点先产生附带问题列表的候选；只有通过验证门禁的候选才能提升为
//! 已验证产物，供下游节点消费或写入已验证缓存。

/// 刚计算出的候选值；`issues` 非空表示存在冲突或校验失败。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Candidate<Value, Issue> {
    pub value: Value,
    pub issues: Vec<Issue>,
}

/// 已通过验证门禁的产物。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Verified<Value> {
    pub value: Value,
}

impl<Value: Clone, Issue: Clone> Candidate<Value, Issue> {
    /// 验证门禁：候选自身与检查结果全部为空才允许提升。
    pub fn verify(
        &self,
        check: impl Fn(&Value) -> Vec<Issue>,
    ) -> Result<Verified<Value>, Vec<Issue>> {
        let mut issues = self.issues.clone();
        issues.extend(check(&self.value));
        if issues.is_empty() {
            Ok(Verified {
                value: self.value.clone(),
            })
        } else {
            Err(issues)
        }
    }

    /// 不追加额外检查的提升：仅要求候选自身无问题。
    pub fn promote(&self) -> Result<Verified<Value>, Vec<Issue>> {
        self.verify(|_| Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_concatenates_candidate_and_gate_issues() {
        let candidate = Candidate {
            value: 7,
            issues: vec!["candidate".to_owned()],
        };
        assert_eq!(candidate.promote(), Err(vec!["candidate".to_owned()]));
        assert_eq!(
            candidate.verify(|value| vec![format!("gate:{value}")]),
            Err(vec!["candidate".to_owned(), "gate:7".to_owned()])
        );
        let clean = Candidate {
            value: 7,
            issues: Vec::<String>::new(),
        };
        assert_eq!(clean.promote(), Ok(Verified { value: 7 }));
        assert_eq!(
            clean.verify(|value| vec![format!("gate:{value}")]),
            Err(vec!["gate:7".to_owned()])
        );
    }
}
