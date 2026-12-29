//! Chamber Check on Demand: a mod for GTA VI (Xbox Series build 1.0.2.1). Plays the animation in which
//! the character checks the chamber of the weapon in hand. Cosmetic: ammunition and magazine
//! are never written. A ViceHook plugin.
#![allow(non_snake_case)]
#![cfg_attr(not(windows), allow(dead_code))]

pub mod anim;
pub mod clips;
#[cfg(windows)]
mod conditions;
pub mod input;
#[cfg(windows)]
mod log;
pub mod mem;
#[cfg(windows)]
mod script;
pub mod settings;
#[cfg(windows)]
mod start;
pub mod title;
#[cfg(windows)]
mod vh;
