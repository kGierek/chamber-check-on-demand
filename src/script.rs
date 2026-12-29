//! The work of one frame: buttons, conditions, the animation and the text on the screen.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::Ordering;
use std::time::Instant;

use crate::anim::{Anim, CLOCK, Layer, Told};
use crate::conditions;
use crate::input::{self, Button, Edge, Pads};
use crate::mem::Live;
use crate::settings::Ini;
use crate::title::Class;
use crate::vh::{Api, Ped};
use crate::{log, say, title};

/// How long a line stays on the screen, and how long it fades at the end (s).
const SHOWN: f32 = 4.0;
const FADE: f32 = 0.6;
/// The lowest row of the text; the rows below it are left to other mods.
const ROW: u8 = 3;
/// How long the game's own reaction to the reload button is observed (ms).
const WATCHED: u64 = 1000;
/// Within this time the game starts to reload.
const RELOAD_BEGINS: u64 = 250;
/// Within this time the game starts to fight.
const MELEE_BEGINS: u64 = 400;

/// How long the game's reports about a blow are followed after a press of the reload button (ms).
const STRIKE_WATCHED: u64 = 1500;
/// For this time after a fight the reload button still counts as a blow (ms).
const FIGHT_LASTS: u64 = 1500;
/// The most that one frame moves the clock (ms); a longer gap is a pause.
const LONGEST_FRAME: u64 = 250;

/// Follows for the log what the game reports after a press of the reload button.
struct Strike {
    since: u64,
    last: String,
}

/// Records whether the game reloads by itself after the reload button with a full magazine.
struct Watch {
    since: u64,
    first: Option<u64>,
    frames: u32,
}

pub struct Script {
    base: u64,
    ini: Ini,
    anim: Anim,
    last_frame: Instant,
    /// When the character last fought.
    fought: Option<u64>,
    reload: Button,
    key: Button,
    pad: Button,
    /// Set up when a controller button is first needed.
    pads: Option<Pads>,
    /// Hash of the weapon that the running animation belongs to.
    playing: u32,
    text: Option<(Vec<String>, Instant)>,
    watch: Option<Watch>,
    strike: Option<Strike>,
    /// When the animation starts after a press of the reload button that the game may use itself:
    /// to reload a magazine of unknown capacity, or to hit someone.
    waits: Option<u64>,
    /// Weapons without an entry in the table that were already logged.
    unknown: Vec<u32>,
    broken: bool,
}

impl Script {
    pub fn new(base: u64, ini: Ini) -> Self {
        Self {
            base,
            ini,
            anim: Anim::new(base),
            last_frame: Instant::now(),
            fought: None,
            reload: Button::default(),
            key: Button::default(),
            pad: Button::default(),
            pads: None,
            playing: 0,
            text: None,
            watch: None,
            strike: None,
            waits: None,
            unknown: Vec::new(),
            broken: false,
        }
    }

    pub fn frame(&mut self, api: &Api) {
        if !self.broken && catch_unwind(AssertUnwindSafe(|| self.tick(api))).is_err() {
            self.broken = true;
            say!("stopped by an error; the game goes on without the mod");
            self.stop(api);
        }
    }

    /// Ends a playing animation and releases its dictionaries, before the mod goes away.
    pub fn stop(&mut self, api: &Api) {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            if self.anim.busy() {
                self.anim.stop(api, api.player());
            }
            self.anim.release(api);
        }));
    }

    fn tick(&mut self, api: &Api) {
        if self.ini.look() {
            log::mute(false);
            say!("the ini was read again: {:?}", self.ini.now);
            for p in &self.ini.problems {
                say!("ini: {p}");
            }
            log::mute(!self.ini.now.log);
        }
        let passed = (self.last_frame.elapsed().as_millis() as u64).min(LONGEST_FRAME);
        // Less than a millisecond is left for the next frame.
        if passed > 0 {
            self.last_frame = Instant::now();
        }
        let now = CLOCK.fetch_add(passed, Ordering::Relaxed) + passed;
        let ped = api.player();
        for told in self.anim.frame(api, ped) {
            self.tell(told);
        }
        self.draw(api);
        let Some(ped) = ped.filter(|_| self.ini.now.enabled) else {
            if self.anim.busy() {
                self.anim.stop(api, ped);
            }
            self.release();
            return;
        };
        self.observe(api, ped, now);
        self.follow(api, ped, now);
        if conditions::fighting(api, ped).is_some() {
            self.fought = Some(now);
        }
        if self.anim.busy()
            && let Some(why) = self.interruption(api, ped)
        {
            self.anim.stop(api, Some(ped));
            say!("interrupted: {why}");
            self.show(vec![format!("stopped: {why}")]);
        }
        if !api.in_view() {
            return self.release();
        }
        if let Some(by) = self.pressed(api, ped, now) {
            self.play(api, ped, by);
        }
    }

    fn interruption(&self, api: &Api, ped: Ped) -> Option<&'static str> {
        match title::in_hand(&Live, self.base) {
            Ok((_, hash)) if hash == self.playing => conditions::hindrance(api, ped),
            _ => Some("weapon changed"),
        }
    }

    /// Forgets the state of all buttons: what is held now is no press later.
    fn release(&mut self) {
        self.reload.reset();
        self.key.reset();
        self.pad.reset();
        self.waits = None;
    }

    /// Whether the animation was asked for in this frame, and by which button.
    fn pressed(&mut self, api: &Api, ped: Ped, now: u64) -> Option<&'static str> {
        let mut by = None;
        if let Some(key) = self.ini.now.key
            && self.key.frame(input::key_down(key)) == Edge::Down
        {
            by = Some("Key");
        }
        if let Some(want) = self.ini.now.pad {
            let down = self.pads.get_or_insert_with(|| Pads::new(api)).buttons();
            if self.pad.frame(down & want == want) == Edge::Down {
                by = Some("PadButton");
            }
        }
        if self.ini.now.reload_button {
            // The game does not react to its reload action with a full magazine, so the animation
            // starts at the press.
            if self.reload.frame(input::action(api, input::RELOAD)) == Edge::Down {
                self.reload_pressed(api, ped, now, &mut by);
            }
            // The game decides: it reloads, or a fight begins, or the animation is played.
            if let Some(until) = self.waits {
                if let Some(why) = conditions::reloading(api, ped).then_some("reloading").or_else(|| conditions::hindrance(api, ped)) {
                    self.waits = None;
                    say!("reload button: not played, {why}");
                } else if now >= until {
                    self.waits = None;
                    by = Some("ReloadButton");
                }
            }
        }
        by
    }

    fn reload_pressed(&mut self, api: &Api, ped: Ped, now: u64, by: &mut Option<&'static str>) {
        self.waits = None;
        // The button has other uses with an empty hand.
        let Ok((_, hash)) = title::in_hand(&Live, self.base) else { return };
        match conditions::magazine(api, ped, hash) {
            Ok(m) if m.full() => {
                let last = conditions::melee_report(api, ped);
                say!("reload button: {last}");
                self.strike = Some(Strike { since: now, last });
                if self.fought.is_some_and(|t| now.saturating_sub(t) < FIGHT_LASTS) {
                    say!("reload button: not played, a fight just now");
                } else if conditions::someone_to_hit(api, ped) {
                    if self.anim.busy() {
                        self.anim.stop(api, Some(ped));
                        say!("interrupted: melee");
                    } else {
                        self.waits = Some(now + MELEE_BEGINS);
                    }
                } else {
                    *by = Some("ReloadButton");
                }
                self.watch.get_or_insert(Watch { since: now, first: None, frames: 0 });
            }
            Ok(m) if m.max == 0 && m.rounds > 0 => self.waits = Some(now + RELOAD_BEGINS),
            // The game reloads.
            Ok(_) => {}
            Err(why) => self.refuse("reload button", &title::name_of(hash), why),
        }
    }

    fn play(&mut self, api: &Api, ped: Ped, by: &str) {
        let test = self.ini.now.test;
        if self.anim.busy() && !test {
            return;
        }
        let hash = match title::in_hand(&Live, self.base) {
            Ok((_, hash)) => hash,
            Err(why) => return self.refuse(by, "no weapon", why),
        };
        let name = title::name_of(hash);
        let used = title::use_of(hash).unwrap_or_else(|| {
            let group = conditions::group(api, hash);
            if !self.unknown.contains(&hash) {
                self.unknown.push(hash);
                say!("weapon {hash:#010x} is not in the table; its group is {group:#010x}");
            }
            title::use_of_group(group)
        });
        let Some((class, family)) = used else { return self.refuse(by, &name, "nothing to check on this weapon") };
        if !self.ini.now.on(class) {
            return self.refuse(by, &name, "off in the ini for this weapon");
        }
        if let Some(why) = conditions::hindrance(api, ped) {
            return self.refuse(by, &name, why);
        }
        let speed = conditions::speed(api, ped);
        let (stance, height) = conditions::stance(api, ped);
        let magazine = conditions::magazine(api, ped, hash).map_or_else(str::to_owned, |m| format!("{}/{}", m.rounds, m.max));
        say!(
            "{by}: {name} ({hash:#010x}), {}, magazine {magazine}, {} (head {} above the feet), {speed:.2} m/s",
            family.label(),
            if stance.crouch { "crouching" } else { "standing" },
            height.map_or_else(|| "at an unknown height".to_owned(), |h| format!("{h:.2} m")),
        );
        say!("weapons on the character: {}", conditions::weapons_on(api, ped));
        self.playing = hash;
        // Without a chosen clip they are played in turn.
        let only = self.ini.now.clip(family);
        self.anim.layer = match class {
            Class::Pistols => Layer::ByTags,
            Class::Snipers => Layer::HeadAndArms,
            _ => Layer::UpperBody,
        };
        self.anim.play(api, ped, family, stance, only);
    }

    fn refuse(&mut self, by: &str, weapon: &str, why: &str) {
        say!("{by}: {weapon}: not played, {why}");
        self.show(vec![format!("not played: {why}")]);
    }

    fn observe(&mut self, api: &Api, ped: Ped, now: u64) {
        let Some(w) = &mut self.watch else { return };
        let after = now.saturating_sub(w.since);
        if after <= WATCHED {
            if conditions::reloading(api, ped) {
                w.first.get_or_insert(after);
                w.frames += 1;
            }
            return;
        }
        if let Some(t) = w.first {
            say!("reload button with a full magazine: the game reloaded by itself, first after {t} ms, in {} frames", w.frames);
        }
        self.watch = None;
    }

    fn follow(&mut self, api: &Api, ped: Ped, now: u64) {
        let Some(s) = &mut self.strike else { return };
        let after = now.saturating_sub(s.since);
        if after > STRIKE_WATCHED {
            self.strike = None;
            return;
        }
        let report = conditions::melee_report(api, ped);
        if report != s.last {
            say!("{after} ms after the press: {report}");
            s.last = report;
        }
    }

    fn tell(&mut self, told: Told) {
        match told {
            Told::Started { dict, clip, number, of } => {
                let place = short(&dict);
                let line = format!("{place}  {number}/{of}  {clip}");
                self.show(vec![line]);
            }
            Told::NotRunning { clip } => self.show(vec![format!("did not run: {clip}")]),
            Told::Failed(why) => self.show(vec![format!("failed: {why}")]),
            Told::Loading | Told::Running { .. } | Told::Ended { .. } => {}
        }
    }

    /// Text on the screen, in test mode only; the first line is the lowest.
    fn show(&mut self, lines: Vec<String>) {
        if self.ini.now.test {
            self.text = Some((lines, Instant::now()));
        }
    }

    fn draw(&mut self, api: &Api) {
        let Some((lines, since)) = &self.text else { return };
        let left = SHOWN - since.elapsed().as_secs_f32();
        if left <= 0.0 {
            self.text = None;
            return;
        }
        for (row, line) in (ROW..).zip(lines) {
            api.toast(line, row, left / FADE);
        }
    }
}

/// `...@carbine_01@racking@loco@stand@rh` to `carbine_01 stand rh`.
fn short(dict: &str) -> String {
    let mut parts = dict.split('@').skip_while(|p| *p != "weapon").skip(2).filter(|p| !["racking", "loco"].contains(p)).peekable();
    if parts.peek().is_none() { dict.to_owned() } else { parts.collect::<Vec<_>>().join(" ") }
}

#[cfg(test)]
mod tests {
    #[test]
    fn short_names() {
        assert_eq!(super::short("gameplay@combat@weapon@autorifle@carbine_01@racking@loco@stand@rh"), "carbine_01 stand rh");
        assert_eq!(super::short("other"), "other");
    }
}
