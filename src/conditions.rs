//! What the character is doing, by natives: when the animation must not start and when it has
//! to stop, the magazine of the weapon in hand, and the stance.
//!
//! IS_PED_DUCKING and IS_PED_AIMING_FROM_COVER are stubs that always return 0 in build
//! 1.0.2.1; they are not used. Neither is IS_PLAYER_CONTROL_ON: in this build that native reports
//! whether an interaction is valid.

use crate::anim::Stance;
use crate::clips::joaat;
use crate::input;
use crate::vh::{Api, Ped};

const PLAYER_ID: u64 = 0xBE0F_39BF_DF49_C015;
const IS_PLAYER_FREE_AIMING: u64 = 0xB41E_3162_6C90_6982;
const IS_AIM_CAM_ACTIVE: u64 = 0x46F6_1F88_9670_BA90;
const IS_CUTSCENE_PLAYING: u64 = 0x5729_0336_25ED_A6F2;
const IS_PED_DEAD_OR_DYING: u64 = 0x7736_AFC7_CCE8_2124;
const IS_PED_IN_ANY_VEHICLE: u64 = 0xE2DA_35F4_6685_4298;
const IS_PED_RELOADING: u64 = 0x739B_A6AE_DB4E_FF39;

/// Conditions that take the ped alone, in the order in which they are reported.
const PED: [(u64, &str); 13] = [
    (0xA8DD_B871_44F9_D4D4, "entering a vehicle"), // IS_PED_GETTING_INTO_A_VEHICLE
    (0xED6A_4B3D_621C_D89C, "swimming"),           // IS_PED_SWIMMING
    (0xAC66_D0CB_3FDB_7965, "swimming"),           // IS_PED_SWIMMING_UNDER_WATER
    (0xA7E3_A4AA_B81B_1688, "ragdoll"),            // IS_PED_RAGDOLL
    (0x0E3B_205C_046D_5EFD, "falling"),            // IS_PED_FALLING
    (0xB740_19DC_AC17_34B0, "climbing"),           // IS_PED_CLIMBING
    (0x0A8C_F4A1_EE83_8F2E, "climbing"),           // IS_PED_VAULTING
    (0xFF5F_4068_3125_43A6, "jumping"),            // IS_PED_JUMPING
    (0x4A30_2195_3243_129D, "aiming"),             // _IS_PED_AIMING
    (0x32F8_0E5E_CB9E_97D7, "shooting"),           // IS_PED_SHOOTING
    (IS_PED_RELOADING, "reloading"),
    (0xD3F0_3E97_A81B_A832, "sprinting"),          // IS_PED_SPRINTING
    (0xE890_D75D_3AD7_9003, "running"),            // IS_PED_RUNNING
];

const GET_CURRENT_PED_WEAPON_ENTITY_INDEX: u64 = 0x650F_4A03_C4C6_F56C;
const DOES_ENTITY_EXIST: u64 = 0xD1F0_E988_2BD4_2914;
/// eWeaponAttachPoint: 0 and 1 are the hands, 14 and 16 their second places, the others holsters,
/// the back and the belt.
const ATTACH_POINTS: u64 = 18;
/// A weapon whose origin, the grip, is this close to the left hand is held by it (metres).
const HELD: f32 = 0.12;

fn weapon_at(api: &Api, ped: Ped, point: u64) -> Option<Ped> {
    Some(api.call(GET_CURRENT_PED_WEAPON_ENTITY_INDEX, &[ped[0], ped[1], point])).filter(|w| *w != [0; 2] && api.flag(DOES_ENTITY_EXIST, w))
}

/// The entity that the game reports as attached to the left hand.
fn left_entity(api: &Api, ped: Ped) -> Option<Ped> {
    const GET_ENTITY_ATTACHED_TO_PED_LEFT_HAND: u64 = 0xECDA_45FE_2912_BC38;
    Some(api.call(GET_ENTITY_ATTACHED_TO_PED_LEFT_HAND, &ped)).filter(|e| *e != [0; 2] && api.flag(DOES_ENTITY_EXIST, e))
}

/// The distances of a weapon's origin to the left and the right hand.
fn from_hands(api: &Api, ped: Ped, weapon: Ped) -> Option<[f32; 2]> {
    const GET_ENTITY_COORDS: u64 = 0x6C66_0BB2_5792_A0F9;
    let v = api.call(GET_ENTITY_COORDS, &[weapon[0], weapon[1], 1]);
    let at = [f32::from_bits(v[0] as u32), f32::from_bits((v[0] >> 32) as u32), f32::from_bits(v[1] as u32)];
    let [Some(left), Some(right)] = bones(api, ped, ["SKEL_L_Hand", "SKEL_R_Hand"]) else { return None };
    Some([left, right].map(|h| (0..3).map(|i| (h[i] - at[i]).powi(2)).sum::<f32>().sqrt()))
}

/// Whether the left hand holds a weapon of its own.
fn left_hand_busy(api: &Api, ped: Ped) -> bool {
    let right = weapon_at(api, ped, 0);
    if left_entity(api, ped).is_some_and(|e| Some(e) != right) {
        return true;
    }
    (1..ATTACH_POINTS).any(|point| {
        weapon_at(api, ped, point).filter(|w| Some(*w) != right).is_some_and(|w| {
            // A holster on the hip can be as close to a hand that hangs down.
            matches!(point, 1 | 14 | 16) || !matches!(point, 2 | 3 | 13) && from_hands(api, ped, w).is_some_and(|d| d[0] < HELD)
        })
    })
}

/// Every weapon object on the character with its distances to the hands, for the log.
pub fn weapons_on(api: &Api, ped: Ped) -> String {
    let mut line = format!("left hand {:x?}", left_entity(api, ped));
    for point in 0..ATTACH_POINTS {
        if let Some(w) = weapon_at(api, ped, point) {
            let [left, right] = from_hands(api, ped, w).unwrap_or([f32::NAN; 2]);
            line += &format!("; point {point}: {:x} at {left:.2}/{right:.2} m", w[1]);
        }
    }
    line
}

/// The first condition that holds and rules the animation out, both before the start and while
/// it plays. Player actions come first: they react earlier than the state of the ped.
pub fn hindrance(api: &Api, ped: Ped) -> Option<&'static str> {
    let [a, b] = ped;
    if input::action(api, input::AIM) {
        return Some("aiming (button)");
    }
    if input::action(api, input::ATTACK) {
        return Some("shooting");
    }
    if api.flag(IS_PED_DEAD_OR_DYING, &[a, b, 0]) {
        return Some("dead");
    }
    if api.flag(IS_CUTSCENE_PLAYING, &[]) {
        return Some("cutscene");
    }
    if api.flag(IS_PED_IN_ANY_VEHICLE, &[a, b, 0, 0, 0]) {
        return Some("in a vehicle");
    }
    if let Some(c) = PED.iter().find(|c| api.flag(c.0, &[a, b])) {
        return Some(c.1);
    }
    // The animation is made for one weapon.
    if left_hand_busy(api, ped) {
        return Some("a weapon in each hand");
    }
    if api.flag(IS_AIM_CAM_ACTIVE, &[]) {
        return Some("aiming (camera)");
    }
    api.flag(IS_PLAYER_FREE_AIMING, &[api.call(PLAYER_ID, &[])[0]]).then_some("aiming (player)")
}

/// Conditions that only prevent the start.
pub fn hindrance_at_start(api: &Api, ped: Ped) -> Option<&'static str> {
    const IS_PED_IN_MELEE_COMBAT: u64 = 0xE152_AEA6_B1DF_64D3;
    // The reload button on a controller is also the melee button.
    hindrance(api, ped).or_else(|| api.flag(IS_PED_IN_MELEE_COMBAT, &ped).then_some("melee"))
}

pub fn reloading(api: &Api, ped: Ped) -> bool {
    api.flag(IS_PED_RELOADING, &ped)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Magazine {
    pub rounds: i32,
    pub max: i32,
}

impl Magazine {
    /// A round in the chamber may exceed the capacity by one.
    pub fn full(self) -> bool {
        self.max > 0 && self.rounds >= self.max
    }
}

/// The magazine of the weapon in hand; read-only. The capacity is that of the weapon item, which
/// includes a fitted magazine, and otherwise that of the weapon type; 0 when the game gives none.
pub fn magazine(api: &Api, ped: Ped, weapon: u32) -> Result<Magazine, &'static str> {
    const GET_CURRENT_PED_WEAPON_GUID: u64 = 0xC498_B5E2_4B6D_E1D7;
    const GET_AMMO_IN_CLIP_BY_INVENTORY_UID: u64 = 0x767F_0AE9_9870_FF7A;
    const GET_INVENTORY_ID_FROM_PED: u64 = 0x5C09_919C_EC2D_CB5D;
    const GET_MAX_AMMO_IN_CLIP_BY_GUID: u64 = 0x8110_F5FB_7875_F2D7;
    const GET_MAX_AMMO_IN_CLIP: u64 = 0x1576_9D05_5C72_3003;
    let [a, b] = ped;
    // Output buffers are larger than the documented 16 and 4 bytes.
    let (mut guid, mut rounds) = ([0u64; 4], [0u64; 2]);
    if !api.flag(GET_CURRENT_PED_WEAPON_GUID, &[a, b, guid.as_mut_ptr() as u64]) || guid[..2] == [0; 2] {
        return Err("the weapon in hand has no inventory id");
    }
    if !api.flag(GET_AMMO_IN_CLIP_BY_INVENTORY_UID, &[a, b, rounds.as_mut_ptr() as u64, guid.as_mut_ptr() as u64]) {
        return Err("the rounds in the magazine cannot be read");
    }
    let inventory = api.call(GET_INVENTORY_ID_FROM_PED, &ped)[0] as i32;
    let by_item = if inventory == -1 { 0 } else { api.call(GET_MAX_AMMO_IN_CLIP_BY_GUID, &[inventory as u32 as u64, guid.as_mut_ptr() as u64])[0] as i32 };
    let max = if by_item > 0 { by_item } else { api.call(GET_MAX_AMMO_IN_CLIP, &[a, b, u64::from(weapon)])[0] as i32 };
    if max <= 0 {
        crate::say!("no capacity for weapon {weapon:#010x}: inventory {inventory}, by item {by_item}, by type {max}, rounds {}", rounds[0] as i32);
    }
    Ok(Magazine { rounds: rounds[0] as i32, max: max.max(0) })
}

const GET_ENTITY_BONE_INDEX_BY_NAME: u64 = 0x3893_EDB1_4535_7016;
const GET_WORLD_POSITION_OF_ENTITY_BONE: u64 = 0xCB97_E35A_7D30_5AF1;
fn bones<const N: usize>(api: &Api, ped: Ped, names: [&str; N]) -> [Option<[f32; 3]>; N] {
    let [a, b] = ped;
    names.map(|n| {
        let index = api.call(GET_ENTITY_BONE_INDEX_BY_NAME, &[a, b, u64::from(joaat(n))])[0] as i32;
        // A vector takes two cells: x and y in the first, z in the second.
        let v = if index < 0 { [0; 2] } else { api.call(GET_WORLD_POSITION_OF_ENTITY_BONE, &[a, b, index as u64]) };
        (v != [0; 2]).then(|| [f32::from_bits(v[0] as u32), f32::from_bits((v[0] >> 32) as u32), f32::from_bits(v[1] as u32)])
    })
}

/// The height of the head above the lower foot in metres, and the stance derived from it. No
/// native of this build reports crouching. The hand is always reported as the right one, as no
/// source for left-handed carry is known.
pub fn stance(api: &Api, ped: Ped) -> (Stance, Option<f32>) {
    /// Between standing (about 1.5) and crouching (about 1).
    const CROUCHED_BELOW: f32 = 1.2;
    let height = match bones(api, ped, ["SKEL_Head", "SKEL_L_Foot", "SKEL_R_Foot"]) {
        [Some(head), Some(left), Some(right)] => Some(head[2] - left[2].min(right[2])).filter(|h| (0.2..2.5).contains(h)),
        _ => None,
    };
    (Stance { crouch: height.is_some_and(|h| h < CROUCHED_BELOW), left: false }, height)
}

/// The weapon's group hash.
pub fn group(api: &Api, weapon: u32) -> u32 {
    const GET_WEAPONTYPE_GROUP: u64 = 0xAE66_00DA_1235_EB35;
    api.call(GET_WEAPONTYPE_GROUP, &[u64::from(weapon)])[0] as u32
}
