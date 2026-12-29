//! Addresses in GTA VI, Xbox Series build 1.0.2.1 (relative to its image), the lookup of the
//! weapon in the right hand by memory reads, and the table of weapons. Sources: Kerosene (MIT),
//! VIper (the weapon in hand), VISE (MIT: components, weapon catalogue, group hashes).

use crate::anim::Family;
use crate::mem::{Memory, pointer, u32_in, u64_in};

/// The PE time stamp of build 1.0.2.1.
pub const BUILD: u32 = 1_794_606_036;

/// Pointer to the player's ped, and the offset of the entity number that component lookups use.
const PLAYER: u64 = 0xAB5_6E38;
const ENTITY_ID: u64 = 0x9C;
const KIND_MASK: u32 = 0x3E_0000;
const SLOT_MASK: u32 = 0x1_FFFF;
/// An entity kind and the address of its component directory: the component count (`u32`), at
/// +0xC a table `u16[slot][component]`, at +0x1C the pools `{ base, stride }[component]`.
struct Kind {
    tag: u32,
    at: u64,
}
const PEDS: Kind = Kind { tag: 0x6_0000, at: 0xABB_EECC };
const OBJECTS: Kind = Kind { tag: 0x8_0000, at: 0xABB_E024 };
/// The ped's weapon component; in it the record of the right hand; in that the index into the
/// object pool (`{ base, u32 stride }`).
const WEAPONS: u64 = 0x19;
const RIGHT_HAND: u64 = 0x88;
const RECORD_OBJECT: u64 = 0x18;
const OBJECT_POOL: u64 = 0xABB_E2E8;
/// The object's weapon component and the offset of the weapon pointer in it.
const WEAPON_OBJECT: u64 = 0x1D;
const WEAPON_IN_OBJECT: u64 = 0x1F08;

/// In the weapon: its definition; in that: the hash.
const DEF: u64 = 0x28;
const DEF_HASH: u64 = 0x20;
/// The address of a component of the entity `id`, resolved like the game's own getters do.
fn component(m: &impl Memory, base: u64, kind: &Kind, id: u32, number: u64) -> Option<u64> {
    // One read for the whole directory, as every read is a system call.
    let all = m.exact::<0x24>(base + kind.at)?;
    let count = u32_in(&all, 0).map(u64::from).filter(|n| (number + 1..=512).contains(n))?;
    let table = u64_in(&all, 0xC).filter(|&p| p > 0xFFFF && p & 1 == 0)?;
    let pools = u64_in(&all, 0x1C).filter(|&p| pointer(p))?;
    let index = m.u16(table + (u64::from(id & SLOT_MASK) * count + number) * 2).filter(|&i| i != 0xFFFF)?;
    let span = m.exact::<16>(pools + number * 16)?;
    let (start, stride) = (u64_in(&span, 0).filter(|&p| pointer(p))?, u64_in(&span, 8).filter(|s| (4..0x10_0000).contains(s))?);
    Some(start + u64::from(index) * stride)
}

/// The weapon in the player's right hand (address and hash), or the reason why none was found.
/// Uses memory reads only.
pub fn in_hand(m: &impl Memory, base: u64) -> Result<(u64, u32), &'static str> {
    let ped = m.u64(base + PLAYER).filter(|&p| pointer(p)).ok_or("no player")?;
    let ped = m.u32(ped + ENTITY_ID).filter(|id| id & KIND_MASK == PEDS.tag).ok_or("the player is no ped")?;
    let part = component(m, base, &PEDS, ped, WEAPONS).ok_or("the ped has no weapon component")?;
    let record = m.u64(part + RIGHT_HAND).filter(|&p| pointer(p)).ok_or("nothing in the right hand")?;
    let index = m.u32(record + RECORD_OBJECT).map(|i| i & SLOT_MASK).filter(|&i| i != SLOT_MASK).ok_or("no object in the right hand")?;
    let pool = m.u64(base + OBJECT_POOL).filter(|&p| pointer(p)).and_then(|p| m.exact::<12>(p)).ok_or("no pool of objects")?;
    let (start, stride) = (u64_in(&pool, 0).unwrap_or(0), u32_in(&pool, 8).unwrap_or(0));
    if !pointer(start) || !(0x100..0x10_0000).contains(&stride) {
        return Err("the pool of objects is not as expected");
    }
    let at = start + u64::from(index) * u64::from(stride);
    let object = m.u32(at + ENTITY_ID).filter(|id| id & KIND_MASK == OBJECTS.tag).ok_or("what is in the hand is no object")?;
    let part = component(m, base, &OBJECTS, object, WEAPON_OBJECT).ok_or("the object in the hand is no weapon")?;
    let held = m.u64(part + WEAPON_IN_OBJECT).filter(|&p| pointer(p)).ok_or("the object in the hand has no weapon")?;
    hash_of(m, held).map(|hash| (held, hash)).ok_or("the weapon in the hand has no definition")
}

fn hash_of(m: &impl Memory, held: u64) -> Option<u32> {
    let def = m.u64(Some(held).filter(|&p| pointer(p))? + DEF).filter(|&p| pointer(p))?;
    m.u32(def + DEF_HASH).filter(|&h| h != 0)
}

/// The groups of weapons that the ini switches on and off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Pistols,
    Rifles,
    Snipers,
    Kvga12,
    Moreland850,
    Shotguns,
    Smgs,
    MachineGuns,
    Revolvers,
}
use Class::*;
use Family::{Assault, Carbine, Pistol, Pump};

/// The switch of a weapon and the family whose animation it plays; `None` where there is nothing
/// to rack: launchers, stun guns, melee and thrown weapons.
pub type Use = Option<(Class, Family)>;

/// Weapon hashes and names from VISE's catalogue for build 1.0.2.1 (weapon_catalog.hpp).
/// The game has the animation for Duke 556, Kozlov KZ-59, the pistols and Moreland 850; the others
/// play that of the most similar one.
const WEAPONS_KNOWN: [(u32, &str, Use); 59] = [
    (0x6370_1876, "Duke 1922", Some((Pistols, Pistol))),
    (0x29EB_8AE0, "Fairview Kalinga .50", Some((Pistols, Pistol))),
    (0xB46F_4EFE, "Girardi ES18", Some((Pistols, Pistol))),
    (0x362C_337E, "Girardi ES9", Some((Pistols, Pistol))),
    (0x5875_B5DC, "Klose K17", Some((Pistols, Pistol))),
    (0x58A6_DAA2, "Klose K17 MCD", Some((Pistols, Pistol))),
    (0x9FCA_D864, "Schlamm DRX", Some((Pistols, Pistol))),
    (0xA0F6_D6A7, "Scorpio Nipper .38", Some((Pistols, Pistol))),
    (0x7F02_43FE, "Pistol", Some((Pistols, Pistol))),
    (0x6390_0E61, "Duke Mustang .357", Some((Revolvers, Pistol))),
    (0xB094_2FB7, "Hawk & Little .38", Some((Revolvers, Pistol))),
    (0x796A_1F2A, "Hawk & Little Morgan", Some((Revolvers, Pistol))),
    (0xA96D_4140, "Scorpio Akulus", Some((Revolvers, Pistol))),
    (0x40C2_BFB8, "Wortham WCR1", Some((Revolvers, Pistol))),
    (0x78F7_8BAD, "AdB PD-90", Some((Smgs, Carbine))),
    (0x5EA6_E528, "BZI Vatra", Some((Smgs, Assault))),
    (0x3B20_9582, "Deever Tech DSG", Some((Smgs, Carbine))),
    (0x42A2_194A, "Schlamm DW-9", Some((Smgs, Carbine))),
    (0x9B87_7501, "Vom Feuer VF5", Some((Smgs, Carbine))),
    (0xEDDA_1BF8, "Vom Feuer VF5C", Some((Smgs, Carbine))),
    (0x241C_85A2, "Wortham W-10", Some((Smgs, Carbine))),
    (0x817F_229B, "Zhang Wu Type 9", Some((Smgs, Assault))),
    (0x73C0_E6BD, "Fortune & Son Gorse 425", Some((Shotguns, Pump))),
    (0xF238_661C, "Fortune & Son Moreland 850", Some((Moreland850, Pump))),
    (0x2E40_179C, "Girardi AZ1200", Some((Shotguns, Pump))),
    (0xA4C5_1AAE, "Girardi Super400", Some((Shotguns, Pump))),
    (0x218C_BD7D, "Girardi Verro", Some((Shotguns, Pump))),
    (0x8A47_693C, "Goodwin Comshot 12", Some((Shotguns, Pump))),
    (0x6231_5124, "Kozlov KVGA-12", Some((Kvga12, Assault))),
    (0x6EE1_85AC, "Mason & Keen Longshot", Some((Shotguns, Pump))),
    (0xDD26_FA33, "Mason & Keen Shortstraw", Some((Shotguns, Pump))),
    (0x3A7F_4DE1, "Shrewsbury Drifter", Some((Shotguns, Pump))),
    (0xF6A4_9C8C, "Shrewsbury Hobo", Some((Shotguns, Pump))),
    (0xE33B_F980, "Shotgun", Some((Shotguns, Pump))),
    (0xD20C_3144, "AdB FRA", Some((Rifles, Carbine))),
    (0x298D_4E30, "Duke 556", Some((Rifles, Carbine))),
    (0x1CDD_313E, "Hillinger Heathen", Some((Rifles, Carbine))),
    (0x01B4_2DD9, "Kozlov Hind", Some((Rifles, Assault))),
    (0x5DD5_E66D, "Kozlov KZ-59", Some((Rifles, Assault))),
    (0xB371_B958, "Vom Feuer VF-G1", Some((Rifles, Carbine))),
    (0xE685_E32F, "Hawk & Little Mediator", Some((Rifles, Carbine))),
    (0xACBF_3E81, "Hillinger M306", Some((Rifles, Carbine))),
    (0xCF33_9C0D, "Hillinger M306 TMR", Some((Rifles, Carbine))),
    (0x7708_0F3E, "Wortham W-14", Some((Rifles, Carbine))),
    (0x5694_B416, "Wortham W-22", Some((Rifles, Carbine))),
    (0xA13B_CF8E, "Assault Rifle", Some((Rifles, Assault))),
    (0xF6F0_83A9, "Fairview FF-50", Some((Snipers, Carbine))),
    (0x2F82_4957, "Fairview FF-SR", Some((Snipers, Carbine))),
    (0x13A8_DC79, "Fortune & Son Laird 350", Some((Snipers, Carbine))),
    (0x3DB0_3763, "Shrewsbury SM-69", Some((Snipers, Carbine))),
    (0xC4E9_D4ED, "Shrewsbury SMS-01", Some((Snipers, Carbine))),
    (0xD188_2243, "AdB M350 Combat MG", Some((MachineGuns, Assault))),
    (0xF2FB_85F4, "Goodwin LMG 6", Some((MachineGuns, Assault))),
    (0x9C77_67FE, "Arras Bullhead", None),
    (0x7115_D13A, "Deever Tech GLR40", None),
    (0x1FEF_3CBD, "Hauners H-AT RPG", None),
    (0x9A60_5B86, "Hillinger Boomer", None),
    (0xCECD_88AB, "Arras Flasher", None),
    (0x5DDF_8E20, "Hauners H-AT (Homing)", None),
];

pub fn use_of(hash: u32) -> Option<Use> {
    WEAPONS_KNOWN.iter().find(|w| w.0 == hash).map(|w| w.2)
}

/// The nearest family by the group hash that GET_WEAPONTYPE_GROUP returns, for weapons that
/// are not in the table (group hashes: VISE, explosions-radio-weapons-1.0.2.1.md, 3.3).
pub fn use_of_group(group: u32) -> Use {
    match group {
        0x18D5_FA97 => Some((Pistols, Pistol)),
        0xBE5B_8969 => Some((Revolvers, Pistol)),
        0x451B_04BC => Some((MachineGuns, Assault)),
        0x39D5_C192 | 0xDC8F_B3E9 => Some((Rifles, Carbine)),
        0xC6E9_A5C5 => Some((Smgs, Carbine)),
        0xB7BB_D827 => Some((Snipers, Carbine)),
        0x3343_1399 => Some((Shotguns, Pump)),
        _ => None,
    }
}

pub fn name_of(hash: u32) -> String {
    WEAPONS_KNOWN.iter().find(|w| w.0 == hash).map_or_else(|| format!("{hash:#010x}"), |w| w.1.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Nothing;
    impl Memory for Nothing {
        fn copy(&self, _: u64, _: &mut [u8]) -> usize {
            0
        }
    }

    #[test]
    fn weapons_have_their_family() {
        assert_eq!(use_of(0x298D_4E30), Some(Some((Rifles, Carbine))));
        assert_eq!(use_of(0x5DD5_E66D), Some(Some((Rifles, Assault))));
        assert_eq!(use_of(0x362C_337E), Some(Some((Pistols, Pistol))));
        assert_eq!(use_of(0xF238_661C), Some(Some((Moreland850, Pump))));
        assert_eq!(use_of(0x6231_5124), Some(Some((Kvga12, Assault))));
        assert_eq!(use_of(0x6390_0E61), Some(Some((Revolvers, Pistol))));
        assert_eq!(use_of(0x1FEF_3CBD), Some(None));
        assert_eq!(use_of(0x1234), None);
        assert_eq!(use_of_group(0x3343_1399), Some((Shotguns, Pump)));
        assert_eq!(use_of_group(0xD493_21D4), None);
        assert_eq!((name_of(0x01B4_2DD9), name_of(0x1234)), ("Kozlov Hind".into(), "0x00001234".into()));
        for (i, w) in WEAPONS_KNOWN.iter().enumerate() {
            assert!(WEAPONS_KNOWN[..i].iter().all(|v| v.0 != w.0), "{}", w.1);
        }
    }

    #[test]
    fn nothing_readable() {
        assert_eq!(in_hand(&Nothing, 0x7FF8_0000_0000), Err("no player"));
    }
}
