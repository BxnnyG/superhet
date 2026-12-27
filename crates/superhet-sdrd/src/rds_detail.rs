//! The decoder's extended RDS data as its wire message (`superhet_bus::rds::RdsDetailMessage`).

use superhet_bus::rds::{
    RdsAf, RdsAfList, RdsBlocks, RdsClock, RdsDetailMessage, RdsDi, RdsGroupCount, RdsOda,
    RdsOtherNetwork, RdsPin, RdsRtPlus, RdsTag,
};
use superhet_dsp::rds::{Pin, RdsDetails};

/// `"0A"` .. `"15B"` for a group type code (type * 2 + version).
fn group_name(code: u8) -> String {
    let version = if code & 1 == 0 { 'A' } else { 'B' };
    format!("{}{version}", code >> 1)
}

fn pin(p: Pin) -> RdsPin {
    RdsPin {
        day: p.day,
        hour: p.hour,
        minute: p.minute,
    }
}

/// `clock_age_s`: how long ago the clock time of `d` was received.
pub(crate) fn message(vfo: u32, d: RdsDetails, clock_age_s: u32) -> RdsDetailMessage {
    RdsDetailMessage {
        di: RdsDi {
            stereo: d.di.stereo,
            artificial_head: d.di.artificial_head,
            compressed: d.di.compressed,
            dynamic_pty: d.di.dynamic_pty,
        },
        ecc: d.ecc.map(|e| format!("{e:02X}")),
        language: d.language,
        pin: d.pin.map(pin),
        ptyn: d.ptyn,
        clock: d.clock.map(|c| RdsClock {
            unix_s: c.unix_s,
            offset_min: c.offset_min,
            age_s: clock_age_s,
        }),
        af: d
            .af
            .into_iter()
            .map(|l| RdsAfList {
                tuned_khz: l.tuned_khz,
                method_b: l.method_b,
                entries: l
                    .entries
                    .into_iter()
                    .map(|a| RdsAf {
                        khz: a.khz,
                        regional: a.regional,
                    })
                    .collect(),
            })
            .collect(),
        eon: d
            .eon
            .into_iter()
            .map(|n| RdsOtherNetwork {
                pi: format!("{:04X}", n.pi),
                ps: n.ps,
                pty: n.pty,
                tp: n.tp,
                ta: n.ta,
                pin: n.pin.map(pin),
                linkage: n.linkage,
                af_khz: n.af_khz,
                mapped_khz: n.mapped_khz,
            })
            .collect(),
        rt_plus: d.rt_plus.map(|r| RdsRtPlus {
            running: r.running,
            tags: r
                .tags
                .into_iter()
                .map(|t| RdsTag {
                    content: t.content,
                    text: t.text,
                })
                .collect(),
        }),
        oda: d
            .oda
            .into_iter()
            .map(|(code, aid)| RdsOda {
                group: group_name(code),
                aid: format!("{aid:04X}"),
            })
            .collect(),
        groups: d
            .groups
            .into_iter()
            .map(|(code, count)| RdsGroupCount {
                group: group_name(code),
                count,
            })
            .collect(),
        blocks: RdsBlocks {
            good: d.blocks.good,
            bad: d.blocks.bad,
            corrected: d.blocks.corrected,
        },
        ..RdsDetailMessage::empty(vfo)
    }
}

#[cfg(test)]
mod tests {
    use superhet_bus::rds::MAX_DETAIL_LEN;
    use superhet_dsp::rds::{
        AF_LISTS, AF_PAIRS, Af, AfList, BlockStats, Clock, EON_AF, EON_MAPPED, EON_MAX, ODA_MAX,
        OtherNetwork, RT_PLUS_TAGS, RtPlus, RtPlusTag,
    };

    use super::*;

    #[test]
    fn decoder_data_becomes_a_valid_message() {
        let details = RdsDetails {
            ecc: Some(0xE0),
            clock: Some(Clock {
                unix_s: 1_798_193_700,
                offset_min: 60,
            }),
            af: vec![AfList {
                tuned_khz: Some(98_400),
                method_b: false,
                entries: vec![Af {
                    khz: 89_100,
                    regional: false,
                }],
            }],
            oda: vec![(22, 0x4BD7)],
            groups: vec![(0, 7), (31, 1)],
            ..RdsDetails::default()
        };
        let msg = message(3, details, 12);
        assert_eq!(msg.clock.as_ref().map(|c| c.age_s), Some(12));
        assert_eq!(msg.ecc.as_deref(), Some("E0"));
        assert_eq!(msg.oda[0].group, "11A");
        assert_eq!(msg.oda[0].aid, "4BD7");
        assert_eq!(msg.groups[1].group, "15B");
        assert_eq!(RdsDetailMessage::parse(&msg.encode()), Ok(msg));
    }

    #[test]
    fn the_largest_possible_state_stays_under_the_wire_limit() {
        let pin = Some(Pin {
            day: 31,
            hour: 23,
            minute: 59,
        });
        // Three bytes each in UTF-8, the widest the RDS character set gets.
        let wide = |n: usize| Some("\u{2030}".repeat(n));
        let details = RdsDetails {
            ecc: Some(0xFF),
            language: Some(0xFF),
            pin,
            ptyn: wide(8),
            clock: Some(Clock {
                unix_s: i64::MAX / 2,
                offset_min: -840,
            }),
            af: vec![
                AfList {
                    tuned_khz: Some(107_900),
                    method_b: false,
                    entries: vec![
                        Af {
                            khz: 107_900,
                            regional: false
                        };
                        2 * AF_PAIRS + 1
                    ],
                };
                AF_LISTS
            ],
            eon: vec![
                OtherNetwork {
                    pi: 0xFFFF,
                    ps: wide(8),
                    pty: Some(31),
                    tp: Some(false),
                    ta: Some(false),
                    pin,
                    linkage: Some(0xFFFF),
                    af_khz: vec![107_900; EON_AF],
                    mapped_khz: vec![(107_900, 107_900); EON_MAPPED],
                };
                EON_MAX
            ],
            rt_plus: Some(RtPlus {
                running: false,
                tags: (0..RT_PLUS_TAGS)
                    .map(|_| RtPlusTag {
                        content: 63,
                        text: "\u{2030}".repeat(64),
                    })
                    .collect(),
            }),
            oda: vec![(30, 0xFFFF); ODA_MAX],
            groups: (0..32).map(|code| (code, u32::MAX)).collect(),
            blocks: BlockStats {
                good: u64::MAX,
                bad: u64::MAX,
                corrected: u64::MAX,
            },
            ..RdsDetails::default()
        };
        let len = message(u32::MAX, details, u32::MAX).encode().len();
        assert!(len <= MAX_DETAIL_LEN, "{len}");
    }
}
