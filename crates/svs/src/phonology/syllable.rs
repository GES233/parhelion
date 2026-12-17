//! 显式 melisma 跨音符音节组的纯派生。

use crate::editing::track::ElemId;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SyllableItem {
    pub id: ElemId,
    pub start_tick: u64,
    pub end_tick: u64,
    pub flagged: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Membership {
    pub id: ElemId,
    pub head_id: ElemId,
    pub member_index: u64,
    pub is_continuation: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Previous {
    pub end_tick: u64,
    pub head_id: ElemId,
    pub member_index: u64,
}

pub fn continues(previous: Option<&Previous>, item: &SyllableItem) -> bool {
    previous.is_some_and(|previous| item.flagged && previous.end_tick == item.start_tick)
}

pub fn head_membership(item: &SyllableItem) -> Membership {
    Membership {
        id: item.id.clone(),
        head_id: item.id.clone(),
        member_index: 0,
        is_continuation: false,
    }
}

pub fn next_membership(previous: Option<&Previous>, item: &SyllableItem) -> Membership {
    if continues(previous, item) {
        let previous = previous.expect("continues requires a predecessor");
        Membership {
            id: item.id.clone(),
            head_id: previous.head_id.clone(),
            member_index: previous.member_index + 1,
            is_continuation: true,
        }
    } else {
        head_membership(item)
    }
}

pub fn previous_of(item: &SyllableItem, membership: &Membership) -> Previous {
    Previous {
        end_tick: item.end_tick,
        head_id: membership.head_id.clone(),
        member_index: membership.member_index,
    }
}

pub fn derive_groups_from(previous: Option<&Previous>, notes: &[SyllableItem]) -> Vec<Membership> {
    let mut previous = previous.cloned();
    let mut memberships = Vec::with_capacity(notes.len());
    for item in notes {
        let membership = next_membership(previous.as_ref(), item);
        previous = Some(previous_of(item, &membership));
        memberships.push(membership);
    }
    memberships
}

pub fn final_previous(previous: Option<&Previous>, notes: &[SyllableItem]) -> Option<Previous> {
    let mut previous = previous.cloned();
    for item in notes {
        let membership = next_membership(previous.as_ref(), item);
        previous = Some(previous_of(item, &membership));
    }
    previous
}

pub fn derive_groups(notes: &[SyllableItem]) -> Vec<Membership> {
    derive_groups_from(None, notes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(id: &str, start: u64, end: u64, flagged: bool) -> SyllableItem {
        SyllableItem {
            id: id.to_owned(),
            start_tick: start,
            end_tick: end,
            flagged,
        }
    }

    #[test]
    fn derived_prefix_state_composes_with_every_suffix() {
        let prefix = vec![note("a", 0, 480, false), note("b", 480, 960, true)];
        let suffix = vec![note("c", 960, 1440, true), note("d", 1600, 1920, true)];
        let previous = final_previous(None, &prefix);
        let continued = derive_groups_from(previous.as_ref(), &suffix);
        let mut all = prefix.clone();
        all.extend(suffix);
        assert_eq!(continued, derive_groups(&all)[prefix.len()..]);
        assert_eq!(final_previous(previous.as_ref(), &[]), previous);
    }
}
