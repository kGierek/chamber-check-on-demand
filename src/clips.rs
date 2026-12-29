//! Clip dictionaries in the game's memory: where a loaded one is, and what it holds. Only
//! reading; every pointer goes through `Memory` and every loop has a bound.
//!
//! Sources: VISE (MIT) for the table of streaming modules, their header and the hashes in a
//! dictionary and a clip; Vice Lens (MIT) for the layout of dictionaries, clips and motions.

use std::collections::{BTreeMap, HashSet};

use crate::mem::{Memory, pointer, u32_in, u64_in};

/// The game's hash of a name: Jenkins one-at-a-time over the lowercase bytes.
pub const fn joaat(text: &str) -> u32 {
    let (b, mut h, mut i) = (text.as_bytes(), 0u32, 0);
    while i < b.len() {
        h = h.wrapping_add(b[i].to_ascii_lowercase() as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
        i += 1;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

// ---- The store of clip dictionaries ----

/// The table of streaming modules (255 pointers by file type), and the type of clip
/// dictionaries (`.zcd`).
const MODULES: u64 = 0x764_AA10;
const CLIPS_TYPE: u32 = 0x43;
const HEADER: usize = 0x100;
/// What a dictionary has as its first value; only noted, not required.
const DICT_VTABLE: u64 = 0x631_FB60;
const MAX_CAPACITY: u32 = 2_000_000;
const MAX_POOL: u64 = 64 << 20;

/// The header of the module that keeps the clip dictionaries.
#[derive(Clone, Debug)]
pub struct Store {
    pub at: u64,
    pub pool_id: u32,
    pub capacity: u32,
    pub used: u32,
    pub stride: u32,
    raw: Vec<u8>,
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.chunks(8).map(|c| c.iter().map(|b| format!("{b:02x}")).collect::<String>()).collect::<Vec<_>>().join(" ")
}

/// Finds the module and checks its header, as VISE's `parse_streaming_module_header` does.
pub fn store(m: &impl Memory, base: u64) -> Result<Store, String> {
    let at = m.u64(base + MODULES + u64::from(CLIPS_TYPE) * 8).ok_or("the module table cannot be read")?;
    if !pointer(at) {
        return Err(format!("no module of type {CLIPS_TYPE:#x} in the table ({at:#x})"));
    }
    let raw = m.bytes(at, HEADER);
    let get = |o| u32_in(&raw, o).unwrap_or(0);
    let s = Store { at, pool_id: get(0x0C), capacity: get(0x10), used: get(0x48), stride: get(0x40), raw: raw.clone() };
    let fits = get(0x30) == CLIPS_TYPE
        && s.capacity == get(0x44)
        && (1..=MAX_CAPACITY).contains(&s.capacity)
        && s.used <= s.capacity
        && (8..=4096).contains(&s.stride)
        && u64::from(s.capacity) * u64::from(s.stride) <= MAX_POOL
        && raw.get(0x70..0x74) == Some(b"zcd\0");
    if fits { Ok(s) } else { Err(format!("the module at {at:#x} is not as expected: {}", hex(&raw))) }
}

impl Store {
    pub fn header(&self) -> String {
        hex(&self.raw)
    }

    /// Where the pool of slots can be: the header's pointers. Which one it is, is not
    /// documented, so each is tried and only a dictionary with the right hash is accepted.
    fn pools(&self) -> Vec<(usize, u64)> {
        let mut seen = HashSet::new();
        (0x34..=self.raw.len().saturating_sub(8))
            .step_by(4)
            .filter_map(|o| Some((o, u64_in(&self.raw, o)?)))
            .filter(|&(_, p)| pointer(p) && p != self.at && seen.insert(p))
            .collect()
    }

    /// Looks through the pool for the loaded dictionaries with these name hashes. Also which
    /// way led there, for the log.
    pub fn find(&self, m: &impl Memory, want: &[u32]) -> (BTreeMap<u32, u64>, String) {
        let mut best = (BTreeMap::new(), String::new());
        let mut tried = Vec::new();
        for by_name in [false, true] {
            for (offset, pool) in self.pools() {
                let (found, seen) = self.scan(m, pool, want, by_name);
                tried.push(format!("+{offset:#x}{}: {seen} possible", if by_name { " by name" } else { "" }));
                if found.len() > best.0.len() {
                    best = (found, format!("pool at header +{offset:#x}, matched by {}", if by_name { "name" } else { "hash" }));
                }
                if best.0.len() == want.len() {
                    return best;
                }
            }
            if !best.0.is_empty() {
                return best;
            }
        }
        best.1 = format!("no pool held it ({})", tried.join("; "));
        best
    }

    fn scan(&self, m: &impl Memory, pool: u64, want: &[u32], by_name: bool) -> (BTreeMap<u32, u64>, usize) {
        let stride = self.stride as usize;
        let (mut found, mut seen) = (BTreeMap::new(), 0);
        let per_read = (0x1_0000 / stride).max(1);
        let mut slot = 0;
        while slot < self.capacity as usize && found.len() < want.len() {
            let n = per_read.min(self.capacity as usize - slot);
            let part = m.bytes(pool + (slot * stride) as u64, n * stride);
            for one in part.chunks_exact(stride) {
                // The first value of a slot is the pointer to the resource, null when not loaded.
                let Some(dict) = u64_in(one, 0).filter(|&p| pointer(p)) else { continue };
                let Some(head) = m.exact::<0x70>(dict) else { continue };
                seen += 1;
                let hash = if by_name {
                    u64_in(&head, 0x38).and_then(|p| text(m, p)).map_or(0, |n| joaat(stem(&n)))
                } else {
                    u32_in(&head, DICT_HASH as usize).unwrap_or(0)
                };
                if want.contains(&hash) && !found.contains_key(&hash) && read(m, dict).is_ok() {
                    found.insert(hash, dict);
                }
            }
            if part.len() < n * stride {
                break;
            }
            slot += n;
        }
        (found, seen)
    }
}

// ---- A dictionary ----

const DICT_NAME: u64 = 0x38;
/// The length of the name (`u16`, then the same plus one). Vice Lens takes it for the number of
/// buckets and so reads past them into the map of animations, whose keys have no dictionary.
const DICT_NAME_LENGTH: u64 = 0x40;
const DICT_MAP: u64 = 0x48;
/// The number of buckets (`u32`), as VISE reads and writes it.
const DICT_BUCKETS: u64 = 0x50;
const DICT_HASH: u64 = 0x68;
const CLIP_TYPE: u64 = 0x20;
const CLIP_NAME: u64 = 0x28;
const CLIP_HASH: u64 = 0x58;
const CLIP_PARTS: u64 = 0x68;
const CLIP_LENGTH: u64 = 0x78;
const MOTION_NAME: u64 = 0x30;
const MOTION_CLIPS: u64 = 0x60;
const MAX_BUCKETS: u32 = 4096;
const MAX_NODES: usize = 4096;
const MAX_REFS: u16 = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Body,
    /// The face of a clip beside it.
    Face,
    /// For the first person view.
    FirstPerson,
    /// Named after a weapon model, a prop or an attachment: for an object, not for a person.
    Object,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    /// As the game has it, and without path and extension.
    pub name: String,
    pub short: String,
    /// What the natives take: the low half of the dictionary's key, and the dictionary.
    pub hash: u32,
    pub dict: u32,
    /// The high half of the key and the hash in the clip itself, to compare.
    pub key_dict: u32,
    pub own_hash: u32,
    pub length: f32,
    pub kind: Kind,
    /// The packed animations that it plays.
    pub parts: Vec<String>,
}

impl Clip {
    /// Which form of the name the hash is made of, for the log.
    pub fn hashed(&self) -> &'static str {
        if self.hash == joaat(&self.short) {
            "short name"
        } else if self.hash == joaat(stem(&self.name)) {
            "path"
        } else {
            "neither name"
        }
    }
}

/// Clips of other dictionaries that the game plays together.
#[derive(Clone, Debug, PartialEq)]
pub struct Motion {
    pub name: String,
    /// The hash of the clip and that of its dictionary.
    pub clips: Vec<(u32, u32)>,
}

#[derive(Clone, Debug, Default)]
pub struct Dict {
    pub name: String,
    pub hash: u32,
    pub vtable: u64,
    pub buckets: u32,
    pub clips: Vec<Clip>,
    pub motions: Vec<Motion>,
    /// Entries that are neither: key and name.
    pub other: Vec<(u64, String)>,
    /// A chain that was left early: broken pointer, cycle or too many entries.
    pub broken: usize,
}

impl Dict {
    pub fn known_vtable(&self, base: u64) -> bool {
        self.vtable == base + DICT_VTABLE
    }
}

/// A printable string of the game; `None` for an empty one or for anything else.
fn text(m: &impl Memory, at: u64) -> Option<String> {
    let raw = m.bytes(at, 256);
    let end = raw.iter().position(|&b| b == 0).filter(|&n| n > 0)?;
    raw[..end].iter().all(|b| (0x20..0x7F).contains(b)).then(|| String::from_utf8_lossy(&raw[..end]).into_owned())
}

/// Without `pack:/` and the extension: what the game makes hashes of.
pub fn stem(name: &str) -> &str {
    let name = name.strip_prefix("pack:/").unwrap_or(name);
    [".clip", ".motion", ".anim", ".zcd"].iter().find_map(|e| name.strip_suffix(e)).unwrap_or(name)
}

fn kind(short: &str) -> Kind {
    let s = short.to_ascii_lowercase();
    if s.ends_with("_face") || s.ends_with("_facial") || s.starts_with("face_") || s == "face" {
        Kind::Face
    } else if s.starts_with("w_") || s.starts_with("prop_") || s.ends_with("_attachmenthelper") {
        Kind::Object
    } else if s.ends_with("_fp") {
        Kind::FirstPerson
    } else {
        Kind::Body
    }
}

/// Reads the dictionary at `at`; why not when it is none.
pub fn read(m: &impl Memory, at: u64) -> Result<Dict, &'static str> {
    if !pointer(at) {
        return Err("no pointer");
    }
    let vtable = m.u64(at).ok_or("it cannot be read")?;
    let name = m.u64(at + DICT_NAME).and_then(|p| text(m, p)).ok_or("it has no name")?;
    let hash = m.u32(at + DICT_HASH).ok_or("it cannot be read")?;
    let map = m.u64(at + DICT_MAP).filter(|&p| pointer(p)).ok_or("it has no buckets")?;
    let plausible = |n: &u32| (1..=MAX_BUCKETS).contains(n);
    let first = m.u32(at + DICT_BUCKETS).filter(plausible);
    let second = m.u16(at + DICT_NAME_LENGTH).map(u32::from).filter(plausible);
    if first.or(second).is_none() {
        return Err("its bucket count is not plausible");
    }
    let empty = Dict { name, hash, vtable, ..Dict::default() };
    // The other count only where the first leads to nothing.
    let mut last = Err("its buckets cannot be read");
    for count in [first, second].into_iter().flatten() {
        let table = m.bytes(map, count as usize * 8);
        if table.len() < 8 {
            continue;
        }
        let d = walk(m, &table, Dict { buckets: count, ..empty.clone() });
        if !d.clips.is_empty() || !d.motions.is_empty() {
            return Ok(d);
        }
        last = last.or(Ok(d));
    }
    last
}

fn walk(m: &impl Memory, table: &[u8], mut d: Dict) -> Dict {
    let owner = if d.hash != 0 { d.hash } else { joaat(stem(&d.name)) };
    let mut seen = HashSet::new();
    for bucket in 0..table.len() / 8 {
        let mut node = u64_in(table, bucket * 8).unwrap_or(0);
        while node != 0 {
            let entry = Some(node).filter(|&p| pointer(p) && seen.len() < MAX_NODES && seen.insert(p)).and_then(|p| m.exact::<24>(p));
            let Some(entry) = entry else {
                d.broken += 1;
                break;
            };
            let get = |o| u64_in(&entry, o).unwrap_or(0);
            let (key, value) = (get(0), get(8));
            node = get(16);
            if !pointer(value) {
                d.broken += usize::from(value != 0);
            } else if let Some(motion) = motion(m, value) {
                d.motions.push(motion);
            } else if let Some(clip) = clip(m, value, key, owner).filter(|_| key != 0) {
                d.clips.push(clip);
            } else {
                let name = m.u64(value + MOTION_NAME).and_then(|p| text(m, p)).unwrap_or_default();
                d.other.push((key, name));
            }
        }
    }
    d.clips.sort_by(|a, b| (&a.short, a.hash).cmp(&(&b.short, b.hash)));
    let mut seen = HashSet::new();
    d.clips.retain(|c| seen.insert(c.hash));
    d.motions.sort_by(|a, b| a.name.cmp(&b.name));
    d
}

/// The clip at `at`: of type 2, a list of animations, the only one there is.
fn clip(m: &impl Memory, at: u64, key: u64, dict: u32) -> Option<Clip> {
    if m.u32(at + CLIP_TYPE)? != 2 {
        return None;
    }
    let name = m.u64(at + CLIP_NAME).and_then(|p| text(m, p))?;
    let short = stem(&name).rsplit('/').next().unwrap_or(&name).to_owned();
    let length = f32::from_bits(m.u32(at + CLIP_LENGTH)?);
    let length = if (0.0..3600.0).contains(&length) { length } else { 0.0 };
    Some(Clip {
        kind: kind(&short),
        short,
        hash: key as u32,
        dict,
        key_dict: (key >> 32) as u32,
        own_hash: m.u32(at + CLIP_HASH).unwrap_or(0),
        length,
        parts: parts(m, at).unwrap_or_default(),
        name,
    })
}

/// The names of the animations of a clip; an entry without one is left out.
fn parts(m: &impl Memory, clip: u64) -> Option<Vec<String>> {
    let list = m.u64(clip + CLIP_PARTS).filter(|&p| pointer(p))?;
    let first = m.u64(list).filter(|&p| pointer(p))?;
    let count = m.u16(list + 8)?.min(16);
    let one = |k: u16| {
        let animation = m.u64(first + u64::from(k) * 0x38).filter(|&p| pointer(p))?;
        text(m, m.u64(animation + 0x30)?).map(|n| stem(&n).to_owned())
    };
    Some((0..count).filter_map(one).collect())
}

fn motion(m: &impl Memory, at: u64) -> Option<Motion> {
    let name = m.u64(at + MOTION_NAME).and_then(|p| text(m, p)).filter(|n| n.ends_with(".motion"))?;
    let refs = m.u64(at + MOTION_CLIPS).filter(|&p| pointer(p));
    let count = m.u16(at + MOTION_CLIPS + 8).unwrap_or(0).min(MAX_REFS);
    let raw = refs.map(|p| m.bytes(p, usize::from(count) * 16)).unwrap_or_default();
    let clips = raw.chunks_exact(16).filter_map(|r| Some((u32_in(r, 8)?, u32_in(r, 12)?))).filter(|&(c, d)| c != 0 && d != 0).collect();
    Some(Motion { name, clips })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[derive(Default)]
    pub struct Blocks(pub BTreeMap<u64, Vec<u8>>);
    impl Memory for Blocks {
        fn copy(&self, at: u64, to: &mut [u8]) -> usize {
            let Some((start, b)) = self.0.range(..=at).next_back() else { return 0 };
            let b = b.get((at - start) as usize..).unwrap_or(&[]);
            let n = b.len().min(to.len());
            to[..n].copy_from_slice(&b[..n]);
            n
        }
    }
    impl Blocks {
        pub fn put(&mut self, at: u64, bytes: &[u8]) {
            let (&start, b) = self.0.range_mut(..=at).next_back().unwrap();
            let o = (at - start) as usize;
            b[o..o + bytes.len()].copy_from_slice(bytes);
        }
        pub fn p(&mut self, at: u64, value: u64) {
            self.put(at, &value.to_le_bytes());
        }
        pub fn new_at(&mut self, at: u64, len: usize) -> u64 {
            self.0.insert(at, vec![0; len]);
            at
        }
        fn name(&mut self, at: u64, text: &str) -> u64 {
            self.0.insert(at, [text.as_bytes(), &[0u8; 1]].concat());
            at
        }
        /// A dictionary with that many buckets; each entry: bucket, key, object.
        pub fn dict(&mut self, at: u64, name: &str, buckets: u16, entries: &[(u64, u64, u64)]) {
            self.new_at(at, 0xB0);
            let n = self.name(at + 0x1000, name);
            let map = self.new_at(at + 0x2000, usize::from(buckets) * 8);
            self.p(at + 0x38, n);
            self.put(at + 0x40, &(name.len() as u16).to_le_bytes());
            self.put(at + 0x50, &u32::from(buckets).to_le_bytes());
            self.p(at + 0x48, map);
            self.put(at + 0x68, &joaat(name).to_le_bytes());
            for (i, &(bucket, key, object)) in entries.iter().enumerate() {
                let node = self.new_at(at + 0x3000 + i as u64 * 0x20, 24);
                let head = self.u64(map + bucket * 8).unwrap();
                self.p(node, key);
                self.p(node + 8, object);
                self.p(node + 16, head);
                self.p(map + bucket * 8, node);
            }
        }
        pub fn clip(&mut self, at: u64, name: &str) -> u64 {
            self.new_at(at, 0x80);
            let n = self.name(at + 0x80, name);
            self.put(at + 0x20, &2u32.to_le_bytes());
            self.p(at + 0x28, n);
            self.put(at + 0x78, &1.5f32.to_le_bytes());
            at
        }
        pub fn motion(&mut self, at: u64, name: &str, refs: &[(u32, u32)]) -> u64 {
            self.new_at(at, 0x90);
            let n = self.name(at + 0x100, name);
            let raw: Vec<u8> = refs.iter().flat_map(|r| [&[0u8; 8][..], &r.0.to_le_bytes(), &r.1.to_le_bytes()].concat()).collect();
            self.0.insert(at + 0x200, raw);
            self.p(at + 0x30, n);
            self.p(at + 0x60, at + 0x200);
            self.put(at + 0x68, &(refs.len() as u16).to_le_bytes());
            at
        }
        /// The module table and a store with these dictionaries in its slots.
        pub fn store(&mut self, base: u64, dicts: &[u64]) {
            let (module, pool) = (0x9000_0000, 0xA000_0000);
            self.new_at(base + MODULES, 255 * 8);
            self.p(base + MODULES + 0x43 * 8, module);
            self.new_at(module, HEADER);
            for (o, v) in [(0x10, 8u32), (0x30, 0x43), (0x40, 0x18), (0x44, 8), (0x48, dicts.len() as u32)] {
                self.put(module + o, &v.to_le_bytes());
            }
            self.p(module + 0x34, module + 0x80);
            self.p(module + 0x38 + 0x20, pool);
            self.put(module + 0x70, b"zcd\0");
            self.new_at(pool, 8 * 0x18);
            for (i, &d) in dicts.iter().enumerate() {
                self.p(pool + (i as u64 + 2) * 0x18, d);
            }
        }
    }

    pub fn key(dict: &str, clip: &str) -> u64 {
        u64::from(joaat(dict)) << 32 | u64::from(joaat(clip))
    }

    #[test]
    fn hashes() {
        // The two tags of the feet, from Vice Lens's documents.
        assert_eq!((joaat("leftfoot"), joaat("RIGHTFOOT")), (0x6D1B_DCF4, 0x954B_6425));
        assert_eq!((joaat(""), joaat("a")), (0, 0xCA2E_9442));
        assert_eq!(stem("pack:/jog_run_stop.motion"), "jog_run_stop");
    }

    #[test]
    fn a_dictionary_of_clips() {
        let mut m = Blocks::default();
        let a = m.clip(0x2000_0000, "pack:/some@path/rack_b.clip");
        let b = m.clip(0x2100_0000, "pack:/rack_a.clip");
        let f = m.clip(0x2200_0000, "pack:/rack_a_face.clip");
        let w = m.clip(0x2300_0000, "pack:/w_ar_x.clip");
        let entries = [(0, key("d", "rack_b"), a), (0, key("d", "rack_a"), b), (1, 0, a), (2, key("d", "rack_a_face"), f), (0, key("d", "w_ar_x"), w), (2, key("d", "rack_a"), b)];
        m.dict(0x1000_0000, "d", 3, &entries);
        let d = read(&m, 0x1000_0000).unwrap();
        let shorts: Vec<_> = d.clips.iter().map(|c| (c.short.as_str(), c.kind)).collect();
        assert_eq!(shorts, [("rack_a", Kind::Body), ("rack_a_face", Kind::Face), ("rack_b", Kind::Body), ("w_ar_x", Kind::Object)]);
        assert_eq!((d.clips[0].hash, d.clips[0].dict, d.clips[0].length, d.clips[0].hashed()), (joaat("rack_a"), joaat("d"), 1.5, "short name"));
        assert_eq!((d.other.len(), d.broken, d.motions.len()), (1, 0, 0));
    }

    #[test]
    fn a_dictionary_of_motions() {
        let mut m = Blocks::default();
        let x = m.motion(0x2000_0000, "pack:/rack.motion", &[(5, 6), (7, 8), (0, 0)]);
        m.dict(0x1000_0000, "d", 1, &[(0, 9, x)]);
        let d = read(&m, 0x1000_0000).unwrap();
        assert_eq!(d.motions, [Motion { name: "pack:/rack.motion".into(), clips: vec![(5, 6), (7, 8)] }]);
        assert!(d.clips.is_empty() && d.buckets == 1);
        // Without the count where it belongs: by the other number.
        m.put(0x1000_0050, &[0; 4]);
        assert_eq!(read(&m, 0x1000_0000).unwrap().motions.len(), 1);
    }

    #[test]
    fn broken_dictionaries() {
        let mut m = Blocks::default();
        assert!(read(&m, 0x1000_0000).is_err() && read(&m, 0).is_err());
        let a = m.clip(0x2000_0000, "pack:/a.clip");
        m.dict(0x1000_0000, "d", 2, &[(0, key("d", "a"), a), (1, key("d", "b"), 0x6666_0000), (1, key("d", "c"), 0x33)]);
        // The first chain ends in itself.
        m.p(0x1000_3000 + 16, 0x1000_3000);
        let d = read(&m, 0x1000_0000).unwrap();
        assert_eq!((d.clips.len(), d.broken), (1, 2));
        // A next pointer to nowhere, then no buckets at all.
        m.p(0x1000_3000 + 16, 0x7777_0000);
        assert_eq!(read(&m, 0x1000_0000).unwrap().clips.len(), 1);
        m.p(0x1000_0048, 0x7777_0000);
        assert!(read(&m, 0x1000_0000).is_err());
    }

    #[test]
    fn the_store() {
        let (mut m, base) = (Blocks::default(), 0x1_4000_0000);
        assert!(store(&m, base).is_err());
        let a = m.clip(0x2000_0000, "pack:/a.clip");
        m.dict(0x1000_0000, "one", 1, &[(0, key("one", "a"), a)]);
        m.dict(0x1100_0000, "two", 1, &[(0, key("two", "a"), a)]);
        m.store(base, &[0x1000_0000, 0x1100_0000]);
        let s = store(&m, base).unwrap();
        let (found, how) = s.find(&m, &[joaat("two")]);
        assert_eq!(found.get(&joaat("two")), Some(&0x1100_0000));
        assert!(how.contains("+0x58"), "{how}");
        // The hash is not where it is expected: found by the name.
        m.put(0x1100_0068, &[0; 4]);
        assert_eq!(s.find(&m, &[joaat("two")]).0.len(), 1);
        assert!(s.find(&m, &[joaat("three")]).0.is_empty());
        m.put(0x9000_0070, b"zdr\0");
        assert!(store(&m, base).is_err());
    }
}
