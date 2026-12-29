//! Playing the chamber check: loads the dictionary for the weapon and the stance, lists its
//! clips, plays one on the upper body and watches whether it runs. Nothing is written to the
//! game's memory; everything goes through natives.
//!
//! The natives and `ScriptedAnimParams`: VISE (MIT), docs/re-deep/ped-flags-anims-tasks.

use std::collections::{BTreeMap, VecDeque};

use crate::clips::{self, Clip, Kind, joaat};
use crate::mem::Memory;

pub type Ped = [u64; 2];

const REQUEST_ANIM_DICT: u64 = 0xCDE0_6B4B_579D_5D52;
const HAS_ANIM_DICT_LOADED: u64 = 0xFF64_BF35_D800_9017;
const REMOVE_ANIM_DICT: u64 = 0xAC5C_C2B9_B89C_EBAF;
const DOES_ANIM_DICT_EXIST: u64 = 0xF280_EAF2_AC80_BB34;
const PLAY_ENTITY_SCRIPTED_ANIM: u64 = 0xB818_030E_885E_113A;
const IS_ENTITY_PLAYING_ANIM: u64 = 0x593B_6EB7_211B_62A3;
const GET_ENTITY_ANIM_CURRENT_TIME: u64 = 0x61D7_758C_9D8A_DFC7;
const STOP_ANIM_TASK: u64 = 0x2BF1_5FF5_6800_C95E;
const STOP_ENTITY_ANIM: u64 = 0x7921_6EA6_879A_6E26;
const STOP_ANIM_PLAYBACK: u64 = 0x2DC7_3A2E_11F7_366D;

const GET_CURRENT_PED_WEAPON_ENTITY_INDEX: u64 = 0x650F_4A03_C4C6_F56C;
const DOES_ENTITY_EXIST: u64 = 0xD1F0_E988_2BD4_2914;

/// Milliseconds.
const LOAD_TIMEOUT: u64 = 3000;
const START_TIMEOUT: u64 = 500;
const STOP_CHECK: u64 = 250;
const KEEP_LOADED: u64 = 20_000;
/// How long a clip may run beyond its length before it is stopped.
const OVERTIME: u64 = 2000;
const MAX_REF_DICTS: usize = 24;
const MAX_LOOKUPS: u8 = 3;

/// Bits of `secondary_flags` (the game's eTaskAnimationAiFlags): the secondary slot, and the
/// task that moves the character is not suppressed, also not while the clip blends.
const SECONDARY: u64 = 1;
const KEEP_LOCO: u64 = 1 << 4 | 1 << 19;
/// A bit of `ik_flags` (eIkControlFlags): the clip only takes the upper body, so the legs keep
/// walking.
const IK_UPPER_BODY: u64 = 1 << 15;
/// The same where the tags in the clip say so.
const IK_UPPER_BODY_TAGS: u64 = 1 << 16;
/// Name of a bone filter.
const HEAD_AND_ARMS: &str = "BONEMASK_HEAD_NECK_AND_ARMS";

/// Seconds.
const BLEND_IN: f32 = 0.15;
const BLEND_OUT: f32 = 0.2;
/// The stopping natives take a rate, one over seconds; negative as in VISE's player.
const STOP_RATE: f32 = -8.0;

/// The clip for pistols unless another is chosen.
const PISTOL_CLIP: &str = "rack_03";

/// Names to try where the dictionary cannot be read. Guesses: nothing documents them.
const GUESSES: [&str; 16] = [
    "racking", "rack", "racking_a", "racking_01", "rack_a", "rack_01", "racking_rh", "racking_lh", "racking_stand", "racking_crouch",
    "idle", "loco", "chamber_check", "press_check", "stand", "walk",
];

macro_rules! note {
    ($($a:tt)*) => {{
        #[cfg(windows)]
        crate::say!($($a)*);
        #[cfg(not(windows))]
        let _ = format!($($a)*);
    }};
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Family {
    Carbine,
    Assault,
    Pistol,
    Pump,
}

impl Family {
    pub fn label(self) -> &'static str {
        match self {
            Family::Carbine => "carbine",
            Family::Assault => "assault rifle",
            Family::Pistol => "pistol",
            Family::Pump => "pump shotgun",
        }
    }
    fn part(self) -> &'static str {
        match self {
            Family::Carbine => "autorifle@carbine_01",
            Family::Assault => "autorifle@assault_01",
            Family::Pistol => "pistol@polymer_01",
            Family::Pump => "shotgun@pumpaction_01",
        }
    }
}

/// Which part of the body the clip takes; the rest walks. It differs by weapon, as the clips do
/// not fit a fast walk equally well.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Layer {
    #[default]
    UpperBody,
    ByTags,
    HeadAndArms,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Stance {
    pub crouch: bool,
    pub left: bool,
}

pub fn dict_name(family: Family, stance: Stance) -> String {
    let (pose, hand) = (if stance.crouch { "crouch" } else { "stand" }, if stance.left { "lh" } else { "rh" });
    format!("gameplay@combat@weapon@{}@racking@loco@{pose}@{hand}", family.part())
}

/// The dictionary's name if it is one of those above, else its hash.
fn name_of(hash: u32) -> String {
    let all = [Family::Carbine, Family::Assault, Family::Pistol, Family::Pump];
    let stances = [(false, false), (false, true), (true, false), (true, true)];
    all.iter()
        .flat_map(|&f| stances.map(|(crouch, left)| dict_name(f, Stance { crouch, left })))
        .find(|n| joaat(n) == hash)
        .unwrap_or_else(|| format!("{hash:#010x}"))
}

#[derive(Clone, Debug, PartialEq)]
pub enum Told {
    Loading,
    /// The native was called.
    Started { dict: String, clip: String, number: usize, of: usize },
    /// The game says that the clip plays.
    Running { clip: String },
    NotRunning { clip: String },
    Ended { clip: String },
    Failed(String),
}

/// `ScriptedAnimParams`, 0x90 bytes. The fields without a name here stay zero.
#[repr(C, align(16))]
#[derive(Clone, Debug, Default)]
pub struct Params {
    header: u64,
    pub dict: u32,
    pub clip: u32,
    start_phase: f32,
    rate: f32,
    weight: f32,
    filter: u32,
    blend_in: f32,
    blend_out: f32,
    duration_ms: i32,
    sync: [u32; 3],
    pub anim_flags: u64,
    pub secondary_flags: u64,
    pub ik_flags: u64,
    /// Negative: `blend_in` counts.
    blend_in_override: f32,
    aux: u32,
    position: [f32; 4],
    rotation: [f32; 4],
    face_clip: u32,
    aux_hash: [u32; 3],
    use_clip_set: u8,
    rest: [u8; 7],
}

const _: () = {
    use std::mem::{align_of, offset_of, size_of};
    assert!(size_of::<Params>() == 0x90 && align_of::<Params>() == 16);
    assert!(offset_of!(Params, dict) == 0x08 && offset_of!(Params, clip) == 0x0C);
    assert!(offset_of!(Params, start_phase) == 0x10 && offset_of!(Params, rate) == 0x14 && offset_of!(Params, weight) == 0x18);
    assert!(offset_of!(Params, filter) == 0x1C && offset_of!(Params, blend_in) == 0x20 && offset_of!(Params, blend_out) == 0x24);
    assert!(offset_of!(Params, duration_ms) == 0x28 && offset_of!(Params, sync) == 0x2C && offset_of!(Params, anim_flags) == 0x38);
    assert!(offset_of!(Params, secondary_flags) == 0x40 && offset_of!(Params, ik_flags) == 0x48);
    assert!(offset_of!(Params, blend_in_override) == 0x50 && offset_of!(Params, position) == 0x58 && offset_of!(Params, rotation) == 0x68);
    assert!(offset_of!(Params, face_clip) == 0x78 && offset_of!(Params, use_clip_set) == 0x88);
};

impl Params {
    pub fn new(dict: u32, clip: u32) -> Params {
        Params {
            dict,
            clip,
            rate: 1.0,
            weight: 1.0,
            blend_in: BLEND_IN,
            blend_out: BLEND_OUT,
            duration_ms: -1,
            secondary_flags: SECONDARY | KEEP_LOCO,
            ik_flags: IK_UPPER_BODY,
            blend_in_override: -1.0,
            ..Params::default()
        }
    }
    /// For an object: the whole of it, with no task beside the clip.
    pub fn object(dict: u32, clip: u32) -> Params {
        Params { secondary_flags: 0, ik_flags: 0, ..Params::new(dict, clip) }
    }
}

/// What the player needs from the game; made up in the tests.
pub trait Natives {
    fn call(&self, hash: u64, cells: &[u64]) -> [u64; 2];
    /// Milliseconds from any start.
    fn now(&self) -> u64;
    /// The dictionary's address by the store's own functions, or why not.
    fn ask_store(&self, _base: u64, _store: &clips::Store, _dict: u32) -> Result<u64, String> {
        Err("not available".into())
    }
    fn flag(&self, hash: u64, cells: &[u64]) -> bool {
        self.call(hash, cells)[0] & 0xFF != 0
    }
}

/// The clips to choose from for a dictionary, and which one was last.
struct Catalog {
    clips: Vec<Clip>,
    /// The next one, from 0.
    next: usize,
    /// The clips for the weapon object, played beside that of the character.
    objects: Vec<Clip>,
    /// The names are guesses: the dictionary could not be read.
    guessed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    /// The dictionary itself, to be read.
    Dict,
    /// Those that its motions take their clips from.
    Refs,
    /// The one of the clip that was chosen.
    Clip,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Idle,
    Load { step: Step, since: u64 },
    Starting { since: u64 },
    Playing { since: u64 },
    /// Told to stop; whether it did is looked at once.
    Stopping { since: u64 },
}

/// The clip that is to be played or plays.
#[derive(Clone, Debug)]
struct Current {
    dict: u32,
    clip: u32,
    dict_name: String,
    label: String,
    length: f32,
    number: usize,
    of: usize,
    time: f32,
    moved: bool,
    /// The clip of the weapon object (hash and name), and the object while it plays there.
    object: Option<(u32, String)>,
    weapon: Option<Ped>,
    /// The object was seen playing its clip.
    weapon_ran: bool,
}

pub struct Player<M> {
    /// For the next clip that starts.
    pub layer: Layer,
    base: u64,
    memory: M,
    phase: Phase,
    requested: Vec<u32>,
    catalogs: BTreeMap<u32, Catalog>,
    lookups: BTreeMap<u32, u8>,
    /// The dictionary by the weapon and its name; what its motions refer to.
    main: (u32, String),
    refs: Vec<(u32, u32)>,
    only: Option<String>,
    current: Option<Current>,
    /// Kept so that it outlives the call.
    params: Box<Params>,
    object_params: Box<Params>,
    told: VecDeque<Told>,
    used: u64,
}

impl<M: Memory> Player<M> {
    pub fn with(base: u64, memory: M) -> Self {
        Player {
            layer: Layer::default(),
            base,
            memory,
            phase: Phase::Idle,
            requested: Vec::new(),
            catalogs: BTreeMap::new(),
            lookups: BTreeMap::new(),
            main: (0, String::new()),
            refs: Vec::new(),
            only: None,
            current: None,
            params: Box::default(),
            object_params: Box::default(),
            told: VecDeque::new(),
            used: 0,
        }
    }

    /// Loading, starting or playing.
    pub fn busy(&self) -> bool {
        !matches!(self.phase, Phase::Idle | Phase::Stopping { .. })
    }

    /// The next clip for this weapon, or the one named `only`; an empty name is the first
    /// clip. While it loads, a repeated request for the same dictionary changes nothing.
    pub fn play(&mut self, api: &impl Natives, ped: Ped, family: Family, stance: Stance, only: Option<&str>) {
        let Some(name) = self.choose(api, family, stance) else {
            self.fail(format!("no racking dictionary for {}", family.label()));
            return;
        };
        let hash = joaat(&name);
        if matches!(self.phase, Phase::Load { .. }) && self.main.0 == hash {
            return;
        }
        if matches!(self.phase, Phase::Starting { .. } | Phase::Playing { .. }) {
            self.stop_natives(api, ped);
            note!("replaced by the next clip");
        }
        self.current = None;
        self.main = (hash, name);
        self.only = only.map(|o| o.trim().to_owned());
        self.used = api.now();
        // A dictionary that could not be read gets a few more looks: it may be in place later.
        if self.catalogs.get(&hash).is_some_and(|c| c.guessed) && self.lookups.get(&hash).is_none_or(|&n| n < MAX_LOOKUPS) {
            self.catalogs.remove(&hash);
        }
        if self.catalogs.contains_key(&hash) {
            self.select(api);
        } else {
            self.request(api, hash);
            self.phase = Phase::Load { step: Step::Dict, since: api.now() };
        }
        // Without a frame's delay where everything is loaded.
        self.advance(api, ped);
        if matches!(self.phase, Phase::Load { .. }) {
            self.told.push_back(Told::Loading);
        }
    }

    pub fn frame(&mut self, api: &impl Natives, ped: Option<Ped>) -> Vec<Told> {
        match ped {
            Some(ped) => self.advance(api, ped),
            None if self.phase != Phase::Idle => {
                note!("the player's character is gone: the animation is given up");
                self.idle(api);
            }
            None => {}
        }
        if self.phase == Phase::Idle && !self.requested.is_empty() && api.now().saturating_sub(self.used) > KEEP_LOADED {
            self.release(api);
        }
        self.told.drain(..).collect()
    }

    pub fn stop(&mut self, api: &impl Natives, ped: Option<Ped>) {
        match self.phase {
            Phase::Load { .. } => {
                note!("loading given up: stopped by the mod");
                self.idle(api);
            }
            Phase::Starting { since } | Phase::Playing { since } => {
                let label = self.current.as_ref().map(|c| c.label.clone()).unwrap_or_default();
                note!("{label}: stopped by the mod after {} ms", api.now().saturating_sub(since));
                match ped {
                    Some(ped) => {
                        self.stop_natives(api, ped);
                        self.phase = Phase::Stopping { since: api.now() };
                    }
                    None => self.idle(api),
                }
                self.told.push_back(Told::Ended { clip: label });
            }
            Phase::Idle | Phase::Stopping { .. } => {}
        }
    }

    /// Lets go of every dictionary. Before the mod is unloaded: after `stop`.
    pub fn release(&mut self, api: &impl Natives) {
        for hash in self.requested.drain(..) {
            api.call(REMOVE_ANIM_DICT, &[u64::from(hash)]);
            note!("dictionary {} released", name_of(hash));
        }
    }

    fn idle(&mut self, api: &impl Natives) {
        self.phase = Phase::Idle;
        self.current = None;
        self.used = api.now();
    }

    fn fail(&mut self, why: String) {
        note!("failed: {why}");
        self.phase = Phase::Idle;
        self.current = None;
        self.told.push_back(Told::Failed(why));
    }

    fn request(&mut self, api: &impl Natives, hash: u32) {
        if !self.requested.contains(&hash) {
            self.requested.push(hash);
        }
        // Again each time: the game may have let go of it in between.
        api.call(REQUEST_ANIM_DICT, &[u64::from(hash)]);
    }

    /// The dictionary for the stance, else for the other hand, else for standing.
    fn choose(&self, api: &impl Natives, family: Family, stance: Stance) -> Option<String> {
        let wanted = dict_name(family, stance);
        let order = [stance, Stance { left: false, ..stance }, Stance { crouch: false, ..stance }, Stance::default()];
        let name = order.iter().map(|&s| dict_name(family, s)).find(|n| api.flag(DOES_ANIM_DICT_EXIST, &[u64::from(joaat(n))]))?;
        if name != wanted {
            note!("dictionary {wanted} does not exist, {name} instead");
        }
        Some(name)
    }

    fn advance(&mut self, api: &impl Natives, ped: Ped) {
        // Loading can go through several steps in a frame; no step comes twice.
        for _ in 0..4 {
            let Phase::Load { step, since } = self.phase else { break };
            if !self.load(api, ped, step, since) {
                break;
            }
        }
        match self.phase {
            Phase::Starting { since } => self.starting(api, ped, since),
            Phase::Playing { since } => self.playing(api, ped, since),
            Phase::Stopping { since } if api.now().saturating_sub(since) >= STOP_CHECK => {
                if self.current.as_ref().is_some_and(|c| playing(api, ped, c)) {
                    note!("the clip still plays after it was stopped: the secondary slot is stopped");
                    api.call(STOP_ANIM_PLAYBACK, &[ped[0], ped[1], 0, 1]);
                }
                self.idle(api);
            }
            _ => {}
        }
    }

    /// Whether this step of loading is over, so that the next can be looked at.
    fn load(&mut self, api: &impl Natives, ped: Ped, step: Step, since: u64) -> bool {
        let loaded = |hash: u32| api.flag(HAS_ANIM_DICT_LOADED, &[u64::from(hash)]);
        let late = api.now().saturating_sub(since) >= LOAD_TIMEOUT;
        match step {
            Step::Dict => {
                if !loaded(self.main.0) {
                    if late {
                        self.fail(format!("{} did not load within {LOAD_TIMEOUT} ms", self.main.1));
                    }
                    return false;
                }
                note!("dictionary {} ({:#010x}) loaded after {} ms", self.main.1, self.main.0, api.now().saturating_sub(since));
                self.read_main(api);
            }
            Step::Refs => {
                let dicts = ref_dicts(&self.refs);
                if !late && !dicts.iter().all(|&d| !self.requested.contains(&d) || loaded(d)) {
                    return false;
                }
                self.read_refs(api, &dicts);
            }
            Step::Clip => {
                let Some(dict) = self.current.as_ref().map(|c| c.dict) else {
                    self.fail("no clip was chosen".into());
                    return false;
                };
                if !loaded(dict) {
                    if late {
                        self.fail(format!("{} did not load within {LOAD_TIMEOUT} ms", name_of(dict)));
                    }
                    return false;
                }
                self.start(api, ped);
            }
        }
        true
    }

    /// The addresses of loaded dictionaries: by reading the store, else by its functions.
    fn locate(&self, api: &impl Natives, want: &[u32]) -> BTreeMap<u32, u64> {
        let store = match clips::store(&self.memory, self.base) {
            Ok(store) => store,
            Err(why) => {
                note!("clip store: {why}");
                return BTreeMap::new();
            }
        };
        let (mut found, how) = store.find(&self.memory, want);
        note!("clip store at {:#x}, {} of {} slots used, {} bytes each; read: {} of {} found, {how}", store.at, store.used, store.capacity, store.stride, found.len(), want.len());
        for &hash in want {
            if found.contains_key(&hash) {
                continue;
            }
            match api.ask_store(self.base, &store, hash) {
                Ok(at) => match clips::read(&self.memory, at) {
                    Ok(d) if d.hash == hash || joaat(clips::stem(&d.name)) == hash => {
                        note!("{}: at {at:#x} by the store's functions", name_of(hash));
                        found.insert(hash, at);
                    }
                    Ok(d) => note!("{}: the store's functions gave another one, {} ({:#010x})", name_of(hash), d.name, d.hash),
                    Err(why) => note!("{}: the store's functions gave {at:#x}: {why}", name_of(hash)),
                },
                Err(why) => note!("{}: not by the store's functions: {why}", name_of(hash)),
            }
        }
        if found.is_empty() {
            note!("header of the clip store: {}", store.header());
        }
        found
    }

    fn read_main(&mut self, api: &impl Natives) {
        let hash = self.main.0;
        let read = self.locate(api, &[hash]).get(&hash).map(|&at| (at, clips::read(&self.memory, at)));
        let Some((at, Ok(d))) = read else {
            *self.lookups.entry(hash).or_insert(0) += 1;
            note!("{} cannot be read: its clips are not known, guessed names are tried", self.main.1);
            self.guess();
            self.select(api);
            return;
        };
        note!(
            "{} at {at:#x}: {} clips, {} motions, {} other entries, {} buckets, {} broken chains, {} vtable",
            d.name, d.clips.len(), d.motions.len(), d.other.len(), d.buckets, d.broken, if d.known_vtable(self.base) { "known" } else { "other" }
        );
        for c in &d.clips {
            list(c);
        }
        for (key, name) in &d.other {
            note!("  other entry, key {key:#x}: {}", if name.is_empty() { "no name" } else { name });
        }
        self.refs.clear();
        for m in &d.motions {
            note!("  motion {}: {} clips", m.name, m.clips.len());
            for &(clip, dict) in &m.clips {
                note!("    clip {clip:#010x} in {}", name_of(dict));
            }
            self.refs.extend(m.clips.iter().filter(|r| !d.clips.iter().any(|c| (c.hash, hash) == **r)));
        }
        self.refs.sort_unstable();
        self.refs.dedup();
        // The natives go by the hash that the dictionary was requested with.
        let own: Vec<Clip> = d.clips.into_iter().map(|c| Clip { dict: hash, ..c }).collect();
        self.catalogs.insert(hash, Catalog { clips: own, next: 0, objects: Vec::new(), guessed: false });
        if self.refs.is_empty() {
            self.finish(api);
            return;
        }
        for dict in ref_dicts(&self.refs) {
            if api.flag(DOES_ANIM_DICT_EXIST, &[u64::from(dict)]) {
                self.request(api, dict);
            } else {
                note!("  dictionary {} of a motion does not exist", name_of(dict));
            }
        }
        self.phase = Phase::Load { step: Step::Refs, since: api.now() };
    }

    /// The clips that the motions name, from the dictionaries that have them.
    fn read_refs(&mut self, api: &impl Natives, dicts: &[u32]) {
        let ready: Vec<u32> = dicts.iter().copied().filter(|&d| self.requested.contains(&d) && api.flag(HAS_ANIM_DICT_LOADED, &[u64::from(d)])).collect();
        note!("{} of {} dictionaries of the motions loaded", ready.len(), dicts.len());
        let at = if ready.is_empty() { BTreeMap::new() } else { self.locate(api, &ready) };
        let mut more = Vec::new();
        for &hash in &ready {
            let read = at.get(&hash).and_then(|&a| clips::read(&self.memory, a).ok());
            let title = read.as_ref().map_or_else(|| name_of(hash), |d| d.name.clone());
            note!("  dictionary {title} ({hash:#010x})");
            for &(clip, _) in self.refs.iter().filter(|r| r.1 == hash) {
                // One that cannot be read can still be played by its hash.
                let known = read.as_ref().and_then(|d| d.clips.iter().find(|c| c.hash == clip)).cloned();
                more.push(Clip { dict: hash, ..known.unwrap_or_else(|| unnamed(format!("{clip:#010x}"), clip)) });
                list(more.last().expect("just added"));
            }
        }
        if let Some(c) = self.catalogs.get_mut(&self.main.0) {
            c.clips.extend(more);
        }
        self.finish(api);
    }

    /// Leaves the clips that are played in turn; the others only if there is nothing else.
    fn finish(&mut self, api: &impl Natives) {
        if let Some(c) = self.catalogs.get_mut(&self.main.0) {
            c.objects = c.clips.iter().filter(|c| c.kind == Kind::Object).cloned().collect();
            if c.clips.iter().any(|c| c.kind == Kind::Body) {
                c.clips.retain(|c| c.kind == Kind::Body);
            }
            if c.clips.is_empty() {
                self.catalogs.remove(&self.main.0);
                self.fail(format!("{} holds no clips", self.main.1));
                return;
            }
            note!("{}: {} clips to play in turn", self.main.1, c.clips.len());
        }
        self.select(api);
    }

    fn guess(&mut self) {
        let clips = GUESSES.iter().map(|g| Clip { dict: self.main.0, ..unnamed((*g).to_owned(), joaat(g)) }).collect();
        // Another look at the dictionary does not begin the guesses anew.
        let next = self.lookups.get(&self.main.0).map_or(0, |&n| usize::from(n).saturating_sub(1));
        self.catalogs.insert(self.main.0, Catalog { clips, next, objects: Vec::new(), guessed: true });
    }

    fn pistol(&self) -> bool {
        self.main.1.contains("@pistol@")
    }

    /// Chooses the clip and asks for its dictionary.
    fn select(&mut self, api: &impl Natives) {
        let pistol = self.pistol();
        let main = self.main.0;
        let Some(catalog) = self.catalogs.get_mut(&main).filter(|c| !c.clips.is_empty()) else {
            self.fail(format!("{} holds no clips", self.main.1));
            return;
        };
        let of = catalog.clips.len();
        let (clip, number) = match &self.only {
            Some(only) if only.is_empty() => (catalog.clips[0].clone(), 1),
            Some(only) => {
                let hash = only.strip_prefix("0x").and_then(|h| u32::from_str_radix(h, 16).ok()).unwrap_or_else(|| joaat(only));
                let same = |c: &Clip| c.hash == hash || c.short.eq_ignore_ascii_case(only) || clips::stem(&c.name).eq_ignore_ascii_case(only);
                match catalog.clips.iter().position(same) {
                    Some(i) => (catalog.clips[i].clone(), i + 1),
                    None if catalog.guessed => (Clip { dict: main, ..unnamed(only.clone(), hash) }, 1),
                    None => {
                        let why = format!("no clip {only} in {}", self.main.1);
                        self.fail(why);
                        return;
                    }
                }
            }
            // On the move the other clip for pistols holds the body too still.
            None if let Some(i) = catalog.clips.iter().position(|c| pistol && c.short == PISTOL_CLIP) => (catalog.clips[i].clone(), i + 1),
            None => {
                let i = catalog.next % of;
                catalog.next = (i + 1) % of;
                (catalog.clips[i].clone(), i + 1)
            }
        };
        let label = if catalog.guessed { format!("{} (guess)", clip.short) } else { clip.short.clone() };
        let dict_name = if clip.dict == main { self.main.1.clone() } else { name_of(clip.dict) };
        let beside = format!("w_{}", clip.short);
        let object = catalog.objects.iter().find(|o| o.dict == clip.dict && o.short.eq_ignore_ascii_case(&beside)).map(|o| (o.hash, o.short.clone()));
        self.current = Some(Current { dict: clip.dict, clip: clip.hash, dict_name, label, length: clip.length, number, of, time: 0.0, moved: false, object, weapon: None, weapon_ran: false });
        self.request(api, clip.dict);
        self.phase = Phase::Load { step: Step::Clip, since: api.now() };
    }

    fn start(&mut self, api: &impl Natives, ped: Ped) {
        let Some(c) = &self.current else { return };
        *self.params = Params::new(c.dict, c.clip);
        match self.layer {
            Layer::UpperBody => {}
            Layer::ByTags => self.params.ik_flags = IK_UPPER_BODY_TAGS,
            Layer::HeadAndArms => {
                self.params.ik_flags = 0;
                self.params.filter = joaat(HEAD_AND_ARMS);
            }
        }
        let p = &*self.params;
        note!("play {} ({:#010x}), {} of {}, from {} ({:#010x}), {:.2} s, flags {:#x}/{:#x}/{:#x}, filter {:#x}", c.label, c.clip, c.number, c.of, c.dict_name, c.dict, c.length, p.anim_flags, p.secondary_flags, p.ik_flags, p.filter);
        api.call(PLAY_ENTITY_SCRIPTED_ANIM, &[ped[0], ped[1], std::ptr::from_ref(p) as u64]);
        self.start_object(api, ped);
        let Some(c) = &self.current else { return };
        self.told.push_back(Told::Started { dict: c.dict_name.clone(), clip: c.label.clone(), number: c.number, of: c.of });
        self.phase = Phase::Starting { since: api.now() };
    }

    /// The moving parts of the weapon have a clip of their own, on the weapon object.
    fn start_object(&mut self, api: &impl Natives, ped: Ped) {
        let Some(c) = &mut self.current else { return };
        let Some((clip, name)) = &c.object else {
            note!("no clip for the weapon beside {}", c.label);
            return;
        };
        // Attach point 0: the right hand.
        let weapon = api.call(GET_CURRENT_PED_WEAPON_ENTITY_INDEX, &[ped[0], ped[1], 0]);
        if weapon == [0; 2] || !api.flag(DOES_ENTITY_EXIST, &weapon) {
            note!("{name}: the weapon object is not known ({:#x}, {:#x})", weapon[0], weapon[1]);
            return;
        }
        *self.object_params = Params::object(c.dict, *clip);
        let p = &*self.object_params;
        note!("play {name} ({clip:#010x}) on the weapon object ({:#x}, {:#x})", weapon[0], weapon[1]);
        api.call(PLAY_ENTITY_SCRIPTED_ANIM, &[weapon[0], weapon[1], std::ptr::from_ref(p) as u64]);
        c.weapon = Some(weapon);
    }

    fn starting(&mut self, api: &impl Natives, ped: Ped, since: u64) {
        let Some(c) = &mut self.current else { return };
        let after = api.now().saturating_sub(since);
        if playing(api, ped, c) {
            c.time = time(api, ped, c);
            note!("{}: runs after {after} ms, at {:.3} of its length", c.label, c.time);
            self.told.push_back(Told::Running { clip: c.label.clone() });
            self.phase = Phase::Playing { since };
        } else if after >= START_TIMEOUT {
            note!("{}: did not start within {after} ms", c.label);
            self.told.push_back(Told::NotRunning { clip: c.label.clone() });
            // It could still be waiting to start.
            self.stop_natives(api, ped);
            self.phase = Phase::Stopping { since: api.now() };
        }
    }

    fn playing(&mut self, api: &impl Natives, ped: Ped, since: u64) {
        let Some(c) = &mut self.current else { return };
        let after = api.now().saturating_sub(since);
        if playing(api, ped, c) {
            let now = time(api, ped, c);
            if let (Some(weapon), Some((clip, name)), false) = (c.weapon, &c.object, c.weapon_ran)
                && api.flag(IS_ENTITY_PLAYING_ANIM, &[weapon[0], weapon[1], u64::from(c.dict), u64::from(*clip), 1])
            {
                note!("{name}: runs on the weapon object after {after} ms");
                c.weapon_ran = true;
            }
            if now > c.time && !c.moved {
                c.moved = true;
                note!("{}: its time goes on ({:.3} to {now:.3} after {after} ms)", c.label, c.time);
            }
            c.time = now;
            let limit = if c.length > 0.0 { (c.length * 1000.0) as u64 + OVERTIME } else { 10_000 };
            if after > limit {
                note!("{}: still plays after {after} ms, at {now:.3}", c.label);
                self.stop(api, Some(ped));
            }
            return;
        }
        if let (Some((_, name)), Some(_), false) = (&c.object, c.weapon, c.weapon_ran) {
            note!("{name}: was not seen running on the weapon object");
        }
        let how = if c.time >= 0.8 { "to its end" } else { "cut short by the game" };
        note!("{}: ended after {after} ms, last seen at {:.3}: {how}{}", c.label, c.time, if c.moved { "" } else { "; its time never went on" });
        self.told.push_back(Told::Ended { clip: c.label.clone() });
        self.idle(api);
    }

    /// Only this clip: whatever else the character does is left alone.
    fn stop_natives(&self, api: &impl Natives, ped: Ped) {
        let Some(c) = &self.current else { return };
        let cells = [ped[0], ped[1], u64::from(c.dict), u64::from(c.clip), u64::from(STOP_RATE.to_bits())];
        api.call(STOP_ANIM_TASK, &cells);
        api.call(STOP_ENTITY_ANIM, &cells);
        if let (Some(weapon), Some((clip, _))) = (c.weapon, &c.object)
            && api.flag(DOES_ENTITY_EXIST, &weapon)
        {
            api.call(STOP_ENTITY_ANIM, &[weapon[0], weapon[1], u64::from(c.dict), u64::from(*clip), u64::from(STOP_RATE.to_bits())]);
        }
    }
}

fn playing(api: &impl Natives, ped: Ped, c: &Current) -> bool {
    api.flag(IS_ENTITY_PLAYING_ANIM, &[ped[0], ped[1], u64::from(c.dict), u64::from(c.clip), 1])
}

fn time(api: &impl Natives, ped: Ped, c: &Current) -> f32 {
    f32::from_bits(api.call(GET_ENTITY_ANIM_CURRENT_TIME, &[ped[0], ped[1], u64::from(c.dict), u64::from(c.clip)])[0] as u32)
}

fn unnamed(short: String, hash: u32) -> Clip {
    Clip { name: short.clone(), short, hash, dict: 0, key_dict: 0, own_hash: 0, length: 0.0, kind: Kind::Body, parts: Vec::new() }
}

fn ref_dicts(refs: &[(u32, u32)]) -> Vec<u32> {
    let mut all: Vec<u32> = refs.iter().map(|r| r.1).collect();
    all.sort_unstable();
    all.dedup();
    all.truncate(MAX_REF_DICTS);
    all
}

/// A clip in the log. The animations in it tell whether it also moves the weapon.
fn list(c: &Clip) {
    let kind = match c.kind {
        Kind::Body => "",
        Kind::Face => ", face: not played",
        Kind::FirstPerson => ", first person: not played",
        Kind::Object => ", for the weapon object",
    };
    let own = if c.own_hash == c.hash { String::new() } else { format!(", in the clip {:#010x}", c.own_hash) };
    let of = if c.key_dict == c.dict { String::new() } else { format!(", dictionary in the key {:#010x}", c.key_dict) };
    note!("  clip {} [{}], {:#010x} of its {}{own}{of}, {:.2} s{kind}; plays {}", c.short, c.name, c.hash, c.hashed(), c.length, if c.parts.is_empty() { "unnamed animations".into() } else { c.parts.join(", ") });
}

#[cfg(windows)]
pub type Anim = Player<crate::mem::Live>;

#[cfg(windows)]
impl Player<crate::mem::Live> {
    pub fn new(base: u64) -> Self {
        Player::with(base, crate::mem::Live)
    }
}

/// Milliseconds in which the game ran; `Script::frame` moves it on. It stands still while the
/// game is paused, as the animations do.
#[cfg(windows)]
pub static CLOCK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(windows)]
impl Natives for crate::vh::Api {
    fn call(&self, hash: u64, cells: &[u64]) -> [u64; 2] {
        crate::vh::Api::call(self, hash, cells)
    }
    fn now(&self) -> u64 {
        CLOCK.load(std::sync::atomic::Ordering::Relaxed)
    }
    /// The two functions as VISE calls them: the module's own search by hash (vtable +0x10) and
    /// the address of a slot. Only for a module with 32-bit hashes (vtable +0xC8 says false).
    fn ask_store(&self, base: u64, store: &clips::Store, dict: u32) -> Result<u64, String> {
        const SLOT_OF: u64 = 0x4DA_24A0;
        const IMAGE: u64 = 184_995_840;
        const NONE: u32 = 0x3F_FFFF;
        #[repr(C)]
        struct Key {
            kind: u32,
            pad: u32,
            hash: u64,
        }
        type Find = unsafe extern "C" fn(u64, *mut u32, *const Key);
        type SlotOf = unsafe extern "C" fn(u64, u32) -> u64;
        let m = crate::mem::Live;
        let inside = |p: &u64| (base..base + IMAGE).contains(p);
        let table = m.u64(store.at).filter(inside).ok_or("the store has no vtable")?;
        let wide = m.u64(table + 0xC8).filter(inside).and_then(|f| m.exact::<3>(f)).ok_or("vtable +0xC8 cannot be read")?;
        if !matches!(wide, [0x30..=0x33, 0xC0, 0xC3]) {
            return Err(format!("the store does not say that it goes by 32-bit hashes ({})", clips::hex(&wide)));
        }
        let find = m.u64(table + 0x10).filter(inside).ok_or("vtable +0x10 leads nowhere")?;
        let key = Key { kind: 3, pad: 0, hash: u64::from(dict) };
        let mut index = NONE;
        // SAFETY: the store's header, its vtable and the kind of its hashes are checked; both
        // signatures are those VISE uses in this build.
        let slot = unsafe {
            std::mem::transmute::<usize, Find>(find as usize)(store.at, &mut index, &key);
            if index >= store.capacity {
                return Err(format!("the store does not know the hash (slot {index:#x})"));
            }
            std::mem::transmute::<usize, SlotOf>((base + SLOT_OF) as usize)(store.at, (store.pool_id & 0x3F) << 22 | index)
        };
        let raw = m.bytes(slot, (store.stride as usize).min(32));
        let at = crate::mem::u64_in(&raw, 0).unwrap_or(0);
        if crate::mem::pointer(at) { Ok(at) } else { Err(format!("slot {index} at {slot:#x} holds no pointer: {}", clips::hex(&raw))) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clips::tests::{Blocks, key};
    use std::cell::{Cell, RefCell};

    const BASE: u64 = 0x1_4000_0000;
    const PED: Ped = [11, 22];
    const GUN: Ped = [33, 44];

    #[derive(Default)]
    struct Fake {
        now: Cell<u64>,
        loaded: RefCell<Vec<u32>>,
        missing: Vec<u32>,
        /// Whether a clip that is played runs, and which one does.
        runs: Cell<bool>,
        /// The clip on the weapon object.
        weapon: Cell<Option<(u32, u32)>>,
        plays: Cell<Option<(u32, u32)>>,
        calls: RefCell<Vec<(u64, Vec<u64>)>>,
    }
    impl Natives for Fake {
        fn call(&self, hash: u64, cells: &[u64]) -> [u64; 2] {
            self.calls.borrow_mut().push((hash, cells.to_vec()));
            let first = cells[0] as u32;
            let same = || self.plays.get() == Some((cells[2] as u32, cells[3] as u32));
            let value = match hash {
                DOES_ANIM_DICT_EXIST => u64::from(!self.missing.contains(&first)),
                HAS_ANIM_DICT_LOADED => u64::from(self.loaded.borrow().contains(&first)),
                PLAY_ENTITY_SCRIPTED_ANIM => {
                    // SAFETY: the player's own struct, as the game reads it.
                    let p = unsafe { &*(cells[2] as *const Params) };
                    if cells[..2] == GUN {
                        assert_eq!((p.anim_flags, p.secondary_flags, p.duration_ms), (0, 0, -1));
                        self.weapon.set(Some((p.dict, p.clip)));
                        return [0; 2];
                    }
                    assert_eq!((cells[0], cells[1], p.anim_flags, p.duration_ms), (11, 22, 0, -1));
                    self.plays.set(self.runs.get().then_some((p.dict, p.clip)));
                    0
                }
                GET_CURRENT_PED_WEAPON_ENTITY_INDEX => return GUN,
                DOES_ENTITY_EXIST => u64::from(cells[..2] == GUN),
                STOP_ENTITY_ANIM if cells[..2] == GUN => {
                    assert_eq!(self.weapon.take(), Some((cells[2] as u32, cells[3] as u32)));
                    0
                }
                IS_ENTITY_PLAYING_ANIM => 0xFF00 | u64::from(same() && cells[4] & 1 == 1),
                STOP_ANIM_TASK if same() => {
                    self.plays.set(None);
                    0
                }
                _ => 0,
            };
            [value, 0]
        }
        fn now(&self) -> u64 {
            self.now.get()
        }
    }
    impl Fake {
        fn count(&self, hash: u64) -> usize {
            self.calls.borrow().iter().filter(|c| c.0 == hash).count()
        }
    }

    fn game(names: &[&str]) -> (Player<Blocks>, Fake, u32) {
        let name = dict_name(Family::Carbine, Stance::default());
        let mut m = Blocks::default();
        let entries: Vec<_> = names.iter().enumerate().map(|(i, n)| (0, key(&name, n), m.clip(0x2000_0000 + i as u64 * 0x1000, &format!("pack:/{n}.clip")))).collect();
        m.dict(0x1000_0000, &name, 2, &entries);
        m.store(BASE, &[0x1000_0000]);
        let fake = Fake::default();
        fake.runs.set(true);
        (Player::with(BASE, m), fake, joaat(&name))
    }

    fn started(told: &[Told]) -> Option<(&str, usize, usize)> {
        told.iter().find_map(|t| if let Told::Started { clip, number, of, .. } = t { Some((clip.as_str(), *number, *of)) } else { None })
    }

    #[test]
    fn names() {
        assert_eq!(dict_name(Family::Carbine, Stance::default()), "gameplay@combat@weapon@autorifle@carbine_01@racking@loco@stand@rh");
        let n = dict_name(Family::Pump, Stance { crouch: true, left: true });
        assert_eq!((n.as_str(), name_of(joaat(&n))), ("gameplay@combat@weapon@shotgun@pumpaction_01@racking@loco@crouch@lh", n.clone()));
        assert_eq!(name_of(5), "0x00000005");
    }

    #[test]
    fn clips_in_turn() {
        let (mut p, g, dict) = game(&["b", "a", "a_face"]);
        p.play(&g, PED, Family::Carbine, Stance::default(), None);
        assert!(p.busy());
        assert_eq!(p.frame(&g, Some(PED)), [Told::Loading]);
        g.loaded.borrow_mut().push(dict);
        let told = p.frame(&g, Some(PED));
        assert_eq!(started(&told), Some(("a", 1, 2)));
        assert_eq!(told.last(), Some(&Told::Running { clip: "a".into() }));
        // To its end, by the game.
        g.plays.set(None);
        assert_eq!(p.frame(&g, Some(PED)), [Told::Ended { clip: "a".into() }]);
        assert!(!p.busy());
        for (name, number) in [("b", 2), ("a", 1)] {
            p.play(&g, PED, Family::Carbine, Stance::default(), None);
            assert_eq!(started(&p.frame(&g, Some(PED))), Some((name, number, 2)));
        }
        // A fixed one leaves the turn alone.
        p.play(&g, PED, Family::Carbine, Stance::default(), Some("B"));
        assert_eq!(started(&p.frame(&g, Some(PED))), Some(("b", 2, 2)));
        p.play(&g, PED, Family::Carbine, Stance::default(), Some("c"));
        assert!(matches!(p.frame(&g, Some(PED))[..], [Told::Failed(_)]));
    }

    #[test]
    fn the_weapon_moves_with_the_character() {
        let (mut p, g, dict) = game(&["rack", "rack_attachmenthelper", "rack_fp", "w_rack", "w_rack_fp"]);
        g.loaded.borrow_mut().push(dict);
        p.play(&g, PED, Family::Carbine, Stance::default(), None);
        assert_eq!(started(&p.frame(&g, Some(PED))), Some(("rack", 1, 1)));
        assert_eq!(g.weapon.get(), Some((dict, joaat("w_rack"))));
        p.stop(&g, Some(PED));
        assert_eq!((g.weapon.get(), g.plays.get()), (None, None));
    }

    #[test]
    fn stopped_and_released() {
        let (mut p, g, dict) = game(&["a"]);
        g.loaded.borrow_mut().push(dict);
        p.play(&g, PED, Family::Carbine, Stance::default(), None);
        p.frame(&g, Some(PED));
        p.stop(&g, Some(PED));
        assert!(!p.busy() && g.plays.get().is_none());
        assert_eq!(p.frame(&g, Some(PED)), [Told::Ended { clip: "a".into() }]);
        let cells = g.calls.borrow().iter().find(|c| c.0 == STOP_ANIM_TASK).unwrap().1.clone();
        assert_eq!(cells, [11, 22, u64::from(dict), u64::from(joaat("a")), u64::from((-8.0f32).to_bits())]);
        g.now.set(STOP_CHECK);
        p.frame(&g, Some(PED));
        assert_eq!((g.count(STOP_ANIM_PLAYBACK), g.count(REMOVE_ANIM_DICT)), (0, 0));
        g.now.set(STOP_CHECK + KEEP_LOADED + 1);
        p.frame(&g, Some(PED));
        assert_eq!(g.count(REMOVE_ANIM_DICT), 1);
        p.stop(&g, None);
        p.release(&g);
        assert_eq!(g.count(REMOVE_ANIM_DICT), 1);
    }

    #[test]
    fn what_does_not_work() {
        let (mut p, mut g, dict) = game(&["a"]);
        g.runs.set(false);
        p.play(&g, PED, Family::Carbine, Stance::default(), None);
        g.now.set(LOAD_TIMEOUT);
        assert!(matches!(p.frame(&g, Some(PED))[..], [Told::Loading, Told::Failed(_)]));
        g.loaded.borrow_mut().push(dict);
        p.play(&g, PED, Family::Carbine, Stance::default(), None);
        g.now.set(LOAD_TIMEOUT + START_TIMEOUT);
        assert_eq!(p.frame(&g, Some(PED)).last(), Some(&Told::NotRunning { clip: "a".into() }));
        assert!(!p.busy());
        // Loading, then the character is gone.
        g.loaded.borrow_mut().clear();
        p.play(&g, PED, Family::Carbine, Stance::default(), None);
        p.frame(&g, None);
        assert!(!p.busy());
        // Nothing for a crouch or the left hand: standing, right.
        g.missing = [(true, true), (true, false), (false, true)].map(|(crouch, left)| joaat(&dict_name(Family::Carbine, Stance { crouch, left }))).to_vec();
        p.play(&g, PED, Family::Carbine, Stance { crouch: true, left: true }, None);
        assert_eq!(p.main.0, dict);
        g.missing.push(dict);
        p.play(&g, PED, Family::Carbine, Stance::default(), None);
        assert!(matches!(p.frame(&g, Some(PED)).last(), Some(Told::Failed(_))));
    }

    #[test]
    fn clips_of_a_motion() {
        let (mut p, g, dict) = game(&[]);
        let name = dict_name(Family::Carbine, Stance::default());
        let mut m = Blocks::default();
        let c = m.clip(0x2000_0000, "pack:/rack.clip");
        m.dict(0x1100_0000, "other", 1, &[(0, key("other", "rack"), c)]);
        let x = m.motion(0x2100_0000, "pack:/m.motion", &[(joaat("rack"), joaat("other"))]);
        m.dict(0x1000_0000, &name, 1, &[(0, 1, x)]);
        m.store(BASE, &[0x1000_0000, 0x1100_0000]);
        p.memory = m;
        g.loaded.borrow_mut().push(dict);
        p.play(&g, PED, Family::Carbine, Stance::default(), None);
        assert_eq!(p.frame(&g, Some(PED)), [Told::Loading]);
        g.loaded.borrow_mut().push(joaat("other"));
        assert_eq!(started(&p.frame(&g, Some(PED))), Some(("rack", 1, 1)));
        assert_eq!(g.plays.get(), Some((joaat("other"), joaat("rack"))));
    }

    #[test]
    fn a_dictionary_that_cannot_be_read() {
        let (mut p, g, dict) = game(&["a"]);
        p.memory = Blocks::default();
        g.loaded.borrow_mut().push(dict);
        p.play(&g, PED, Family::Carbine, Stance::default(), None);
        for (number, name) in GUESSES.iter().enumerate() {
            assert_eq!(started(&p.frame(&g, Some(PED))), Some((format!("{name} (guess)").as_str(), number + 1, GUESSES.len())));
            p.play(&g, PED, Family::Carbine, Stance::default(), None);
        }
    }
}
