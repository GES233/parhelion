//! 批量重签的纯计划：失败保留原条目，成功才产生删除/挂载对，每项都有报告。

#![allow(clippy::type_complexity)]

pub struct RepatchPolicy<Input, Candidate, Drop, Attach, Report, Error> {
    pub attempt: Box<dyn Fn(&Input) -> Result<Candidate, Error>>,
    pub discard: Box<dyn Fn(&Input) -> Drop>,
    pub attachment: Box<dyn Fn(&Candidate) -> Attach>,
    pub succeeded: Box<dyn Fn(&Input, &Candidate) -> Report>,
    pub degraded: Box<dyn Fn(&Input, &Error) -> Report>,
}

impl<Input, Candidate, Drop, Attach, Report, Error>
    RepatchPolicy<Input, Candidate, Drop, Attach, Report, Error>
{
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        attempt: impl Fn(&Input) -> Result<Candidate, Error> + 'static,
        discard: impl Fn(&Input) -> Drop + 'static,
        attachment: impl Fn(&Candidate) -> Attach + 'static,
        succeeded: impl Fn(&Input, &Candidate) -> Report + 'static,
        degraded: impl Fn(&Input, &Error) -> Report + 'static,
    ) -> Self {
        Self {
            attempt: Box::new(attempt),
            discard: Box::new(discard),
            attachment: Box::new(attachment),
            succeeded: Box::new(succeeded),
            degraded: Box::new(degraded),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RepatchBatch<Drop, Attach, Report> {
    pub discards: Vec<Drop>,
    pub attaches: Vec<Attach>,
    pub reports: Vec<Report>,
}

/// 逐项尝试；失败只留下降级报告，不阻断后续项，也不产生编辑。
pub fn plan_replacements<Input, Candidate, Drop, Attach, Report, Error>(
    policy: &RepatchPolicy<Input, Candidate, Drop, Attach, Report, Error>,
    inputs: &[Input],
) -> RepatchBatch<Drop, Attach, Report> {
    let mut discards = Vec::new();
    let mut attaches = Vec::new();
    let mut reports = Vec::new();
    for input in inputs {
        match (policy.attempt)(input) {
            Ok(candidate) => {
                discards.push((policy.discard)(input));
                attaches.push((policy.attachment)(&candidate));
                reports.push((policy.succeeded)(input, &candidate));
            }
            Err(error) => reports.push((policy.degraded)(input, &error)),
        }
    }
    RepatchBatch {
        discards,
        attaches,
        reports,
    }
}

pub fn replacement_report<Input, Candidate, Drop, Attach, Report, Error>(
    policy: &RepatchPolicy<Input, Candidate, Drop, Attach, Report, Error>,
    input: &Input,
) -> Report {
    match (policy.attempt)(input) {
        Ok(candidate) => (policy.succeeded)(input, &candidate),
        Err(error) => (policy.degraded)(input, &error),
    }
}

/// 不额外引入去重或 upsert；严格保留幸存条目次序并追加新条目。
pub fn replace_items<Item, Key: Eq>(
    key: impl Fn(&Item) -> Key,
    items: &[Item],
    discards: &[Key],
    attaches: Vec<Item>,
) -> Vec<Item>
where
    Item: Clone,
{
    let mut result = items
        .iter()
        .filter(|item| !discards.contains(&key(item)))
        .cloned()
        .collect::<Vec<_>>();
    result.extend(attaches);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    type Policy = RepatchPolicy<u64, u64, u64, u64, (u64, bool), String>;

    fn policy() -> Policy {
        RepatchPolicy::new(
            |input: &u64| {
                if *input == 0 {
                    Err("zero".to_owned())
                } else {
                    Ok(*input + 10)
                }
            },
            |input: &u64| *input,
            |candidate: &u64| *candidate,
            |input: &u64, _candidate: &u64| (*input, true),
            |input: &u64, _error: &String| (*input, false),
        )
    }

    #[test]
    fn failed_items_keep_report_only_and_do_not_block_later_items() {
        let batch = plan_replacements(&policy(), &[2, 0, 3]);
        assert_eq!(batch.discards, vec![2, 3]);
        assert_eq!(batch.attaches, vec![12, 13]);
        assert_eq!(batch.reports, vec![(2, true), (0, false), (3, true)]);
        let degraded = plan_replacements(&policy(), &[0, 0]);
        assert!(degraded.discards.is_empty());
        assert!(degraded.attaches.is_empty());
        assert_eq!(degraded.reports, vec![(0, false), (0, false)]);
    }

    #[test]
    fn replace_items_keeps_survivor_order_and_appends_attachments() {
        let result = replace_items(|item: &u64| *item, &[1, 2, 3, 2, 4], &[2], vec![9, 8]);
        assert_eq!(result, vec![1, 3, 4, 9, 8]);
    }
}
