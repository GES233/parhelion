//! 稳定音素引用的纯派生、四级解析与机械重定向。

use super::syllable::Membership;
use crate::editing::track::{ElemId, lookup_assoc};

pub type UnitRef = ElemId;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SegmentRef {
    pub unit: UnitRef,
    pub member: u64,
    pub index: u64,
}

pub fn segment_of(membership: &Membership, index: u64) -> SegmentRef {
    SegmentRef {
        unit: membership.head_id.clone(),
        member: membership.member_index,
        index,
    }
}

pub fn insert_by_member(membership: &Membership, sorted: &[Membership]) -> Vec<Membership> {
    let mut result = sorted.to_vec();
    let position = result
        .iter()
        .position(|current| membership.member_index <= current.member_index)
        .unwrap_or(result.len());
    result.insert(position, membership.clone());
    result
}

pub fn sort_by_member(memberships: &[Membership]) -> Vec<Membership> {
    let mut sorted = Vec::with_capacity(memberships.len());
    for membership in memberships.iter().rev() {
        sorted = insert_by_member(membership, &sorted);
    }
    sorted
}

pub fn members_of_unit(unit: &str, memberships: &[Membership]) -> Vec<Membership> {
    let members = memberships
        .iter()
        .filter(|membership| membership.head_id == unit)
        .cloned()
        .collect::<Vec<_>>();
    sort_by_member(&members)
}

pub fn dedup_units(units: &[UnitRef]) -> Vec<UnitRef> {
    let mut result = Vec::new();
    for unit in units.iter().rev() {
        if !result.contains(unit) {
            result.insert(0, unit.clone());
        }
    }
    result
}

pub fn units_from_groups(memberships: &[Membership]) -> Vec<(UnitRef, Vec<ElemId>)> {
    let heads = memberships
        .iter()
        .map(|membership| membership.head_id.clone())
        .collect::<Vec<_>>();
    dedup_units(&heads)
        .into_iter()
        .map(|unit| {
            let members = members_of_unit(&unit, memberships)
                .into_iter()
                .map(|membership| membership.id)
                .collect();
            (unit, members)
        })
        .collect()
}

pub fn resolve<Ph, F>(
    reference: &SegmentRef,
    units: &[(UnitRef, Vec<ElemId>)],
    note_phonemes: F,
) -> Result<Ph, SegmentRef>
where
    F: Fn(&str) -> Option<Vec<Ph>>,
{
    let fail = || reference.clone();
    let Some(members) = lookup_assoc(units, &reference.unit) else {
        return Err(fail());
    };
    let Some(member) = usize::try_from(reference.member)
        .ok()
        .and_then(|member| members.get(member))
    else {
        return Err(fail());
    };
    let Some(phonemes) = note_phonemes(member) else {
        return Err(fail());
    };
    let Ok(index) = usize::try_from(reference.index) else {
        return Err(fail());
    };
    phonemes.into_iter().nth(index).ok_or_else(fail)
}

pub fn redirect(
    anchor_note_id: &str,
    memberships: &[Membership],
    reference: &SegmentRef,
) -> Option<SegmentRef> {
    memberships
        .iter()
        .find(|membership| membership.id == anchor_note_id)
        .map(|membership| segment_of(membership, reference.index))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn membership(id: &str, head: &str, index: u64) -> Membership {
        Membership {
            id: id.to_owned(),
            head_id: head.to_owned(),
            member_index: index,
            is_continuation: index > 0,
        }
    }

    #[test]
    fn units_stably_sort_members_and_keep_last_unit_order() {
        let memberships = vec![
            membership("a0", "a", 2),
            membership("d0", "d", 0),
            membership("a1", "a", 0),
            membership("a2", "a", 2),
            membership("b0", "b", 0),
            membership("a3", "a", 1),
        ];
        assert_eq!(
            units_from_groups(&memberships),
            vec![
                ("d".to_owned(), vec!["d0".to_owned()]),
                ("b".to_owned(), vec!["b0".to_owned()]),
                (
                    "a".to_owned(),
                    vec![
                        "a1".to_owned(),
                        "a3".to_owned(),
                        "a0".to_owned(),
                        "a2".to_owned(),
                    ],
                ),
            ]
        );
    }

    #[test]
    fn redirect_preserves_arbitrary_phoneme_index() {
        let memberships = vec![membership("new", "head", 3)];
        let reference = SegmentRef {
            unit: "old".to_owned(),
            member: 9,
            index: 7,
        };
        assert_eq!(
            redirect("new", &memberships, &reference),
            Some(SegmentRef {
                unit: "head".to_owned(),
                member: 3,
                index: 7,
            })
        );
        assert_eq!(redirect("missing", &memberships, &reference), None);
    }
}
