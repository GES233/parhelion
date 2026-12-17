//! 分阶段检查策略。
//!
//! 在静态门禁、解析、降低、现场检查之间规定控制流；不规定领域对象或格式。
//! 静态失败和解析失败阻断后续阶段，降低失败仍收集身份问题，降低成功才合并
//! 现场问题和身份问题。

#![allow(clippy::type_complexity)]

/// 检查管线结果。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PipelineOutcome<Value, Issue> {
    Passed(Value),
    Failed(Vec<Issue>),
}

/// 由调用方显式提供的纯函数检查策略。
pub struct CheckPipeline<Resolved, Value, Issue, LowerError> {
    pub static_issues: Box<dyn Fn() -> Vec<Issue>>,
    pub resolve: Box<dyn Fn() -> Result<Resolved, Issue>>,
    pub lower: Box<dyn Fn(&Resolved) -> Result<Value, LowerError>>,
    pub lower_issue: Box<dyn Fn(&LowerError) -> Issue>,
    pub identity_issues: Box<dyn Fn() -> Vec<Issue>>,
    pub model_issues: Box<dyn Fn(&Value) -> Vec<Issue>>,
}

impl<Resolved, Value, Issue, LowerError> CheckPipeline<Resolved, Value, Issue, LowerError> {
    pub fn new(
        static_issues: impl Fn() -> Vec<Issue> + 'static,
        resolve: impl Fn() -> Result<Resolved, Issue> + 'static,
        lower: impl Fn(&Resolved) -> Result<Value, LowerError> + 'static,
        lower_issue: impl Fn(&LowerError) -> Issue + 'static,
        identity_issues: impl Fn() -> Vec<Issue> + 'static,
        model_issues: impl Fn(&Value) -> Vec<Issue> + 'static,
    ) -> Self {
        Self {
            static_issues: Box::new(static_issues),
            resolve: Box::new(resolve),
            lower: Box::new(lower),
            lower_issue: Box::new(lower_issue),
            identity_issues: Box::new(identity_issues),
            model_issues: Box::new(model_issues),
        }
    }
}

/// 执行检查管线，严格保留阶段优先级与问题顺序。
pub fn run_check_pipeline<Resolved, Value, Issue, LowerError>(
    pipeline: &CheckPipeline<Resolved, Value, Issue, LowerError>,
) -> PipelineOutcome<Value, Issue> {
    let issues = (pipeline.static_issues)();
    if !issues.is_empty() {
        return PipelineOutcome::Failed(issues);
    }
    let resolved = match (pipeline.resolve)() {
        Ok(resolved) => resolved,
        Err(issue) => return PipelineOutcome::Failed(vec![issue]),
    };
    let value = match (pipeline.lower)(&resolved) {
        Ok(value) => value,
        Err(error) => {
            let mut issues = vec![(pipeline.lower_issue)(&error)];
            issues.extend((pipeline.identity_issues)());
            return PipelineOutcome::Failed(issues);
        }
    };
    let mut issues = (pipeline.model_issues)(&value);
    issues.extend((pipeline.identity_issues)());
    if issues.is_empty() {
        PipelineOutcome::Passed(value)
    } else {
        PipelineOutcome::Failed(issues)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean() -> CheckPipeline<u64, u64, String, String> {
        CheckPipeline::new(
            Vec::new,
            || Ok(3),
            |value: &u64| Ok(*value + 1),
            |error: &String| format!("lower:{error}"),
            Vec::new,
            |_| Vec::new(),
        )
    }

    #[test]
    fn static_issues_block_later_stages() {
        let pipeline = CheckPipeline::new(
            || vec!["s1".to_owned(), "s2".to_owned()],
            || -> Result<u64, String> { panic!("resolve must not run after static issues") },
            |value: &u64| Ok(*value + 1),
            |error: &String| error.clone(),
            || vec!["identity".to_owned()],
            |_| Vec::new(),
        );
        assert_eq!(
            run_check_pipeline(&pipeline),
            PipelineOutcome::Failed(vec!["s1".to_owned(), "s2".to_owned()])
        );
    }

    #[test]
    fn lowering_failure_keeps_identity_issues_in_order() {
        let pipeline = CheckPipeline::new(
            Vec::new,
            || Ok(3),
            |_: &u64| Err("bad".to_owned()),
            |error: &String| format!("lower:{error}"),
            || vec!["i1".to_owned(), "i2".to_owned()],
            |_: &u64| vec!["model".to_owned()],
        );
        assert_eq!(
            run_check_pipeline(&pipeline),
            PipelineOutcome::Failed(vec![
                "lower:bad".to_owned(),
                "i1".to_owned(),
                "i2".to_owned()
            ])
        );
    }

    #[test]
    fn final_report_keeps_model_then_identity_with_duplicates() {
        let pipeline = CheckPipeline::new(
            Vec::new,
            || Ok(3),
            |value: &u64| Ok(*value + 1),
            |error: &String| error.clone(),
            || vec!["i1".to_owned(), "i2".to_owned()],
            |_| vec!["m".to_owned(), "m".to_owned()],
        );
        assert_eq!(
            run_check_pipeline(&pipeline),
            PipelineOutcome::Failed(vec![
                "m".to_owned(),
                "m".to_owned(),
                "i1".to_owned(),
                "i2".to_owned()
            ])
        );
        assert_eq!(run_check_pipeline(&clean()), PipelineOutcome::Passed(4));
    }
}
