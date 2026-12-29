//! ChamberCheckOnDemand.ini, next to the mod. Written if absent; read again when it changes.

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use crate::anim::Family;
use crate::input;
use crate::title::Class;

const TEXT: &str = "\
; Chamber Check on Demand. Changes in this file take effect at once, also while the game runs.

[ChamberCheckOnDemand]
; 1: on. 0: off.
Enabled = 1
; 1: events are written to ChamberCheckOnDemand.log. 0: only the start is logged.
Log = 1

; 1: the reload button with a full magazine plays the chamber check.
ReloadButton = 1
; A separate key, for example K, F6, Num5, Mouse4 or a virtual-key code such as 0x4B. Empty: none.
Key =
; A separate controller button or combination, for example Down, R3, LB+Down or L1+Triangle.
; Names: A B X Y LB RB LT RT L3 R3 Back Start Up Down Left Right,
; or Cross Circle Square Triangle L1 R1 L2 R2 Share Options. Empty: none.
PadButton =

; The clip for each weapon type, by its name. Empty: all of them in turn; for pistols rack_03, the
; one that fits walking (the other one is rack).
ClipCarbine =
ClipAssault =
ClipPistol =
ClipPump =

; 1: the name of the clip, or why none was played, is shown on the screen, and a press while a
; clip plays starts the next one.
Test = 0

; The weapons that play the chamber check. 1: on. 0: off.
[Weapons]
Pistols = 1
; Assault and tactical rifles.
Rifles = 1
SniperRifles = 1
MachineGuns = 1
; Kozlov KVGA-12, a shotgun with a magazine.
KVGA12 = 1

; Can look buggy or unrealistic (you were warned).
[Experimental]
SMGs = 0
Revolvers = 0
; Fortune & Son Moreland 850.
Moreland850 = 0
; All other shotguns.
Shotguns = 0
";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub enabled: bool,
    pub log: bool,
    pub reload_button: bool,
    /// Virtual-key code.
    pub key: Option<u16>,
    /// Controller buttons that must be held together (`input` bits).
    pub pad: Option<u32>,
    pub test: bool,
    clips: [String; 4],
    /// By `Class`, in the order of `CLASSES`.
    weapons: [bool; 9],
}

/// The entries for the weapons and whether they are on without one.
const CLASSES: [(&str, Class, bool); 9] = [
    ("pistols", Class::Pistols, true),
    ("rifles", Class::Rifles, true),
    ("sniperrifles", Class::Snipers, true),
    ("kvga12", Class::Kvga12, true),
    ("smgs", Class::Smgs, false),
    ("machineguns", Class::MachineGuns, true),
    ("revolvers", Class::Revolvers, false),
    ("moreland850", Class::Moreland850, false),
    ("shotguns", Class::Shotguns, false),
];

impl Default for Settings {
    fn default() -> Self {
        Self { enabled: true, log: true, reload_button: true, key: None, pad: None, test: false, clips: Default::default(), weapons: CLASSES.map(|c| c.2) }
    }
}

impl Settings {
    /// Whether the weapons of a class play the chamber check.
    pub fn on(&self, class: Class) -> bool {
        CLASSES.iter().zip(self.weapons).any(|(c, on)| c.1 == class && on)
    }
    /// The clip chosen for a family; `None` if the entry is empty.
    pub fn clip(&self, family: Family) -> Option<&str> {
        let i = match family {
            Family::Carbine => 0,
            Family::Assault => 1,
            Family::Pistol => 2,
            Family::Pump => 3,
        };
        Some(self.clips[i].as_str()).filter(|c| !c.is_empty())
    }
}

/// The settings and a message for every value that was not understood; those keep the default.
fn parse(text: &str) -> (Settings, Vec<String>) {
    let (mut s, mut problems) = (Settings::default(), Vec::new());
    for line in text.trim_start_matches('\u{FEFF}').lines() {
        let Some((key, value)) = line.split(';').next().unwrap_or("").split_once('=') else { continue };
        let (key, value) = (key.trim(), value.trim());
        let mut switch = |to: &mut bool| match value.to_lowercase().as_str() {
            "1" | "true" | "on" | "yes" => *to = true,
            "0" | "false" | "off" | "no" => *to = false,
            _ => problems.push(format!("{key} = {value:?} is neither 0 nor 1; using {}", u8::from(*to))),
        };
        match key.to_lowercase().as_str() {
            "enabled" => switch(&mut s.enabled),
            "log" => switch(&mut s.log),
            "reloadbutton" => switch(&mut s.reload_button),
            "test" => switch(&mut s.test),
            "key" if value.is_empty() => s.key = None,
            "key" => match input::key(value) {
                Some(k) => s.key = Some(k),
                None => problems.push(format!("Key = {value:?} is not a known key; none is used")),
            },
            "padbutton" if value.is_empty() => s.pad = None,
            "padbutton" => match input::pad(value) {
                Some(b) => s.pad = Some(b),
                None => problems.push(format!("PadButton = {value:?} is not a known button; none is used")),
            },
            "clipcarbine" => s.clips[0] = value.into(),
            "clipassault" => s.clips[1] = value.into(),
            "clippistol" => s.clips[2] = value.into(),
            "clippump" => s.clips[3] = value.into(),
            name if CLASSES.iter().any(|c| c.0 == name) => {
                let i = CLASSES.iter().position(|c| c.0 == name).unwrap_or(0);
                switch(&mut s.weapons[i]);
            }
            _ => problems.push(format!("{key} is not a known setting")),
        }
    }
    (s, problems)
}

/// Decodes UTF-8 and little-endian UTF-16, which Notepad can save.
fn text(bytes: &[u8]) -> String {
    match bytes {
        [0xFF, 0xFE, rest @ ..] => String::from_utf16_lossy(&rest.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

pub struct Ini {
    path: Option<PathBuf>,
    changed: Option<SystemTime>,
    looked: Instant,
    pub now: Settings,
    /// What was not understood at the last read.
    pub problems: Vec<String>,
}

impl Ini {
    pub fn open(path: Option<PathBuf>) -> Self {
        if let Some(p) = path.as_ref().filter(|p| !p.exists()) {
            let _ = std::fs::write(p, TEXT.replace('\n', "\r\n"));
        }
        let mut ini = Self { path, changed: None, looked: Instant::now(), now: Settings::default(), problems: Vec::new() };
        ini.read();
        ini
    }

    /// Checks the file every two seconds. True if it was read again.
    pub fn look(&mut self) -> bool {
        if self.looked.elapsed() < Duration::from_secs(2) {
            return false;
        }
        self.looked = Instant::now();
        self.read()
    }

    fn read(&mut self) -> bool {
        let Some(path) = &self.path else { return false };
        let changed = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        // An unreadable file (locked by an editor) is tried again at the next check.
        if changed != self.changed
            && let Ok(bytes) = std::fs::read(path)
        {
            self.changed = changed;
            (self.now, self.problems) = parse(&text(&bytes));
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_text_is_the_default() {
        assert_eq!(parse(TEXT), (Settings::default(), vec![]));
    }

    #[test]
    fn values() {
        let (s, p) = parse("\u{FEFF}enabled=0 ; off\r\nLog = no\r\nTest=1\r\n[Weapons]\r\nRifles = 0\r\n[Experimental]\r\nSMGs = 1\r\nReloadButton=off\r\nKey = k\r\nPadButton = L1+Down\r\nClipPistol = rack_01\r\n");
        assert!(p.is_empty() && !s.enabled && !s.log && s.test && s.on(Class::Smgs) && !s.on(Class::Rifles) && s.on(Class::Pistols) && !s.on(Class::Shotguns) && !s.reload_button);
        assert_eq!((s.key, s.pad), (Some(0x4B), Some(0x0102)));
        assert_eq!((s.clip(Family::Pistol), s.clip(Family::Pump)), (Some("rack_01"), None));
    }

    #[test]
    fn invalid_values_keep_the_default() {
        let (s, p) = parse("Enabled = maybe\nKey = banana\nPadButton = LB+Q\nColour = 1\nTest =\n");
        assert_eq!((s, p.len()), (Settings::default(), 5));
    }

    #[test]
    fn utf16() {
        let wide: Vec<u8> = "\u{FEFF}Enabled = 0".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert!(!parse(&text(&wide)).0.enabled);
    }
}
