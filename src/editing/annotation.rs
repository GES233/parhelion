//! 自由文本、显式来源引用与可重访状态。

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Annotation<Ref> {
    pub text: String,
    pub source: Option<Ref>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SourceStatus<Ref> {
    Unspecified,
    Available(Ref),
    Unavailable(Ref),
}

impl<Ref: Clone> Annotation<Ref> {
    pub fn status(&self, available: impl Fn(&Ref) -> bool) -> SourceStatus<Ref> {
        match &self.source {
            None => SourceStatus::Unspecified,
            Some(source) if available(source) => SourceStatus::Available(source.clone()),
            Some(source) => SourceStatus::Unavailable(source.clone()),
        }
    }
}

/// 按最近优先过滤不可重访来源，再保留首次出现以去重。
pub fn reference_candidates<Ref: Eq + Clone>(
    recent_first: &[Ref],
    available: impl Fn(&Ref) -> bool,
) -> Vec<Ref> {
    let mut result = Vec::new();
    for reference in recent_first.iter().filter(|item| available(item)) {
        if !result.contains(reference) {
            result.push(reference.clone());
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_preserve_recent_order_and_annotation_keeps_requested_source() {
        assert_eq!(
            reference_candidates(&[2, 9, 1, 2, 1], |node| *node < 3),
            [2, 1]
        );
        let note = Annotation {
            text: "note".to_owned(),
            source: Some(9),
        };
        assert_eq!(note.status(|_| false), SourceStatus::Unavailable(9));
    }
}
