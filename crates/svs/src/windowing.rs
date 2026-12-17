//! RestSplit3Beats 分窗与可重放缓存的纯函数模型。
//!
//! 渲染器和只读缓存由调用方显式提供；本模块不拥有音频、任务或缓存运行时。

use crate::editing::track::ElemId;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NoteSpan {
    pub id: ElemId,
    pub start_tick: u64,
    pub end_tick: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Window {
    pub start_tick: u64,
    pub end_tick: u64,
    pub note_ids: Vec<ElemId>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContentBlock {
    pub start_tick: u64,
    pub end_tick: u64,
    pub notes: Vec<NoteSpan>,
}

/// 插入到首个起点不小于新项的条目之前。
pub fn insert_by_start(note: NoteSpan, notes: &[NoteSpan]) -> Vec<NoteSpan> {
    let index = notes
        .iter()
        .position(|current| note.start_tick <= current.start_tick)
        .unwrap_or(notes.len());
    let mut sorted = Vec::with_capacity(notes.len() + 1);
    sorted.extend_from_slice(&notes[..index]);
    sorted.push(note);
    sorted.extend_from_slice(&notes[index..]);
    sorted
}

pub fn sort_by_start(notes: &[NoteSpan]) -> Vec<NoteSpan> {
    notes.iter().rev().fold(Vec::new(), |sorted, note| {
        insert_by_start(note.clone(), &sorted)
    })
}

pub fn block_of(note: &NoteSpan) -> ContentBlock {
    ContentBlock {
        start_tick: note.start_tick,
        end_tick: note.end_tick,
        notes: vec![note.clone()],
    }
}

pub fn prepend_to_block(note: &NoteSpan, block: &ContentBlock) -> ContentBlock {
    ContentBlock {
        start_tick: note.start_tick.min(block.start_tick),
        end_tick: note.end_tick.max(block.end_tick),
        notes: std::iter::once(note.clone())
            .chain(block.notes.iter().cloned())
            .collect(),
    }
}

/// 从右向左归并；所有减法都与 Lean `Nat` 一样在零处饱和。
pub fn merge_spans(threshold: u64, notes: &[NoteSpan]) -> Vec<ContentBlock> {
    let mut blocks: Vec<ContentBlock> = Vec::new();
    for note in notes.iter().rev() {
        match blocks.first_mut() {
            Some(next) if next.start_tick.saturating_sub(note.end_tick) < threshold => {
                *next = prepend_to_block(note, next);
            }
            _ => blocks.insert(0, block_of(note)),
        }
    }
    blocks
}

pub fn own_pair(
    threshold: u64,
    beat: u64,
    left: &ContentBlock,
    right: &ContentBlock,
) -> (ContentBlock, ContentBlock) {
    let mut left = left.clone();
    let mut right = right.clone();
    if threshold <= right.start_tick.saturating_sub(left.end_tick) {
        if left.end_tick + beat > right.start_tick.saturating_sub(2 * beat) {
            let mid = (left.end_tick + right.start_tick) / 2;
            left.end_tick = mid;
            right.start_tick = mid;
        } else {
            left.end_tick += beat;
            right.start_tick = right.start_tick.saturating_sub(2 * beat);
        }
    } else if left.end_tick > right.start_tick {
        let mid = (left.end_tick + right.start_tick) / 2;
        left.end_tick = mid;
        right.start_tick = mid;
    }
    (left, right)
}

pub fn ownership_loop(
    threshold: u64,
    beat: u64,
    left: &ContentBlock,
    rights: &[ContentBlock],
) -> Vec<ContentBlock> {
    let mut output = Vec::with_capacity(rights.len() + 1);
    let mut left = left.clone();
    for right in rights {
        let (owned_left, owned_right) = own_pair(threshold, beat, &left, right);
        output.push(owned_left);
        left = owned_right;
    }
    output.push(left);
    output
}

pub fn apply_cut_ownership(
    threshold: u64,
    beat: u64,
    blocks: &[ContentBlock],
) -> Vec<ContentBlock> {
    match blocks.split_first() {
        Some((first, rest)) => ownership_loop(threshold, beat, first, rest),
        None => Vec::new(),
    }
}

pub fn to_window(block: &ContentBlock) -> Window {
    Window {
        start_tick: block.start_tick,
        end_tick: block.end_tick,
        note_ids: block.notes.iter().map(|note| note.id.clone()).collect(),
    }
}

pub fn split_blocks_sorted(beat: u64, notes: &[NoteSpan]) -> Vec<ContentBlock> {
    apply_cut_ownership(3 * beat, beat, &merge_spans(3 * beat, notes))
}

pub fn split_blocks(beat: u64, notes: &[NoteSpan]) -> Vec<ContentBlock> {
    split_blocks_sorted(beat, &sort_by_start(notes))
}

pub fn split_sorted(beat: u64, notes: &[NoteSpan]) -> Vec<Window> {
    split_blocks_sorted(beat, notes)
        .iter()
        .map(to_window)
        .collect()
}

pub fn split(beat: u64, notes: &[NoteSpan]) -> Vec<Window> {
    split_blocks(beat, notes).iter().map(to_window).collect()
}

pub fn split_by<Content, F>(to_span: F, beat: u64, contents: &[Content]) -> Vec<Window>
where
    F: Fn(&Content) -> NoteSpan,
{
    let spans = contents.iter().map(to_span).collect::<Vec<_>>();
    split(beat, &spans)
}

pub fn split_windows(beat: u64, notes: &[NoteSpan]) -> Vec<Window> {
    split(beat, notes)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RenderKey<Inputs, Noise> {
    pub inputs: Inputs,
    pub noise: Noise,
}

pub fn cached_render<Inputs, Noise, Artifact, R, C>(
    render: R,
    cache: C,
    key: &RenderKey<Inputs, Noise>,
) -> Artifact
where
    R: Fn(&RenderKey<Inputs, Noise>) -> Artifact,
    C: Fn(&RenderKey<Inputs, Noise>) -> Option<Artifact>,
{
    cache(key).unwrap_or_else(|| render(key))
}

pub fn cached_render_all<Inputs, Noise, Artifact, R, C>(
    render: R,
    cache: C,
    keys: &[RenderKey<Inputs, Noise>],
) -> Vec<Artifact>
where
    R: Fn(&RenderKey<Inputs, Noise>) -> Artifact,
    C: Fn(&RenderKey<Inputs, Noise>) -> Option<Artifact>,
{
    keys.iter()
        .map(|key| cached_render(&render, &cache, key))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(id: &str, start_tick: u64, end_tick: u64) -> NoteSpan {
        NoteSpan {
            id: id.to_owned(),
            start_tick,
            end_tick,
        }
    }

    fn block(start_tick: u64, end_tick: u64) -> ContentBlock {
        ContentBlock {
            start_tick,
            end_tick,
            notes: Vec::new(),
        }
    }

    #[test]
    fn stable_sort_and_split_conserve_notes() {
        let notes = vec![
            note("a", 2, 3),
            note("b", 0, 1),
            note("c", 2, 4),
            note("d", 1, 2),
        ];
        let sorted = sort_by_start(&notes);
        let ids = sorted
            .iter()
            .map(|note| note.id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(ids, ["b", "d", "a", "c"]);

        let flattened = split_blocks(480, &notes)
            .into_iter()
            .flat_map(|block| block.notes)
            .collect::<Vec<_>>();
        assert_eq!(flattened, sorted);
    }

    #[test]
    fn sorted_blocks_cover_notes_and_remain_disjoint() {
        let notes = vec![note("a", 0, 10), note("b", 10, 20), note("c", 100, 110)];
        let blocks = split_blocks_sorted(1, &notes);
        let flattened = blocks
            .iter()
            .flat_map(|block| block.notes.clone())
            .collect::<Vec<_>>();
        assert_eq!(flattened, notes);
        assert!(
            blocks
                .windows(2)
                .all(|pair| pair[0].end_tick <= pair[1].start_tick)
        );
        for block in &blocks {
            for note in &block.notes {
                assert!(block.start_tick <= note.start_tick);
                assert!(note.end_tick <= block.end_tick);
            }
        }
    }

    #[test]
    fn ownership_midpoint_fallbacks_stay_disjoint() {
        let cases = [
            (0, 480, block(0, 0), block(240, 240), 120),
            (1440, 480, block(0, 100), block(80, 180), 90),
            (3, 1, block(0, 1), block(4, 5), 2),
        ];
        for (threshold, beat, left, right, expected_mid) in cases {
            let (left, right) = own_pair(threshold, beat, &left, &right);
            assert_eq!(left.end_tick, expected_mid);
            assert_eq!(right.start_tick, expected_mid);
            assert!(left.end_tick <= right.start_tick);
        }
    }

    #[test]
    fn three_beat_cuts_have_exact_dead_zone_geometry() {
        let abutting = own_pair(21, 7, &block(0, 10), &block(31, 40));
        assert_eq!((abutting.0.end_tick, abutting.1.start_tick), (17, 17));

        let dead_zone = own_pair(21, 7, &block(0, 10), &block(32, 40));
        assert_eq!((dead_zone.0.end_tick, dead_zone.1.start_tick), (17, 18));
        assert_eq!(dead_zone.1.start_tick - dead_zone.0.end_tick, 1);
    }

    #[test]
    fn sound_cache_batch_equals_all_fresh_rendering() {
        let key_a = RenderKey {
            inputs: (1, 2),
            noise: 3,
        };
        let key_b = RenderKey {
            inputs: (2, 2),
            noise: 3,
        };
        let render =
            |key: &RenderKey<(u64, u64), u64>| key.inputs.0 * 100 + key.inputs.1 * 10 + key.noise;
        let cache = |key: &RenderKey<(u64, u64), u64>| {
            if key == &key_a {
                Some(render(key))
            } else {
                None
            }
        };
        let keys = [key_a, key_b];
        let fresh = keys.iter().map(render).collect::<Vec<_>>();
        assert_eq!(cached_render_all(render, cache, &keys), fresh);
    }
}
