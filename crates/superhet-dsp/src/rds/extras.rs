//! The RDS groups beyond PS and RadioText: alternative frequencies (0A), programme item number,
//! country and language codes (1A/1B), open data applications (3A), RadioText Plus, clock time
//! (4A), programme type name (10A), enhanced other networks (14A/14B) and fast switching
//! information (15B), plus group statistics.
//!
//! Everything is collected in fixed arrays so that decoding does not allocate; the readable
//! [`RdsDetails`] are built only when somebody asks for them.
//!
//! Confirmation follows the rules of PS and RadioText: a value that is new and arrives in
//! error-free blocks is taken at once, a value that needed a correction or that changes what is
//! shown needs a second reception. Entries of lists (frequencies, other networks, application
//! registrations) always need two receptions, because a single false entry would stay.

use super::rds_char;

/// Application identification of RadioText Plus.
pub const AID_RT_PLUS: u16 = 0x4BD7;

/// Capacities: what one station can make the decoder keep.
pub const AF_LISTS: usize = 8;
pub const AF_PAIRS: usize = 16;
pub const EON_MAX: usize = 12;
pub const EON_AF: usize = 25;
pub const EON_MAPPED: usize = 16;
pub const ODA_MAX: usize = 8;
pub const RT_PLUS_TAGS: usize = 6;
/// Unconfirmed entries remembered per kind. Must exceed the number of different entries a
/// station repeats in one cycle, else none of them is ever seen twice.
const SEEN: usize = 512;
/// The 3A group type code (15B) that reports a temporary data fault.
const ODA_FAULT: u8 = 31;

/// Modified Julian Date of 1970-01-01.
const MJD_UNIX_EPOCH: i64 = 40_587;

/// Decoder identification flags (0A/0B and 15B).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Di {
    pub stereo: Option<bool>,
    pub artificial_head: Option<bool>,
    pub compressed: Option<bool>,
    pub dynamic_pty: Option<bool>,
}

/// Programme item number: the scheduled start of the current item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pin {
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
}

/// Clock time of group 4A.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clock {
    /// UTC in seconds since 1970.
    pub unix_s: i64,
    /// Local time offset in minutes.
    pub offset_min: i16,
}

/// One alternative frequency.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Af {
    pub khz: u32,
    /// Method B only: the transmitter carries a regional variant of the programme.
    pub regional: bool,
}

/// The alternative frequencies announced for one transmitter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AfList {
    /// The frequency the list was announced for (method B: the transmitter's own).
    pub tuned_khz: Option<u32>,
    /// Method B (pairs with the tuned frequency) instead of method A (plain list).
    pub method_b: bool,
    pub entries: Vec<Af>,
}

/// Another network announced by enhanced other networks information (group 14).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtherNetwork {
    pub pi: u16,
    pub ps: Option<String>,
    pub pty: Option<u8>,
    pub tp: Option<bool>,
    pub ta: Option<bool>,
    pub pin: Option<Pin>,
    pub linkage: Option<u16>,
    /// Frequencies of the other network (method A).
    pub af_khz: Vec<u32>,
    /// Pairs of this network's frequency and the other network's frequency to use there.
    pub mapped_khz: Vec<(u32, u32)>,
}

/// One RadioText Plus tag with the text it points at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RtPlusTag {
    /// Content type (1 title, 4 artist, ...).
    pub content: u8,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RtPlus {
    /// The tagged item is on air right now.
    pub running: bool,
    pub tags: Vec<RtPlusTag>,
}

/// Block statistics since the last reset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BlockStats {
    pub good: u64,
    pub bad: u64,
    /// Part of `good` that needed an error correction.
    pub corrected: u64,
}

/// Everything decoded beyond [`super::RdsInfo`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RdsDetails {
    pub di: Di,
    /// Extended country code.
    pub ecc: Option<u8>,
    /// Language code of 1A variant 3.
    pub language: Option<u8>,
    pub pin: Option<Pin>,
    /// Programme type name.
    pub ptyn: Option<String>,
    pub clock: Option<Clock>,
    pub af: Vec<AfList>,
    pub eon: Vec<OtherNetwork>,
    pub rt_plus: Option<RtPlus>,
    /// Open data applications: group type code (type * 2 + version) and application id.
    pub oda: Vec<(u8, u16)>,
    /// Groups received with an error-free block B, by group type code (type * 2 + version).
    pub groups: Vec<(u8, u32)>,
    pub blocks: BlockStats,
}

/// A value that may change: see the module docs.
#[derive(Debug, Clone, Copy)]
struct Slot<T> {
    value: Option<T>,
    pending: Option<T>,
}

impl<T> Default for Slot<T> {
    fn default() -> Self {
        Self {
            value: None,
            pending: None,
        }
    }
}

impl<T: Copy + PartialEq> Slot<T> {
    /// Returns true when the shown value changed.
    fn offer(&mut self, v: T, clean: bool) -> bool {
        if self.value == Some(v) {
            self.pending = None;
            return false;
        }
        if (clean && self.value.is_none()) || self.pending == Some(v) {
            self.value = Some(v);
            self.pending = None;
            return true;
        }
        self.pending = Some(v);
        false
    }
}

/// A ring of keys received once.
#[derive(Debug, Clone)]
struct Seen {
    keys: [u64; SEEN],
    len: usize,
    next: usize,
}

impl Default for Seen {
    fn default() -> Self {
        Self {
            keys: [0; SEEN],
            len: 0,
            next: 0,
        }
    }
}

impl Seen {
    /// True if `key` was offered before; remembers it otherwise.
    fn twice(&mut self, key: u64) -> bool {
        if self.keys[..self.len].contains(&key) {
            return true;
        }
        self.keys[self.next] = key;
        self.next = (self.next + 1) % SEEN;
        self.len = (self.len + 1).min(SEEN);
        false
    }
}

/// One ring per kind, so that a long list of one kind cannot push out another.
const SEEN_AF_HEAD: usize = 0;
const SEEN_AF_PAIR: usize = 1;
const SEEN_EON: usize = 2;
const SEEN_EON_AF: usize = 3;
const SEEN_EON_MAP: usize = 4;
const SEEN_ODA: usize = 5;
const SEEN_RT_TAG: usize = 6;
const SEEN_KINDS: usize = 7;

/// A fixed-capacity list.
#[derive(Debug, Clone, Copy)]
struct List<T: Copy + PartialEq, const N: usize> {
    items: [T; N],
    len: usize,
}

impl<T: Copy + PartialEq + Default, const N: usize> Default for List<T, N> {
    fn default() -> Self {
        Self {
            items: [T::default(); N],
            len: 0,
        }
    }
}

impl<T: Copy + PartialEq, const N: usize> List<T, N> {
    fn as_slice(&self) -> &[T] {
        &self.items[..self.len]
    }

    /// Adds `item` if it is new and there is room; true if it was added.
    fn insert(&mut self, item: T) -> bool {
        if self.as_slice().contains(&item) || self.len == N {
            return false;
        }
        self.items[self.len] = item;
        self.len += 1;
        true
    }
}

/// Raw AF codes: the header code and the pairs that followed it.
#[derive(Debug, Clone, Copy, Default)]
struct RawAfList {
    head: u8,
    pairs: List<(u8, u8), AF_PAIRS>,
}

#[derive(Debug, Clone, Copy, Default)]
struct RawEon {
    pi: u16,
    ps: [Slot<[u8; 2]>; 4],
    pty: Slot<u8>,
    tp: Slot<bool>,
    ta: Slot<bool>,
    pin: Slot<u16>,
    linkage: Slot<u16>,
    /// kHz.
    af: List<u32, EON_AF>,
    mapped: List<(u8, u8, bool), EON_MAPPED>,
}

/// RadioText Plus tag as transmitted: content type, start and length marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct RawTag {
    content: u8,
    start: u8,
    len: u8,
}

/// Decoder state of the extended groups of one station.
#[derive(Debug, Clone)]
pub(super) struct Extras {
    di: Di,
    ecc: Slot<u8>,
    language: Slot<u8>,
    pin: Slot<u16>,
    ptyn: [Slot<[u8; 4]>; 2],
    ptyn_ab: Slot<bool>,
    clock: Option<Clock>,
    clock_pending: Option<Clock>,
    /// The AF list the next pairs belong to.
    af_current: Option<usize>,
    af: [RawAfList; AF_LISTS],
    af_len: usize,
    eon: [RawEon; EON_MAX],
    eon_len: usize,
    /// RT+ item toggle and item running bits.
    rt_item: Slot<(bool, bool)>,
    /// Confirmed RT+ tags of the current text, one per content type.
    rt_tags: List<RawTag, RT_PLUS_TAGS>,
    oda: List<(u8, u16), ODA_MAX>,
    groups: [u32; 32],
    seen: Box<[Seen; SEEN_KINDS]>,
    revision: u64,
}

impl Extras {
    pub(super) fn new(revision: u64) -> Self {
        Self {
            di: Di::default(),
            ecc: Slot::default(),
            language: Slot::default(),
            pin: Slot::default(),
            ptyn: [Slot::default(); 2],
            ptyn_ab: Slot::default(),
            clock: None,
            clock_pending: None,
            af_current: None,
            af: [RawAfList::default(); AF_LISTS],
            af_len: 0,
            eon: [RawEon::default(); EON_MAX],
            eon_len: 0,
            rt_item: Slot::default(),
            rt_tags: List::default(),
            oda: List::default(),
            groups: [0; 32],
            seen: Box::default(),
            revision,
        }
    }

    /// Increases whenever anything but the group statistics changes.
    pub(super) fn revision(&self) -> u64 {
        self.revision
    }

    fn changed(&mut self, yes: bool) {
        if yes {
            self.revision += 1;
        }
    }

    /// Counts a group by its error-free block B.
    pub(super) fn count_group(&mut self, b: u16) {
        let n = &mut self.groups[usize::from(b >> 11)];
        *n = n.saturating_add(1);
    }

    /// The RadioText changed: tags point into the old message.
    pub(super) fn text_replaced(&mut self) {
        let had = !self.rt_tags.as_slice().is_empty();
        self.clear_tags();
        self.changed(had);
    }

    /// Forgets the tags, also those received once: after a change each needs two receptions.
    fn clear_tags(&mut self) {
        self.rt_tags = List::default();
        self.seen[SEEN_RT_TAG] = Seen::default();
    }

    fn twice(&mut self, kind: usize, key: u64) -> bool {
        self.seen[kind].twice(key)
    }

    /// Handles one group. `b` is block B, `c` and `d` the other blocks with their correction
    /// flags, `clean_b` whether block B arrived without correction.
    pub(super) fn group(
        &mut self,
        b: u16,
        clean_b: bool,
        c: Option<(u16, bool)>,
        d: Option<(u16, bool)>,
    ) {
        let code = (b >> 11) as u8;
        let c_ok = c.map(|(v, fixed)| (v, clean_b && !fixed));
        let d_ok = d.map(|(v, fixed)| (v, clean_b && !fixed));
        if self.rt_plus_group(code) {
            if let (Some((c, cc)), Some((d, cd))) = (c_ok, d_ok) {
                self.rt_tags(b, c, d, cc && cd);
            }
            return;
        }
        match code {
            // 0A: AF pair in block C; DI in block B.
            0 => {
                if clean_b {
                    self.decoder_bit(b);
                }
                if let Some((c, _)) = c_ok {
                    self.af_pair((c >> 8) as u8, (c & 0xFF) as u8);
                }
            }
            1 => {
                if clean_b {
                    self.decoder_bit(b);
                }
            }
            // 1A: slow labelling codes in block C, PIN in block D.
            2 => {
                if let Some((c, clean)) = c_ok {
                    let changed = match (c >> 12) & 7 {
                        0 => self.ecc.offer((c & 0xFF) as u8, clean),
                        3 => self.language.offer((c & 0xFF) as u8, clean),
                        _ => false,
                    };
                    self.changed(changed);
                }
                self.pin_block(d_ok);
            }
            3 => self.pin_block(d_ok),
            // 3A: open data application registration.
            6 => {
                let carrier = (b & 0x1F) as u8;
                if let Some((aid, _)) = d_ok
                    && aid != 0
                    && carrier != ODA_FAULT
                    && self.twice(SEEN_ODA, u64::from(carrier) << 16 | u64::from(aid))
                {
                    let added = self.oda.insert((carrier, aid));
                    self.changed(added);
                }
            }
            // 4A: clock time and date.
            8 => {
                if let (Some((c, cc)), Some((d, cd))) = (c_ok, d_ok) {
                    self.clock_time(b, c, d, cc && cd);
                }
            }
            // 10A: programme type name.
            20 => self.ptyn_segment(b, clean_b, c_ok, d_ok),
            // 14A / 14B: enhanced other networks.
            28 => {
                if let (Some((c, cc)), Some((pi, _))) = (c_ok, d_ok) {
                    self.eon_a(b, clean_b, c, cc, pi);
                }
            }
            29 => {
                if let Some((pi, _)) = d_ok
                    && let Some(n) = self.network(pi)
                {
                    let tp = self.eon[n].tp.offer(b & 0x0010 != 0, clean_b);
                    let ta = self.eon[n].ta.offer(b & 0x0008 != 0, clean_b);
                    self.changed(tp || ta);
                }
            }
            // 15B: DI repeated (TA and M/S are taken by the group decoder).
            31 if clean_b => self.decoder_bit(b),
            _ => {}
        }
    }

    fn rt_plus_group(&self, code: u8) -> bool {
        // Only version A groups carry the two information blocks of the tags, and the groups
        // with a fixed meaning cannot be reused for an application.
        code & 1 == 0
            && !matches!(code, 0 | 2 | 4 | 6 | 8 | 20 | 28 | 30)
            && self.oda.as_slice().contains(&(code, AID_RT_PLUS))
    }

    /// DI: one of four flags per group, selected by the segment address.
    fn decoder_bit(&mut self, b: u16) {
        let bit = Some(b & 0x0004 != 0);
        let flag = match b & 3 {
            0 => &mut self.di.dynamic_pty,
            1 => &mut self.di.compressed,
            2 => &mut self.di.artificial_head,
            _ => &mut self.di.stereo,
        };
        let changed = *flag != bit;
        *flag = bit;
        self.changed(changed);
    }

    fn pin_block(&mut self, d: Option<(u16, bool)>) {
        if let Some((d, clean)) = d
            && pin_valid_or_cleared(d)
        {
            let changed = self.pin.offer(d, clean);
            self.changed(changed);
        }
    }

    /// One AF pair of block C of group 0A.
    fn af_pair(&mut self, x: u8, y: u8) {
        if (224..=249).contains(&x) {
            // Header: number of frequencies and the first (method B: the tuned) frequency.
            if !is_vhf(y) {
                self.af_current = None;
                return;
            }
            self.af_current = self.af[..self.af_len].iter().position(|l| l.head == y);
            if self.af_current.is_none()
                && self.twice(SEEN_AF_HEAD, u64::from(y))
                && self.af_len < AF_LISTS
            {
                self.af[self.af_len] = RawAfList {
                    head: y,
                    ..RawAfList::default()
                };
                self.af_current = Some(self.af_len);
                self.af_len += 1;
                self.revision += 1;
            }
            return;
        }
        if !(is_vhf(x) || is_vhf(y) || x == 250) {
            return;
        }
        // A method B pair names its transmitter itself, so it finds its list even when the
        // header before it was lost.
        let own = self.af_current.filter(|&i| {
            let head = self.af[i].head;
            head == x || head == y
        });
        let Some(i) = own
            .or_else(|| {
                self.af[..self.af_len]
                    .iter()
                    .position(|l| l.head == x || l.head == y)
            })
            .or(self.af_current)
        else {
            return;
        };
        let head = self.af[i].head;
        let key = u64::from(head) << 16 | u64::from(x) << 8 | u64::from(y);
        if self.twice(SEEN_AF_PAIR, key) {
            let added = self.af[i].pairs.insert((x, y));
            self.changed(added);
        }
    }

    fn clock_time(&mut self, b: u16, c: u16, d: u16, clean: bool) {
        let mjd = i64::from(b & 3) << 15 | i64::from(c >> 1);
        let hour = i64::from((c & 1) << 4 | d >> 12);
        let minute = i64::from((d >> 6) & 0x3F);
        let half_hours = (d & 0x1F) as i16;
        if mjd <= MJD_UNIX_EPOCH || hour > 23 || minute > 59 || half_hours > 28 {
            return;
        }
        let sign = if d & 0x20 != 0 { -1 } else { 1 };
        let now = Clock {
            unix_s: ((mjd - MJD_UNIX_EPOCH) * 1440 + hour * 60 + minute) * 60,
            offset_min: sign * half_hours * 30,
        };
        // The next minute marker follows the previous one by a few minutes at most.
        let follows = |prev: Clock| {
            now.offset_min == prev.offset_min && (0..=600).contains(&(now.unix_s - prev.unix_s))
        };
        let accept = match self.clock {
            None => clean || self.clock_pending.is_some_and(follows),
            Some(shown) => (clean && follows(shown)) || self.clock_pending.is_some_and(follows),
        };
        if accept {
            let changed = self.clock != Some(now);
            self.clock = Some(now);
            self.clock_pending = None;
            self.changed(changed);
        } else {
            self.clock_pending = Some(now);
        }
    }

    fn ptyn_segment(
        &mut self,
        b: u16,
        clean_b: bool,
        c: Option<(u16, bool)>,
        d: Option<(u16, bool)>,
    ) {
        let (Some((c, cc)), Some((d, cd))) = (c, d) else {
            return;
        };
        let ab = b & 0x0010 != 0;
        if self.ptyn_ab.offer(ab, clean_b) {
            self.ptyn = [Slot::default(); 2];
            self.revision += 1;
        }
        if self.ptyn_ab.value != Some(ab) {
            return;
        }
        let [c0, c1] = c.to_be_bytes();
        let [d0, d1] = d.to_be_bytes();
        let changed = self.ptyn[usize::from(b & 1)].offer([c0, c1, d0, d1], cc && cd);
        self.changed(changed);
    }

    /// Index of the other network `pi`, created at its second reception.
    fn network(&mut self, pi: u16) -> Option<usize> {
        if let Some(n) = self.eon[..self.eon_len].iter().position(|e| e.pi == pi) {
            return Some(n);
        }
        if !self.twice(SEEN_EON, u64::from(pi)) || self.eon_len == EON_MAX {
            return None;
        }
        self.eon[self.eon_len] = RawEon {
            pi,
            ..RawEon::default()
        };
        self.eon_len += 1;
        self.revision += 1;
        Some(self.eon_len - 1)
    }

    fn eon_a(&mut self, b: u16, clean_b: bool, c: u16, clean_c: bool, pi: u16) {
        let Some(n) = self.network(pi) else {
            return;
        };
        let variant = (b & 0x0F) as u8;
        let [hi, lo] = c.to_be_bytes();
        let key = u64::from(pi) << 24 | u64::from(variant) << 16 | u64::from(c);
        let mut changed = self.eon[n].tp.offer(b & 0x0010 != 0, clean_b);
        match variant {
            0..=3 => {
                changed |= self.eon[n].ps[usize::from(variant)].offer([hi, lo], clean_c);
            }
            4 => {
                // Code 250 announces that the second code is an LF / MF frequency.
                let found = if hi == 250 {
                    [lf_mf_khz(lo), None]
                } else {
                    [hi, lo].map(|code| is_vhf(code).then(|| vhf_khz(code)))
                };
                if found.iter().any(Option::is_some) && self.twice(SEEN_EON_AF, key) {
                    for khz in found.into_iter().flatten() {
                        changed |= self.eon[n].af.insert(khz);
                    }
                }
            }
            5..=9 => {
                let am = variant == 9;
                if is_vhf(hi)
                    && (if am {
                        lf_mf_khz(lo).is_some()
                    } else {
                        is_vhf(lo)
                    })
                    && self.twice(SEEN_EON_MAP, key)
                {
                    changed |= self.eon[n].mapped.insert((hi, lo, am));
                }
            }
            12 => changed |= self.eon[n].linkage.offer(c, clean_c),
            13 => {
                changed |= self.eon[n].pty.offer((c >> 11) as u8, clean_c);
                changed |= self.eon[n].ta.offer(c & 1 != 0, clean_c);
            }
            14 if pin_valid_or_cleared(c) => changed |= self.eon[n].pin.offer(c, clean_c),
            _ => {}
        }
        self.changed(changed);
    }

    fn rt_tags(&mut self, b: u16, c: u16, d: u16, clean: bool) {
        let toggle = b & 0x0010 != 0;
        let first = RawTag {
            content: (((b & 0x07) << 3) | (c >> 13)) as u8,
            start: ((c >> 7) & 0x3F) as u8,
            len: ((c >> 1) & 0x3F) as u8,
        };
        let second = RawTag {
            content: (((c & 0x01) << 5) | (d >> 11)) as u8,
            start: ((d >> 5) & 0x3F) as u8,
            len: (d & 0x1F) as u8,
        };
        let running = b & 0x0008 != 0;
        let previous = self.rt_item.value.map(|(t, _)| t);
        let mut changed = self.rt_item.offer((toggle, running), clean);
        if self.rt_item.value.map(|(t, _)| t) != Some(toggle) {
            // A new item: the old tags are gone even before it is confirmed.
            if clean && previous.is_some() {
                self.rt_item = Slot::default();
                self.rt_item.offer((toggle, running), clean);
                self.clear_tags();
                changed = true;
            } else {
                self.changed(changed);
                return;
            }
        } else if previous.is_some_and(|t| t != toggle) {
            self.clear_tags();
        }
        for tag in [first, second] {
            // Content type 0 is the dummy tag.
            if tag.content == 0 {
                continue;
            }
            let key = u64::from(toggle) << 24
                | u64::from(tag.content) << 16
                | u64::from(tag.start) << 8
                | u64::from(tag.len);
            if self.twice(SEEN_RT_TAG, key) {
                changed |= self.upsert_tag(tag);
            }
        }
        self.changed(changed);
    }

    fn upsert_tag(&mut self, tag: RawTag) -> bool {
        let same = self
            .rt_tags
            .as_slice()
            .iter()
            .position(|t| t.content == tag.content);
        match same {
            Some(i) if self.rt_tags.items[i] == tag => false,
            Some(i) => {
                self.rt_tags.items[i] = tag;
                true
            }
            None => self.rt_tags.insert(tag),
        }
    }

    /// The readable form. `rt` holds the RadioText characters received so far.
    pub(super) fn details(&self, rt: &[Option<u8>], blocks: BlockStats) -> RdsDetails {
        let text = |codes: &[u8]| {
            let s: String = codes.iter().map(|&c| rds_char(c)).collect();
            let s = s.trim_end().to_owned();
            (!s.is_empty()).then_some(s)
        };
        let ptyn = match (self.ptyn[0].value, self.ptyn[1].value) {
            (Some(a), Some(b)) => text(&[a, b].concat()),
            _ => None,
        };
        let eon = self.eon[..self.eon_len]
            .iter()
            .map(|e| {
                let ps =
                    e.ps.iter()
                        .map(|s| s.value)
                        .collect::<Option<Vec<_>>>()
                        .and_then(|pairs| text(&pairs.concat()));
                OtherNetwork {
                    pi: e.pi,
                    ps,
                    pty: e.pty.value,
                    tp: e.tp.value,
                    ta: e.ta.value,
                    pin: e.pin.value.and_then(pin_of),
                    linkage: e.linkage.value,
                    af_khz: e.af.as_slice().to_vec(),
                    mapped_khz: e
                        .mapped
                        .as_slice()
                        .iter()
                        .filter_map(|&(tuned, other, am)| {
                            let other = if am {
                                lf_mf_khz(other)?
                            } else {
                                vhf_khz(other)
                            };
                            Some((vhf_khz(tuned), other))
                        })
                        .collect(),
                }
            })
            .collect();
        let tags: Vec<RtPlusTag> = self
            .rt_tags
            .as_slice()
            .iter()
            .filter_map(|t| {
                let from = usize::from(t.start);
                let chars = rt.get(from..=from + usize::from(t.len))?;
                let codes = chars.iter().copied().collect::<Option<Vec<u8>>>()?;
                Some(RtPlusTag {
                    content: t.content,
                    text: text(&codes)?,
                })
            })
            .collect();
        let rt_plus = self
            .rt_item
            .value
            .filter(|_| !tags.is_empty())
            .map(|(_, running)| RtPlus { running, tags });
        RdsDetails {
            di: self.di,
            ecc: self.ecc.value.filter(|&e| e != 0),
            language: self.language.value.filter(|&l| l != 0),
            pin: self.pin.value.and_then(pin_of),
            ptyn,
            clock: self.clock,
            af: self.af[..self.af_len].iter().filter_map(af_list).collect(),
            eon,
            rt_plus,
            oda: self.oda.as_slice().to_vec(),
            groups: (0u8..32).zip(self.groups).filter(|&(_, n)| n > 0).collect(),
            blocks,
        }
    }
}

fn pin_of(v: u16) -> Option<Pin> {
    let pin = Pin {
        day: (v >> 11) as u8,
        hour: ((v >> 6) & 0x1F) as u8,
        minute: (v & 0x3F) as u8,
    };
    (pin.day != 0 && pin.hour < 24 && pin.minute < 60).then_some(pin)
}

/// Day 0 announces that there is no programme item number.
fn pin_valid_or_cleared(v: u16) -> bool {
    pin_of(v).is_some() || v >> 11 == 0
}

/// AF codes 1 to 204 are the VHF channels 87.6 to 107.9 MHz.
fn is_vhf(code: u8) -> bool {
    (1..=204).contains(&code)
}

fn vhf_khz(code: u8) -> u32 {
    87_500 + u32::from(code) * 100
}

/// The LF / MF codes that follow the code 250 (ITU region 1 channels).
fn lf_mf_khz(code: u8) -> Option<u32> {
    match code {
        1..=15 => Some(153 + (u32::from(code) - 1) * 9),
        16..=135 => Some(531 + (u32::from(code) - 16) * 9),
        _ => None,
    }
}

/// Decides between method A and B and turns the codes into frequencies.
fn af_list(raw: &RawAfList) -> Option<AfList> {
    let pairs = raw.pairs.as_slice();
    let head = raw.head;
    let with_head = pairs
        .iter()
        .filter(|&&(x, y)| x == head || y == head)
        .count();
    let method_b = with_head * 2 > pairs.len();
    let mut entries: Vec<Af> = Vec::new();
    let mut add = |khz: u32, regional: bool| {
        if !entries.iter().any(|e| e.khz == khz) {
            entries.push(Af { khz, regional });
        }
    };
    if method_b {
        for &(x, y) in pairs {
            // Ascending order: same programme, descending: regional variant.
            let other = if x == head {
                y
            } else if y == head {
                x
            } else {
                continue;
            };
            if is_vhf(other) && other != head {
                add(vhf_khz(other), x > y);
            }
        }
    } else {
        add(vhf_khz(head), false);
        for &(x, y) in pairs {
            if x == 250 {
                if let Some(khz) = lf_mf_khz(y) {
                    add(khz, false);
                }
                continue;
            }
            for code in [x, y] {
                if is_vhf(code) {
                    add(vhf_khz(code), false);
                }
            }
        }
    }
    (!entries.is_empty()).then(|| AfList {
        tuned_khz: Some(vhf_khz(head)),
        method_b,
        entries,
    })
}

#[cfg(test)]
mod tests;
