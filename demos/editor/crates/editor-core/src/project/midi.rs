//! 标准 MIDI（SMF）导入与导出模块（基于 `midly` crate，零手写字节解析）。
//!
//! - 导入：解析多轨 SMF，保留速度（`MetaMessage::Tempo`）、轨道名、歌词（`MetaMessage::Lyric`）
//!   与音符区间；将任意原始 TPQN 精确换算到 Parhelion 的 `TPQN = 480`，并自动裁剪同轨重叠以
//!   满足声乐单音轨不变量。
//! - 导出：写出标准 Format 1 SMF（含速度轨、声乐轨名、逐音符歌词与 NoteOn/NoteOff）。

use midly::num::{u4, u7, u15, u24, u28};
use midly::{
    Format, Header, MetaMessage, MidiMessage, Smf, Timing, Track, TrackEvent, TrackEventKind,
};
use parhelion_app::{InitialTrack, NewNote, SessionSnapshot};
use std::collections::BTreeMap;

pub const TARGET_TPQN: u64 = 480;

#[derive(Clone, Debug)]
pub struct ImportedMidi {
    pub tempo_milli_bpm: u32,
    pub tempo_events: usize,
    pub tracks: Vec<PreviewTrack>,
}

#[derive(Clone, Debug)]
pub struct PreviewTrack {
    pub number: usize,
    pub name: String,
    pub selected: bool,
    pub shortened: usize,
    pub skipped: usize,
    pub notes: Vec<NewNote>,
}

impl ImportedMidi {
    pub fn selected_tracks(&self) -> Result<Vec<InitialTrack>, String> {
        let mut tracks = Vec::new();
        for track in self.tracks.iter().filter(|track| track.selected) {
            let id = match tracks.len() {
                0 => "lead".to_owned(),
                1 => "harmony".to_owned(),
                _ => format!("vocal_{}", track.number),
            };
            tracks.push(InitialTrack {
                id,
                notes: track.notes.clone(),
            });
        }
        if tracks.is_empty() {
            return Err("请至少选择一条音轨".into());
        }
        Ok(tracks)
    }
}

fn scale_tick(raw_tick: u64, src_tpqn: u64) -> u64 {
    if src_tpqn == 0 || src_tpqn == TARGET_TPQN {
        return raw_tick;
    }
    ((raw_tick as u128 * TARGET_TPQN as u128 + (src_tpqn as u128 / 2)) / src_tpqn as u128) as u64
}

pub fn import_midi(bytes: &[u8]) -> Result<ImportedMidi, String> {
    let smf = Smf::parse(bytes).map_err(|e| format!("MIDI 解析失败：{e}"))?;
    let src_tpqn = match smf.header.timing {
        Timing::Metrical(t) => u64::from(t.as_int()).max(1),
        Timing::Timecode(_, _) => {
            return Err("暂不支持 SMPTE 时间码 MIDI，请导出为常规拍子（PPQ）MIDI。".to_owned());
        }
    };

    let mut tempo_milli_bpm: u32 = 120_000;
    let mut tempo_events = 0;
    let mut tracks_out = Vec::new();

    for (track_idx, track) in smf.tracks.iter().enumerate() {
        let mut abs_tick: u64 = 0;
        let mut track_name: Option<String> = None;
        let mut pending_lyrics: BTreeMap<u64, String> = BTreeMap::new();
        let mut active_notes: BTreeMap<u8, u64> = BTreeMap::new();
        let mut raw_notes: Vec<(u64, u64, i64)> = Vec::new();

        for ev in track {
            abs_tick = abs_tick.saturating_add(u64::from(ev.delta.as_int()));
            match ev.kind {
                TrackEventKind::Meta(MetaMessage::Tempo(us_per_beat)) => {
                    tempo_events += 1;
                    let us = u64::from(us_per_beat.as_int()).max(1);
                    let mbpm = (60_000_000_000u64 / us).clamp(20_000, 400_000) as u32;
                    tempo_milli_bpm = mbpm;
                }
                TrackEventKind::Meta(MetaMessage::TrackName(raw)) => {
                    let name = String::from_utf8_lossy(raw).trim().to_owned();
                    if !name.is_empty() {
                        track_name = Some(name);
                    }
                }
                TrackEventKind::Meta(MetaMessage::Lyric(raw)) => {
                    let text = String::from_utf8_lossy(raw).trim().to_owned();
                    if !text.is_empty() {
                        pending_lyrics.insert(abs_tick, text);
                    }
                }
                TrackEventKind::Midi { message, .. } => match message {
                    MidiMessage::NoteOn { key, vel } if vel.as_int() > 0 => {
                        let k = key.as_int();
                        if let Some(prev_start) = active_notes.insert(k, abs_tick)
                            && abs_tick > prev_start
                        {
                            raw_notes.push((prev_start, abs_tick, i64::from(k)));
                        }
                    }
                    MidiMessage::NoteOff { key, .. } | MidiMessage::NoteOn { key, .. } => {
                        let k = key.as_int();
                        if let Some(start) = active_notes.remove(&k)
                            && abs_tick > start
                        {
                            raw_notes.push((start, abs_tick, i64::from(k)));
                        }
                    }
                    _ => {}
                },
                _ => {}
            }
        }

        if raw_notes.is_empty() {
            continue;
        }
        raw_notes.sort_by_key(|(s, e, p)| (*s, *e, *p));

        // 声乐轨要求单音不重叠：按起始 tick 排序后将重叠前音截断到后音起点。
        let mut mono_notes: Vec<NewNote> = Vec::new();
        let mut shortened = 0;
        let mut skipped = 0;

        for (i, (raw_s, raw_e, pitch)) in raw_notes.iter().enumerate() {
            let s = scale_tick(*raw_s, src_tpqn);
            let mut e = scale_tick(*raw_e, src_tpqn).max(s + 30);
            if let Some(prev) = mono_notes.last_mut()
                && prev.end_tick > s
            {
                if s > prev.start_tick {
                    prev.end_tick = s;
                    shortened += 1;
                } else {
                    skipped += 1;
                    continue;
                }
            }
            if e <= s {
                e = s + 60;
            }
            let lyric = pending_lyrics
                .remove(raw_s)
                .unwrap_or_else(|| "a".to_owned());
            let mut note = NewNote::new(format!("track{track_idx}_m{i}"), s, e, *pitch);
            note.content.lyric = Some(lyric);
            mono_notes.push(note);
        }

        if !mono_notes.is_empty() {
            tracks_out.push(PreviewTrack {
                number: track_idx + 1,
                name: track_name.unwrap_or_else(|| "未命名".into()),
                selected: true,
                shortened,
                skipped,
                notes: mono_notes,
            });
        }
    }

    if tracks_out.is_empty() {
        return Err("MIDI 文件中未找到有效音符轨道。".to_owned());
    }
    Ok(ImportedMidi {
        tempo_events,
        tempo_milli_bpm,
        tracks: tracks_out,
    })
}

pub fn export_midi(snapshot: &SessionSnapshot) -> Result<Vec<u8>, String> {
    let mut smf = Smf::new(Header::new(
        Format::Parallel,
        Timing::Metrical(u15::new(TARGET_TPQN as u16)),
    ));

    // Track 0: 速度元事件轨
    let mbpm = snapshot
        .timeline
        .tempo_events
        .first()
        .map(|e| e.milli_bpm)
        .unwrap_or(120_000)
        .max(20_000);
    let us_per_beat = (60_000_000_000u64 / mbpm).min(0x00FF_FFFF) as u32;
    let tempo_track: Track<'static> = vec![
        TrackEvent {
            delta: u28::new(0),
            kind: TrackEventKind::Meta(MetaMessage::Tempo(u24::new(us_per_beat))),
        },
        TrackEvent {
            delta: u28::new(0),
            kind: TrackEventKind::Meta(MetaMessage::EndOfTrack),
        },
    ];
    smf.tracks.push(tempo_track);

    // 保留所有 owned 字符串缓冲以供 midly 借用写出
    let track_names: Vec<Vec<u8>> = snapshot
        .tracks
        .iter()
        .map(|track| track.name.as_ref().unwrap_or(&track.id).as_bytes().to_vec())
        .collect();
    let lyric_bufs: Vec<Vec<Vec<u8>>> = snapshot
        .tracks
        .iter()
        .map(|t| {
            t.notes
                .iter()
                .map(|n| {
                    n.content
                        .lyric
                        .as_deref()
                        .unwrap_or("a")
                        .as_bytes()
                        .to_vec()
                })
                .collect()
        })
        .collect();

    for (ti, track) in snapshot.tracks.iter().enumerate() {
        enum Ev<'a> {
            TrackName(&'a [u8]),
            Lyric(&'a [u8]),
            NoteOn(u8),
            NoteOff(u8),
        }
        let mut timed: Vec<(u64, u8, Ev<'_>)> = Vec::new();
        timed.push((0, 0, Ev::TrackName(&track_names[ti])));
        for (ni, note) in track.notes.iter().enumerate() {
            // MIDI is a lossy exchange projection; ratio/non-integer pitches are
            // rounded to the nearest key in the demo's plain SMF export.
            let key = crate::pitch_support::midi_key(&note.content.pitch).clamp(0, 127) as u8;
            timed.push((note.start_tick, 1, Ev::Lyric(&lyric_bufs[ti][ni])));
            timed.push((note.start_tick, 2, Ev::NoteOn(key)));
            timed.push((note.end_tick, 0, Ev::NoteOff(key)));
        }
        timed.sort_by_key(|(tick, order, _)| (*tick, *order));

        let mut midi_track: Track<'_> = Vec::with_capacity(timed.len() + 1);
        let mut last_tick = 0u64;
        for (tick, _, ev) in timed {
            let delta = tick.saturating_sub(last_tick).min(0x0FFF_FFFF) as u32;
            last_tick = tick;
            let kind = match ev {
                Ev::TrackName(b) => TrackEventKind::Meta(MetaMessage::TrackName(b)),
                Ev::Lyric(b) => TrackEventKind::Meta(MetaMessage::Lyric(b)),
                Ev::NoteOn(k) => TrackEventKind::Midi {
                    channel: u4::new((ti % 16) as u8),
                    message: MidiMessage::NoteOn {
                        key: u7::new(k),
                        vel: u7::new(96),
                    },
                },
                Ev::NoteOff(k) => TrackEventKind::Midi {
                    channel: u4::new((ti % 16) as u8),
                    message: MidiMessage::NoteOff {
                        key: u7::new(k),
                        vel: u7::new(0),
                    },
                },
            };
            midi_track.push(TrackEvent {
                delta: u28::new(delta),
                kind,
            });
        }
        midi_track.push(TrackEvent {
            delta: u28::new(0),
            kind: TrackEventKind::Meta(MetaMessage::EndOfTrack),
        });
        smf.tracks.push(midi_track);
    }

    let mut out = Vec::new();
    smf.write(&mut out)
        .map_err(|e| format!("MIDI 写出失败：{e}"))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use parhelion_app::{PinHost, SvsSession};
    use parhelion_host::WorkspaceScopedMinter;

    #[test]
    fn preview_filters_tracks_before_assigning_roles() {
        let mut smf = Smf::new(Header::new(
            Format::Parallel,
            Timing::Metrical(u15::new(480)),
        ));
        smf.tracks.push(vec![TrackEvent {
            delta: 0.into(),
            kind: TrackEventKind::Meta(MetaMessage::EndOfTrack),
        }]);
        for pitch in [48, 60, 72] {
            let event = |delta, velocity| TrackEvent {
                delta: u28::new(delta),
                kind: TrackEventKind::Midi {
                    channel: 0.into(),
                    message: MidiMessage::NoteOn {
                        key: u7::new(pitch),
                        vel: u7::new(velocity),
                    },
                },
            };
            smf.tracks.push(vec![
                TrackEvent {
                    delta: 0.into(),
                    kind: TrackEventKind::Meta(MetaMessage::TrackName(b"Vocal")),
                },
                event(240, 90),
                event(480, 0),
                TrackEvent {
                    delta: 0.into(),
                    kind: TrackEventKind::Meta(MetaMessage::EndOfTrack),
                },
            ]);
        }
        let mut bytes = Vec::new();
        smf.write_std(&mut bytes).unwrap();
        let mut preview = import_midi(&bytes).unwrap();
        assert_eq!(preview.tracks.len(), 3);
        assert_eq!(preview.tracks[0].number, 2);
        assert_eq!(preview.tracks[0].name, "Vocal");
        preview.tracks[0].selected = false;
        let tracks = preview.selected_tracks().unwrap();
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].id, "lead");
        assert_eq!(tracks[0].notes[0].content.pitch, 60.into());
        assert_eq!(tracks[0].notes[0].start_tick, 240);
        assert_eq!(tracks[1].id, "harmony");
        assert_eq!(tracks[1].notes[0].content.pitch, 72.into());
        for track in &mut preview.tracks {
            track.selected = false;
        }
        assert!(preview.selected_tracks().is_err());
    }

    #[test]
    fn midi_export_and_import_roundtrip_preserves_tempo_tracks_lyrics_and_pitches() {
        let minter = WorkspaceScopedMinter::new("midi-test").expect("minter");
        let mint = |seq: u64, idx: u64| minter.mint(seq, idx);
        let host = PinHost {
            digest: &parhelion_host::pin_base_digest,
            voicebank_digest: Some("vb"),
            phonology_digest: Some("ph"),
            phonemes: crate::phonetics::probe_from_per_note(&crate::phonetics::kernel_phonemes),
            seam_schema_for: None,
            source_phonology: None,
            source_phonemes: None,
            mint_id: &mint,
        };
        let mut n0 = NewNote::new("n0", 0, 480, 64);
        n0.content.lyric = Some("风".to_owned());
        let mut n1 = NewNote::new("n1", 480, 960, 67);
        n1.content.lyric = Some("吹".to_owned());
        let session = SvsSession::from_score(
            "midi-test",
            vec![InitialTrack {
                id: "lead".to_owned(),
                notes: vec![n0, n1],
            }],
            TARGET_TPQN,
            Some(108_000),
            Vec::new(),
            &host,
        )
        .expect("session");

        let bytes = export_midi(&session.snapshot()).expect("export");
        let imported = import_midi(&bytes).expect("import");
        assert!((imported.tempo_milli_bpm as i64 - 108_000).abs() <= 500);
        assert_eq!(imported.tracks.len(), 1);
        assert_eq!(imported.tracks[0].notes.len(), 2);
        assert_eq!(imported.tracks[0].notes[0].content.pitch, 64.into());
        assert_eq!(
            imported.tracks[0].notes[0].content.lyric.as_deref(),
            Some("风")
        );
        assert_eq!(imported.tracks[0].notes[1].start_tick, 480);
        assert_eq!(imported.tracks[0].notes[1].end_tick, 960);
        assert_eq!(
            imported.tracks[0].notes[1].content.lyric.as_deref(),
            Some("吹")
        );
    }
}
