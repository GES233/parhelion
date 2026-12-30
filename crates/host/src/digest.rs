//! HC-03：跨进程稳定的身份摘要。
//!
//! 规范字节串以固定版本信封、长度前缀的 schema 域名和各字段的精确编码组成。
//! 字符串按 UTF-8 原字节编码，不做 Unicode 规范化：不同 Rust 字符串就是不同底料。

use num_bigint::BigInt;
use parhelion::{
    pin::{PhonemeCorrespondenceV1, ScoreRegionV1},
    pin_lifecycle::{OutputBase, OutputChannel, PacketValues, PinBase, output_channel},
    temporal::coord::Coord,
};
use sha2::{Digest, Sha256};

const ENVELOPE: &[u8] = b"parhelion.digest.v1";
const SCORE_REGION_DOMAIN: &str = "parhelion.pinBase.scoreRegionV1";
const PHONEME_CORRESPONDENCE_DOMAIN: &str = "parhelion.pinBase.phonemeCorrespondenceV1";
const OUTPUT_BASE_DOMAIN: &str = "parhelion.outputBase.v1";
const HEX: &[u8; 16] = b"0123456789abcdef";

/// 对一个已经规范编码的自定义底料做带域隔离的 SHA-256。
///
/// 域名本身参与哈希并带长度前缀；`payload` 必须由调用方按稳定字段顺序编码，
/// 变长字段必须自带长度前缀。修改编码规则或语义时必须升级域名或 `ENVELOPE`。
pub fn tagged_sha256(domain: &str, payload: &[u8]) -> String {
    let mut bytes = envelope(domain);
    bytes.extend_from_slice(payload);
    finish(bytes)
}

/// `PinBase` 的稳定摘要，可直接作为 `PinLifecycle` 的 `digest` 回调。
pub fn pin_base_digest(base: &PinBase) -> String {
    match base {
        PinBase::ScoreRegionV1(base) => score_region_digest(base),
        PinBase::PhonemeCorrespondenceV1(base) => phoneme_correspondence_digest(base),
    }
}

/// `OutputBase` 的稳定摘要，可直接作为输出锚与合并检查的 `digest` 回调。
pub fn output_base_digest(base: &OutputBase) -> String {
    let mut canonical = Canonical::new(OUTPUT_BASE_DOMAIN);
    canonical.output_channel(&base.channel);
    canonical.bigint(&base.start_frame);
    canonical.bigint(&base.end_frame);
    canonical.coord(&base.frame_rate);
    canonical.u64(len(base.segments.len()));
    for segment in &base.segments {
        canonical.string(&segment.language);
        canonical.string(&segment.phoneme);
        canonical.u64(segment.start_offset);
        canonical.u64(segment.end_offset);
    }
    canonical.packet_values(&base.values);
    canonical.finish()
}

fn score_region_digest(base: &ScoreRegionV1) -> String {
    let mut canonical = Canonical::new(SCORE_REGION_DOMAIN);
    canonical.string(&base.track_id);
    canonical.string(&base.note_id);
    canonical.string(&base.coordinates);
    canonical.finish()
}

fn phoneme_correspondence_digest(base: &PhonemeCorrespondenceV1) -> String {
    let mut canonical = Canonical::new(PHONEME_CORRESPONDENCE_DOMAIN);
    canonical.string(&base.track_id);
    canonical.string(&base.note_id);
    canonical.string(&base.unit_head);
    canonical.u64(len(base.members.len()));
    for member in &base.members {
        canonical.string(&member.note_id);
        canonical.optional_string(member.lyric.as_deref());
        canonical.phonemes(member.phonemes.as_deref());
    }
    canonical.optional_string(base.phonology_digest.as_deref());
    canonical.finish()
}

fn len(value: usize) -> u64 {
    u64::try_from(value).expect("canonical input length must fit in u64")
}

fn envelope(domain: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(ENVELOPE);
    bytes.extend_from_slice(&len(domain.len()).to_be_bytes());
    bytes.extend_from_slice(domain.as_bytes());
    bytes
}

fn finish(bytes: Vec<u8>) -> String {
    let digest = Sha256::digest(&bytes);
    let mut encoded = String::with_capacity("sha256:".len() + digest.len() * 2);
    encoded.push_str("sha256:");
    for &byte in &digest {
        encoded.push(HEX[usize::from(byte >> 4)] as char);
        encoded.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    encoded
}

struct Canonical(Vec<u8>);

impl Canonical {
    fn new(domain: &str) -> Self {
        Self(envelope(domain))
    }

    fn finish(self) -> String {
        finish(self.0)
    }

    fn u64(&mut self, value: u64) {
        self.0.extend_from_slice(&value.to_be_bytes());
    }

    fn bytes(&mut self, value: &[u8]) {
        self.u64(len(value.len()));
        self.0.extend_from_slice(value);
    }

    fn string(&mut self, value: &str) {
        self.bytes(value.as_bytes());
    }

    fn optional_string(&mut self, value: Option<&str>) {
        match value {
            None => self.0.push(0),
            Some(value) => {
                self.0.push(1);
                self.string(value);
            }
        }
    }

    fn phonemes(&mut self, value: Option<&[(String, String)]>) {
        let Some(value) = value else {
            self.0.push(0);
            return;
        };
        self.0.push(1);
        self.u64(len(value.len()));
        for (language, phoneme) in value {
            self.string(language);
            self.string(phoneme);
        }
    }

    fn bigint(&mut self, value: &BigInt) {
        self.bytes(&value.to_signed_bytes_be());
    }

    fn coord(&mut self, value: &Coord) {
        self.bigint(value.numer());
        self.bigint(value.denom());
    }

    // 内置通道沿用原单字节编码（duration=0、pitch=1）以保持既有黄金哈希；
    // 其他通道用标签 0x02 + 长度前缀 UTF-8 字节串编码，保证确定且不会与 0/1 混淆。
    fn output_channel(&mut self, value: &OutputChannel) {
        match value.as_str() {
            output_channel::DURATION => self.0.push(0),
            output_channel::PITCH => self.0.push(1),
            other => {
                self.0.push(2);
                self.string(other);
            }
        }
    }

    fn packet_values(&mut self, value: &PacketValues) {
        match value {
            PacketValues::Duration(values) => {
                self.0.push(0);
                self.u64(len(values.len()));
                for value in values {
                    self.u64(*value);
                }
            }
            PacketValues::Pitch(values) => {
                self.0.push(1);
                self.u64(len(values.len()));
                for value in values {
                    self.coord(value);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use parhelion::{
        pin::{GroupFact, NOTE_TICK_COORDINATES, PhonemeCorrespondenceV1, ScoreRegionV1},
        pin_lifecycle::{OutputBase, PacketValues, PinBase, SegmentShape, output_channel},
        temporal::coord::of_fraction,
    };

    use super::*;

    fn coord(value: i64) -> Coord {
        of_fraction(BigInt::from(value), BigInt::from(1)).unwrap()
    }

    fn score_region(track_id: &str, note_id: &str, coordinates: &str) -> PinBase {
        PinBase::ScoreRegionV1(ScoreRegionV1 {
            track_id: track_id.to_owned(),
            note_id: note_id.to_owned(),
            coordinates: coordinates.to_owned(),
        })
    }

    fn phoneme_correspondence() -> PinBase {
        PinBase::PhonemeCorrespondenceV1(PhonemeCorrespondenceV1 {
            track_id: "lead".to_owned(),
            note_id: "n1b".to_owned(),
            unit_head: "n1".to_owned(),
            members: vec![
                GroupFact {
                    note_id: "n1".to_owned(),
                    lyric: Some("la".to_owned()),
                    phonemes: Some(vec![
                        ("zh".to_owned(), "l".to_owned()),
                        ("zh".to_owned(), "a".to_owned()),
                    ]),
                },
                GroupFact {
                    note_id: "n1b".to_owned(),
                    lyric: Some("la".to_owned()),
                    phonemes: Some(vec![("zh".to_owned(), "a".to_owned())]),
                },
            ],
            phonology_digest: Some("ph/1".to_owned()),
        })
    }

    fn output_base() -> OutputBase {
        OutputBase {
            channel: output_channel::PITCH.to_owned(),
            start_frame: BigInt::from(-3),
            end_frame: BigInt::from(2),
            frame_rate: coord(100),
            segments: vec![
                SegmentShape {
                    language: "zh".to_owned(),
                    phoneme: "l".to_owned(),
                    start_offset: 0,
                    end_offset: 2,
                },
                SegmentShape {
                    language: "zh".to_owned(),
                    phoneme: "a".to_owned(),
                    start_offset: 2,
                    end_offset: 5,
                },
            ],
            values: PacketValues::Pitch(vec![
                coord(60),
                of_fraction(BigInt::from(-121), BigInt::from(2)).unwrap(),
            ]),
        }
    }

    #[test]
    fn digest_has_a_pinned_sha256_shape() {
        let score = score_region("lead", "n1", NOTE_TICK_COORDINATES);
        let digest = pin_base_digest(&score);
        assert_eq!(
            digest,
            "sha256:a6b637d99a9fa2a6736804eddc42de54c3d655e8667974edc931f91e8dd7e3f1"
        );
        assert_eq!(
            pin_base_digest(&phoneme_correspondence()),
            "sha256:f2c54076f47d0a2d86bac37d5649264ff90cf98045d41009c8fdc5a04e160637"
        );
        assert_eq!(
            output_base_digest(&output_base()),
            "sha256:0bcb6afd017c77f72ca126699c300f7153aad7f4c273578eabde97a03cb31d80"
        );
        assert_eq!(
            tagged_sha256("parhelion.test.v1", b"abc"),
            "sha256:734b4829af2a8acfd19988e5f67498baf669044cff4a0127c9728a1611ce567b"
        );

        let pin_callback: &parhelion::pin_lifecycle::BaseDigest<'_> = &pin_base_digest;
        assert_eq!(pin_callback(&score), digest);
        let output_callback: &dyn Fn(&OutputBase) -> String = &output_base_digest;
        assert_eq!(
            output_callback(&output_base()),
            output_base_digest(&output_base())
        );
    }

    #[test]
    fn score_region_identity_is_exact_and_field_framed() {
        let base = score_region("lead", "n1", NOTE_TICK_COORDINATES);
        let digest = pin_base_digest(&base);
        assert_eq!(pin_base_digest(&base), digest);
        assert_ne!(
            pin_base_digest(&score_region("other", "n1", NOTE_TICK_COORDINATES)),
            digest
        );
        assert_ne!(
            pin_base_digest(&score_region("lead", "n1b", NOTE_TICK_COORDINATES)),
            digest
        );
        assert_ne!(
            pin_base_digest(&score_region("lead", "n1", "frame")),
            digest
        );
        assert_ne!(
            pin_base_digest(&score_region("ab", "c", NOTE_TICK_COORDINATES)),
            pin_base_digest(&score_region("a", "bc", NOTE_TICK_COORDINATES))
        );
        let composed = "e\u{0301}";
        assert_eq!(
            pin_base_digest(&score_region("é", "n1", NOTE_TICK_COORDINATES)),
            pin_base_digest(&score_region("é", "n1", NOTE_TICK_COORDINATES))
        );
        assert_ne!(
            pin_base_digest(&score_region("é", "n1", NOTE_TICK_COORDINATES)),
            pin_base_digest(&score_region(composed, "n1", NOTE_TICK_COORDINATES))
        );
    }

    #[test]
    fn phoneme_correspondence_digest_covers_identity_group_and_digest() {
        let PinBase::PhonemeCorrespondenceV1(base) = phoneme_correspondence() else {
            unreachable!()
        };
        let digest = pin_base_digest(&PinBase::PhonemeCorrespondenceV1(base.clone()));
        let check = |changed: PhonemeCorrespondenceV1| {
            assert_ne!(
                pin_base_digest(&PinBase::PhonemeCorrespondenceV1(changed)),
                digest
            );
        };

        let mut changed = base.clone();
        changed.track_id = "harmony".to_owned();
        check(changed);
        let mut changed = base.clone();
        changed.note_id = "n1".to_owned();
        check(changed);
        let mut changed = base.clone();
        changed.unit_head = "n2".to_owned();
        check(changed);
        let mut changed = base.clone();
        changed.phonology_digest = None;
        check(changed);
        let mut changed = base.clone();
        changed.phonology_digest = Some(String::new());
        check(changed);
        let mut changed = base.clone();
        changed.members[0].note_id = "n2".to_owned();
        check(changed);
        let mut changed = base.clone();
        changed.members[0].lyric = None;
        check(changed);
        let mut changed = base.clone();
        changed.members[0].lyric = Some(String::new());
        check(changed);
        let mut changed = base.clone();
        changed.members[0].phonemes = None;
        check(changed);
        let mut changed = base.clone();
        changed.members[0].phonemes = Some(Vec::new());
        check(changed);
        let mut changed = base.clone();
        changed.members[0].phonemes.as_mut().unwrap()[0].1 = "r".to_owned();
        check(changed);
        let mut changed = base.clone();
        changed.members.swap(0, 1);
        check(changed);
        let mut changed = base.clone();
        changed.members.pop();
        check(changed);
    }

    #[test]
    fn output_base_digest_covers_every_field_and_exact_numbers() {
        let base = output_base();
        let digest = output_base_digest(&base);
        let check = |changed: OutputBase| {
            assert_ne!(output_base_digest(&changed), digest);
        };

        let mut changed = base.clone();
        changed.channel = output_channel::DURATION.to_owned();
        changed.values = PacketValues::Duration(vec![10, 20]);
        check(changed);
        let mut changed = base.clone();
        changed.start_frame = BigInt::from(-2);
        check(changed);
        let mut changed = base.clone();
        changed.end_frame = BigInt::from(3);
        check(changed);
        let mut changed = base.clone();
        changed.frame_rate = coord(99);
        check(changed);
        let mut changed = base.clone();
        changed.segments[0].language = "en".to_owned();
        check(changed);
        let mut changed = base.clone();
        changed.segments[0].phoneme = "r".to_owned();
        check(changed);
        let mut changed = base.clone();
        changed.segments[0].start_offset = 1;
        check(changed);
        let mut changed = base.clone();
        changed.segments[0].end_offset = 3;
        check(changed);
        let mut changed = base.clone();
        changed.segments.push(changed.segments[0].clone());
        check(changed);
        let mut changed = base.clone();
        if let PacketValues::Pitch(values) = &mut changed.values {
            values[0] = coord(61);
        }
        check(changed);
        let mut changed = base.clone();
        if let PacketValues::Pitch(values) = &mut changed.values {
            values.push(coord(64));
        }
        check(changed);
        let mut changed = base.clone();
        changed.values = PacketValues::Duration(Vec::new());
        check(changed);

        let mut normalized = base.clone();
        normalized.frame_rate = of_fraction(BigInt::from(200), BigInt::from(2)).unwrap();
        assert_eq!(output_base_digest(&normalized), digest);

        let mut custom = base.clone();
        custom.channel = "energy".to_owned();
        assert_eq!(output_base_digest(&custom), output_base_digest(&custom));
        assert_ne!(output_base_digest(&custom), digest);
        let mut custom2 = custom.clone();
        custom2.channel = "energy2".to_owned();
        assert_ne!(output_base_digest(&custom), output_base_digest(&custom2));
    }

    #[test]
    fn domains_are_length_framed_and_separate() {
        assert_ne!(
            tagged_sha256("parhelion.test.v1", b"abc"),
            tagged_sha256("parhelion.test.v2", b"abc")
        );
        assert_ne!(tagged_sha256("a:b", b"c"), tagged_sha256("a", b"b:c"));
        assert_ne!(
            tagged_sha256("parhelion.test.v1", b"a\0b"),
            tagged_sha256("parhelion.test.v1", b"a\0c")
        );
        let score = pin_base_digest(&score_region("lead", "n1", NOTE_TICK_COORDINATES));
        assert_eq!(score.len(), "sha256:".len() + 64);
        assert!(score.starts_with("sha256:"));
        assert!(
            score["sha256:".len()..]
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        );
    }
}
