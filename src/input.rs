//! The buttons: names in the ini, press detection, keyboard and controller state.
//!
//! The reload button is read as the game's own INPUT_RELOAD action, so it follows whatever
//! layer feeds the game (controller, DualSense, or a keyboard mapped to a virtual pad). The
//! separate controller button uses ViceHook's `getPadState`, which merges XInput and SDL3
//! controllers, and falls back to XInput where that export is missing.

/// Buttons as in XINPUT_GAMEPAD; the two triggers as extra bits.
const PAD: [(&str, u32); 34] = [
    ("up", 0x1), ("down", 0x2), ("left", 0x4), ("right", 0x8),
    ("start", 0x10), ("options", 0x10), ("menu", 0x10),
    ("back", 0x20), ("share", 0x20), ("create", 0x20), ("view", 0x20),
    ("l3", 0x40), ("ls", 0x40), ("r3", 0x80), ("rs", 0x80),
    ("lb", 0x100), ("l1", 0x100), ("rb", 0x200), ("r1", 0x200),
    ("a", 0x1000), ("cross", 0x1000), ("b", 0x2000), ("circle", 0x2000),
    ("x", 0x4000), ("square", 0x4000), ("y", 0x8000), ("triangle", 0x8000),
    ("lt", 0x1_0000), ("l2", 0x1_0000), ("rt", 0x2_0000), ("r2", 0x2_0000),
    ("dpadup", 0x1), ("dpaddown", 0x2), ("select", 0x20),
];

const KEYS: [(&str, u16); 38] = [
    ("mouse3", 0x04), ("mouse4", 0x05), ("mouse5", 0x06), ("backspace", 0x08), ("tab", 0x09), ("enter", 0x0D),
    ("shift", 0x10), ("ctrl", 0x11), ("alt", 0x12), ("pause", 0x13), ("capslock", 0x14), ("esc", 0x1B), ("space", 0x20),
    ("pageup", 0x21), ("pagedown", 0x22), ("end", 0x23), ("home", 0x24), ("left", 0x25), ("up", 0x26), ("right", 0x27), ("down", 0x28),
    ("insert", 0x2D), ("delete", 0x2E), ("num*", 0x6A), ("num+", 0x6B), ("num-", 0x6D), ("num.", 0x6E), ("num/", 0x6F),
    ("scrolllock", 0x91), ("lshift", 0xA0), ("rshift", 0xA1), ("lctrl", 0xA2), ("rctrl", 0xA3), ("lalt", 0xA4), ("ralt", 0xA5),
    (",", 0xBC), ("-", 0xBD), (".", 0xBE),
];

/// A key name or a `0x` code to a virtual-key code.
pub fn key(name: &str) -> Option<u16> {
    let name = name.trim().to_lowercase();
    if let Some(hex) = name.strip_prefix("0x") {
        return u16::from_str_radix(hex, 16).ok().filter(|k| (1..=0xFE).contains(k));
    }
    if let [c @ (b'a'..=b'z' | b'0'..=b'9')] = name.as_bytes() {
        return Some(u16::from(c.to_ascii_uppercase()));
    }
    let number = |prefix: &str, range: std::ops::RangeInclusive<u16>| name.strip_prefix(prefix)?.parse::<u16>().ok().filter(|n| range.contains(n));
    number("f", 1..=24).map(|n| 0x6F + n).or_else(|| number("num", 0..=9).map(|n| 0x60 + n)).or_else(|| KEYS.iter().find(|k| k.0 == name).map(|k| k.1))
}

/// Button names joined by `+` to the bits that must be down together.
pub fn pad(names: &str) -> Option<u32> {
    names.split('+').try_fold(0, |all, name| {
        let name = name.trim().to_lowercase();
        PAD.iter().find(|b| b.0 == name).map(|b| all | b.1)
    })
}

/// What a button did in this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    None,
    Down,
}

/// Turns the state of one button into presses. A button that is already down at the first frame
/// or after `reset` is no press until it was released.
#[derive(Default)]
pub struct Button {
    last: Option<bool>,
}

impl Button {
    pub fn frame(&mut self, down: bool) -> Edge {
        if self.last.replace(down) == Some(false) && down { Edge::Down } else { Edge::None }
    }
    pub fn reset(&mut self) {
        self.last = None;
    }
}

#[cfg(windows)]
pub use live::*;

#[cfg(windows)]
mod live {
    use std::time::{Duration, Instant};

    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    use windows_sys::Win32::UI::Input::XboxController::{XINPUT_GAMEPAD, XINPUT_STATE};
    use windows_sys::w;

    use crate::say;
    use crate::vh::Api;

    const IS_CONTROL_PRESSED: u64 = 0x6A8D_A5B5_0C5D_E432;
    /// Actions are the 32-bit hashes (joaat, lower case) of their names.
    pub const RELOAD: u32 = joaat(b"input_reload");
    pub const AIM: u32 = joaat(b"input_aim");
    pub const ATTACK: u32 = joaat(b"input_attack");

    pub const fn joaat(name: &[u8]) -> u32 {
        let (mut h, mut i) = (0u32, 0);
        while i < name.len() {
            h = h.wrapping_add(name[i] as u32);
            h = h.wrapping_add(h << 10);
            h ^= h >> 6;
            i += 1;
        }
        h = h.wrapping_add(h << 3);
        h ^= h >> 11;
        h.wrapping_add(h << 15)
    }

    /// Whether the player's action (control group 0) is held. The edge is derived from this
    /// state, as IS_CONTROL_JUST_PRESSED is lost when a script tick skips a game frame.
    pub fn action(api: &Api, action: u32) -> bool {
        api.flag(IS_CONTROL_PRESSED, &[0, u64::from(action)])
    }

    pub fn key_down(key: u16) -> bool {
        // SAFETY: plain state query.
        unsafe { GetAsyncKeyState(i32::from(key)) as u16 & 0x8000 != 0 }
    }

    /// ViceHook's VhPad has the layout of XINPUT_GAMEPAD.
    type PadState = unsafe extern "C" fn(*mut XINPUT_GAMEPAD) -> i32;
    type XInput = unsafe extern "system" fn(u32, *mut XINPUT_STATE) -> u32;

    enum Source {
        Hook(PadState),
        XInput(XInput),
        Missing,
    }

    pub struct Pads {
        source: Source,
        /// When each XInput slot without a controller is queried again; such queries are slow.
        again: [Option<Instant>; 4],
    }

    impl Pads {
        pub fn new(api: &Api) -> Self {
            // SAFETY: lookups in loaded modules and of system libraries; types as documented.
            let source = unsafe {
                if let Some(f) = GetProcAddress(api.module, c"getPadState".as_ptr().cast()) {
                    say!("controller: read through ViceHook");
                    Source::Hook(std::mem::transmute::<unsafe extern "system" fn() -> isize, PadState>(f))
                } else {
                    let found = [w!("xinput1_4.dll"), w!("xinput9_1_0.dll")].into_iter().find_map(|name| {
                        let mut module = GetModuleHandleW(name);
                        if module.is_null() {
                            module = LoadLibraryExW(name, std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
                        }
                        if module.is_null() { None } else { GetProcAddress(module, c"XInputGetState".as_ptr().cast()) }
                    });
                    say!("controller: {}", if found.is_some() { "read through XInput" } else { "no way to read it" });
                    found.map_or(Source::Missing, |f| Source::XInput(std::mem::transmute::<unsafe extern "system" fn() -> isize, XInput>(f)))
                }
            };
            Self { source, again: [None; 4] }
        }

        /// The buttons that are down, on any controller.
        pub fn buttons(&mut self) -> u32 {
            let bits = |p: &XINPUT_GAMEPAD| u32::from(p.wButtons) | u32::from(p.bLeftTrigger > 100) << 16 | u32::from(p.bRightTrigger > 100) << 17;
            match self.source {
                Source::Hook(read) => {
                    // SAFETY: plain data; the export fills it.
                    let mut p: XINPUT_GAMEPAD = unsafe { std::mem::zeroed() };
                    if unsafe { read(&mut p) } != 0 { bits(&p) } else { 0 }
                }
                Source::XInput(read) => {
                    let mut all = 0;
                    for slot in 0..4 {
                        if self.again[slot].is_some_and(|t| Instant::now() < t) {
                            continue;
                        }
                        // SAFETY: plain data; the function fills it.
                        let mut s: XINPUT_STATE = unsafe { std::mem::zeroed() };
                        if unsafe { read(slot as u32, &mut s) } == 0 {
                            self.again[slot] = None;
                            all |= bits(&s.Gamepad);
                        } else {
                            self.again[slot] = Some(Instant::now() + Duration::from_secs(3));
                        }
                    }
                    all
                }
                Source::Missing => 0,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!([key("K"), key("f6"), key("F12"), key("Num5"), key("Mouse4"), key("0x4B")], [Some(0x4B), Some(0x75), Some(0x7B), Some(0x65), Some(5), Some(0x4B)]);
        assert_eq!([key("F25"), key("0x0"), key("0x1FF"), key("banana"), key("é")], [None; 5]);
        assert_eq!([pad("LB+Down"), pad("l1 + triangle"), pad("R2"), pad("LB+"), pad("Q")], [Some(0x102), Some(0x8100), Some(0x2_0000), None, None]);
    }

    #[test]
    fn edges() {
        let mut b = Button::default();
        // Held from before: no press.
        assert_eq!([true, false, true, true, false, true].map(|d| b.frame(d)), [Edge::None, Edge::None, Edge::Down, Edge::None, Edge::None, Edge::Down]);
        b.reset();
        assert_eq!([true, false].map(|d| b.frame(d)), [Edge::None; 2]);
    }
}
