//! Groups put together by hand from the bit layouts of IEC 62106 (not by an encoder of this
//! crate), sent through the block layer and the group decoder.

use super::super::{RT_END, RdsDecoder};
use super::*;
use crate::testsig::group_bits;

const PI: u16 = 0xD3C2;

/// Block B: group type, version, TP = 0, PTY = 10 and the five group specific bits.
fn block_b(group: u16, version_b: bool, low: u16) -> u16 {
    group << 12 | u16::from(version_b) << 11 | 10 << 5 | low
}

/// A version A group.
fn group(kind: u16, low: u16, c: u16, d: u16) -> [u16; 4] {
    [PI, block_b(kind, false, low), c, d]
}

fn pair(x: u8, y: u8) -> u16 {
    u16::from_be_bytes([x, y])
}

/// Channel code of a VHF frequency in 100 kHz steps (`f(984)` = 98.4 MHz).
fn f(tenth_mhz: u16) -> u8 {
    (tenth_mhz - 875) as u8
}

/// Feeds the groups `repeat` times; one filler group in front gives the block sync and the PI.
fn decode(groups: &[[u16; 4]], repeat: usize) -> RdsDecoder {
    let filler = group(7, 0, 0, 0);
    let mut all = vec![filler, filler];
    for _ in 0..repeat {
        all.extend_from_slice(groups);
    }
    let mut dec = RdsDecoder::new(256_000.0);
    dec.push_bits(&group_bits(&all));
    dec
}

fn khz(list: &AfList) -> Vec<u32> {
    list.entries.iter().map(|e| e.khz).collect()
}

#[test]
fn alternative_frequencies_method_a() {
    // Five frequencies (code 229) starting with 98.4; an LF/MF one behind code 250, and filler.
    let groups = [
        group(0, 0, pair(229, f(984)), 0x2020),
        group(0, 1, pair(f(1002), f(1057)), 0x2020),
        group(0, 2, pair(f(876), 205), 0x2020),
        group(0, 3, pair(250, 16), 0x2020),
    ];
    assert!(decode(&groups, 1).details().af.is_empty(), "heard once");
    let af = decode(&groups, 3).details().af;
    assert_eq!(af.len(), 1);
    assert!(!af[0].method_b);
    assert_eq!(af[0].tuned_khz, Some(98_400));
    assert_eq!(khz(&af[0]), [98_400, 100_200, 105_700, 87_600, 531]);
}

#[test]
fn alternative_frequencies_method_b_with_regional_variants() {
    // Transmitter 98.4: pairs carry it; ascending order = same programme, descending =
    // regional variant. A second list belongs to the transmitter 101.1.
    let groups = [
        group(0, 0, pair(229, f(984)), 0x2020),
        group(0, 1, pair(f(891), f(984)), 0x2020),
        group(0, 2, pair(f(1003), f(984)), 0x2020),
        group(0, 3, pair(227, f(1011)), 0x2020),
        group(0, 0, pair(f(1011), f(1042)), 0x2020),
    ];
    let af = decode(&groups, 3).details().af;
    assert_eq!(af.len(), 2);
    assert!(af.iter().all(|l| l.method_b));
    assert_eq!(
        af[0].entries,
        [
            Af {
                khz: 89_100,
                regional: false
            },
            Af {
                khz: 100_300,
                regional: true
            },
        ]
    );
    assert_eq!(af[1].tuned_khz, Some(101_100));
    assert_eq!(khz(&af[1]), [104_200]);
}

#[test]
fn enhanced_other_networks() {
    let on = 0xD3C5;
    let eon = |variant: u16, c: u16| group(14, 0x10 | variant, c, on);
    let groups = [
        eon(0, 0x4F54), // "OT"
        eon(1, 0x4845), // "HE"
        eon(2, 0x5220), // "R "
        eon(3, 0x4F4E), // "ON"
        eon(4, pair(f(901), f(955))),
        eon(5, pair(f(984), f(1023))),
        eon(12, 0x8001),
        eon(13, 1 << 11 | 1),
        eon(14, 25 << 11 | 17 << 6 | 30),
    ];
    let e = decode(&groups, 3).details().eon;
    assert_eq!(e.len(), 1);
    let n = &e[0];
    assert_eq!(n.pi, on);
    assert_eq!(n.ps.as_deref(), Some("OTHER ON"));
    assert_eq!(n.af_khz, [90_100, 95_500]);
    assert_eq!(n.mapped_khz, [(98_400, 102_300)]);
    assert_eq!((n.pty, n.tp, n.ta), (Some(1), Some(true), Some(true)));
    assert_eq!(n.linkage, Some(0x8001));
    assert_eq!(
        n.pin,
        Some(Pin {
            day: 25,
            hour: 17,
            minute: 30
        })
    );
    // 14B announces the end of the traffic announcement of the other network.
    let off = [PI, block_b(14, true, 0x10), PI, on];
    let mut all = groups.repeat(2);
    all.extend([off, off]);
    let n = decode(&all, 1).details().eon[0].clone();
    assert_eq!((n.ta, n.tp), (Some(false), Some(true)));
}

#[test]
fn radiotext_plus_title_and_artist() {
    let text = b"Now: Kraftwerk - Autobahn";
    let mut bytes = text.to_vec();
    bytes.push(RT_END);
    bytes.resize(28, b' ');
    let mut groups: Vec<[u16; 4]> = bytes
        .chunks(4)
        .enumerate()
        .map(|(seg, c)| {
            group(
                2,
                seg as u16,
                u16::from_be_bytes([c[0], c[1]]),
                u16::from_be_bytes([c[2], c[3]]),
            )
        })
        .collect();
    // 3A: RT+ is carried in group 11A (code 0b10110).
    groups.push(group(3, 22, 0x0000, AID_RT_PLUS));
    // Item running; artist (4) "Kraftwerk" at 5 (length marker 8), title (1) "Autobahn" at 17
    // (length marker 7).
    let (ct1, s1, l1, ct2, s2, l2) = (4u16, 5u16, 8u16, 1u16, 17u16, 7u16);
    groups.push(group(
        11,
        0x08 | ct1 >> 3,
        (ct1 & 7) << 13 | s1 << 7 | l1 << 1 | ct2 >> 5,
        (ct2 & 0x1F) << 11 | s2 << 5 | l2,
    ));
    let d = decode(&groups, 3).details();
    assert_eq!(d.oda, [(22, AID_RT_PLUS)]);
    let plus = d.rt_plus.expect("tags");
    assert!(plus.running);
    let tags: Vec<(u8, &str)> = plus
        .tags
        .iter()
        .map(|t| (t.content, t.text.as_str()))
        .collect();
    assert_eq!(tags, [(4, "Kraftwerk"), (1, "Autobahn")]);
    // A new message makes the old tags meaningless.
    let mut next = groups.clone();
    next.truncate(groups.len() - 2);
    for g in &mut next {
        g[1] |= 0x0010;
    }
    let mut all = groups.repeat(3);
    all.extend(next.repeat(2));
    assert_eq!(decode(&all, 1).details().rt_plus, None);
}

#[test]
fn clock_time_and_date() {
    // 25 December 2026 is Modified Julian Date 61399; 10:15 UTC, offset +1 h (two half hours).
    let (mjd, hour, minute) = (61_399u32, 10u16, 15u16);
    let clock = |minute: u16| {
        group(
            4,
            (mjd >> 15) as u16,
            ((mjd & 0x7FFF) << 1) as u16 | hour >> 4,
            (hour & 0x0F) << 12 | minute << 6 | 2,
        )
    };
    let d = decode(&[clock(minute)], 1).details();
    assert_eq!(
        d.clock,
        Some(Clock {
            unix_s: 1_798_193_700,
            offset_min: 60
        })
    );
    // A clean group that does not follow the shown time needs a successor to be believed.
    let jump = clock(55);
    let d = decode(&[clock(minute), jump], 1).details();
    assert_eq!(d.clock.map(|c| c.unix_s), Some(1_798_193_700));
    let d = decode(&[clock(minute), jump, clock(56)], 1).details();
    assert_eq!(d.clock.map(|c| c.unix_s), Some(1_798_193_700 + 41 * 60));
}

#[test]
fn programme_type_name() {
    let groups = [
        group(10, 0, 0x466F_u16, 0x6F74), // "Foot"
        group(10, 0, 0x466F_u16, 0x6F74),
        group(10, 1, 0x6261_u16, 0x6C6C), // "ball"
    ];
    let d = decode(&groups, 2).details();
    assert_eq!(d.ptyn.as_deref(), Some("Football"));
}

#[test]
fn country_code_language_and_programme_item_number() {
    let pin = 24 << 11 | 20 << 6 | 15;
    let groups = [
        group(1, 0, 0x00E0, pin),         // variant 0: ECC E0
        group(1, 0, 3 << 12 | 0x08, pin), // variant 3: language 8 (German)
    ];
    let d = decode(&groups, 1).details();
    assert_eq!((d.ecc, d.language), (Some(0xE0), Some(0x08)));
    assert_eq!(
        d.pin,
        Some(Pin {
            day: 24,
            hour: 20,
            minute: 15
        })
    );
    // A different country code needs two receptions.
    let other = group(1, 0, 0x00E1, pin);
    let mut all = groups.to_vec();
    all.push(other);
    assert_eq!(decode(&all, 1).details().ecc, Some(0xE0));
    all.push(other);
    assert_eq!(decode(&all, 1).details().ecc, Some(0xE1));
}

#[test]
fn decoder_identification_and_fast_switching() {
    // Segment 3 carries "stereo", segment 0 "dynamic PTY"; bit 2 is the flag.
    let groups = [
        group(0, 0x04, 0xE0E0, 0x2020),
        group(0, 0x03 | 0x04, 0xE0E0, 0x2020),
        group(0, 0x01, 0xE0E0, 0x2020),
    ];
    let d = decode(&groups, 1).details();
    assert_eq!(
        d.di,
        Di {
            stereo: Some(true),
            artificial_head: None,
            compressed: Some(false),
            dynamic_pty: Some(true),
        }
    );
    // 15B: TA on, speech, segment 2 (artificial head) set.
    let fast = [PI, block_b(15, true, 0x10 | 0x04 | 0x02), PI, 0x0000];
    let dec = decode(&[fast], 2);
    assert_eq!(dec.info().ta, Some(true));
    assert_eq!(dec.info().music, Some(false));
    assert_eq!(dec.details().di.artificial_head, Some(true));
}

#[test]
fn group_statistics_and_station_change() {
    let groups = [
        group(0, 0, pair(225, f(984)), 0x2020),
        group(1, 0, 0x00E0, 0),
    ];
    let mut dec = decode(&groups, 3);
    let d = dec.details();
    assert_eq!(d.groups.iter().find(|g| g.0 == 0), Some(&(0, 3)));
    assert_eq!(d.groups.iter().find(|g| g.0 == 2), Some(&(2, 3)));
    assert!(d.blocks.good >= 24);
    assert_eq!((d.blocks.bad, d.blocks.corrected), (0, 0));
    assert_eq!(d.ecc, Some(0xE0), "known before the station changes");
    let revision = dec.details_revision();
    let mut other = group(7, 0, 0, 0);
    other[0] = 0x1234;
    dec.push_bits(&group_bits(&[other, other, other]));
    assert_eq!(dec.details().ecc, None, "nothing of the old station");
    assert!(dec.details_revision() > revision);
}

#[test]
fn a_corrected_group_does_not_add_entries() {
    let groups = [
        group(0, 0, pair(226, f(984)), 0x2020),
        group(0, 1, pair(f(891), f(893)), 0x2020),
    ];
    let mut bits = group_bits(&[group(7, 0, 0, 0), group(7, 0, 0, 0)]);
    let start = bits.len();
    bits.extend(group_bits(&groups.repeat(2)));
    // One wrong bit in block C of the second pair group of the first cycle only.
    bits[start + 104 + 52 + 3] ^= true;
    let mut dec = RdsDecoder::new(256_000.0);
    dec.push_bits(&bits);
    assert_eq!(dec.details().blocks.corrected, 1);
    let af = dec.details().af;
    assert_eq!(
        khz(&af[0]),
        [98_400],
        "the pair was received only once intact"
    );
}

#[test]
fn eon_frequency_behind_code_250_is_lf_mf() {
    let on = 0xD3C5;
    let groups = [group(14, 4, pair(250, 16), on)];
    let e = decode(&groups, 3).details().eon;
    assert_eq!(e[0].af_khz, [531]);
}

#[test]
fn programme_item_number_zero_clears_it() {
    let on = 0xD3C5;
    let pin = 24 << 11 | 20 << 6 | 15;
    let set = [group(1, 0, 0x00E0, pin), group(14, 14, pin, on)];
    let d = decode(&set, 3).details();
    assert!(d.pin.is_some() && d.eon[0].pin.is_some());
    let mut all = set.repeat(3);
    all.extend([group(1, 0, 0x00E0, 0), group(14, 14, 0, on)].repeat(2));
    let d = decode(&all, 1).details();
    assert_eq!((d.pin, d.eon[0].pin), (None, None));
}

#[test]
fn many_alternative_frequency_pairs_are_still_confirmed() {
    // Eight method B lists with 17 pairs each: more different pairs than any single list keeps.
    let mut groups = Vec::new();
    for list in 0..8u8 {
        let head = 10 + list;
        groups.push(group(0, 0, pair(249, head), 0x2020));
        for other in 0..17u8 {
            groups.push(group(0, 1, pair(head, 40 + other), 0x2020));
        }
    }
    let af = decode(&groups, 3).details().af;
    assert_eq!(af.len(), AF_LISTS);
    assert!(af.iter().all(|l| l.entries.len() == AF_PAIRS));
}

#[test]
fn all_mapped_frequencies_of_another_network_are_kept() {
    let on = 0xD3C5;
    let groups: Vec<[u16; 4]> = (0..7)
        .map(|i| group(14, 5 + i % 4, pair(f(984), f(900) + i as u8), on))
        .collect();
    assert_eq!(decode(&groups, 3).details().eon[0].mapped_khz.len(), 7);
}

#[test]
fn a_temporary_fault_is_not_an_application_group() {
    let groups = [group(3, 31, 0, 0xCD46)];
    assert!(decode(&groups, 3).details().oda.is_empty());
}

/// RadioText "ABCDEFGH" (flag `ab`), RT+ registered in group 11A.
fn rt_and_oda(ab: u16, text: &[u8; 8]) -> Vec<[u16; 4]> {
    let word = |i: usize| u16::from_be_bytes([text[i], text[i + 1]]);
    vec![
        group(2, ab << 4, word(0), word(2)),
        group(2, ab << 4 | 1, word(4), word(6)),
        group(2, ab << 4 | 2, u16::from_be_bytes([RT_END, b' ']), 0x2020),
        group(3, 22, 0, AID_RT_PLUS),
    ]
}

/// An 11A group with one tag (content, start, length marker), item running.
fn one_tag(content: u16, start: u16, len: u16) -> [u16; 4] {
    group(
        11,
        0x08 | content >> 3,
        (content & 7) << 13 | start << 7 | len << 1,
        0,
    )
}

#[test]
fn radiotext_plus_keeps_one_tag_per_content_type() {
    let mut groups = rt_and_oda(0, b"ABCDEFGH");
    // Different tags in alternating groups, as stations with many content types send them.
    groups.extend([one_tag(1, 0, 1), one_tag(4, 2, 1), one_tag(33, 4, 1)]);
    let tags = decode(&groups, 3).details().rt_plus.expect("tags").tags;
    let texts: Vec<&str> = tags.iter().map(|t| t.text.as_str()).collect();
    assert_eq!(texts, ["AB", "CD", "EF"]);
}

#[test]
fn radiotext_plus_tags_need_two_receptions_after_a_text_change() {
    let mut first = rt_and_oda(0, b"ABCDEFGH");
    first.push(one_tag(1, 0, 1));
    let mut all = first.repeat(3);
    all.extend(rt_and_oda(1, b"IJKLMNOP"));
    all.push(one_tag(1, 0, 1));
    assert_eq!(decode(&all, 1).details().rt_plus, None, "heard once");
    all.push(one_tag(1, 0, 1));
    let plus = decode(&all, 1).details().rt_plus.expect("tags");
    assert_eq!(plus.tags[0].text, "IJ");
}
