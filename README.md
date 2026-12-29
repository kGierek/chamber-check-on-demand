# Chamber Check on Demand

Inspect your gun at the press of a button in GTA VI: your character checks its chamber with the game's
own animation, slide or bolt movement and sound. A plugin (`.asi`) for **VISE** and **ViceHook**.

It is cosmetic only: ammunition and magazine are never changed.

## How it works

Press the reload button with a full magazine. A separate key and controller button can be set in
the ini. You can walk while the animation plays.

It does not start while you aim, shoot, reload, fight, run, drive, swim or hold a weapon in each
hand, or in a cutscene. Aiming, shooting, fighting or running stops it at once. On a controller the
reload button is also the melee button: with someone next to you whom you can hit, the animation
starts 0.4 s later, and only if no fight begins. A blow or a kick stops it, whatever you hit.

| Weapons | By default |
|---|---|
| Pistols, assault and tactical rifles, sniper rifles, machine guns, Kozlov KVGA-12 | on |
| SMGs, revolvers, Fortune & Son Moreland 850, other shotguns | off, can look buggy or unrealistic (you were warned) |

## Install

1. You need **VISE** (https://github.com/letilav0/VISE) or **ViceHook** (https://github.com/0x000NULL/vicehook).
2. Close the game and copy `ChamberCheckOnDemand.asi` to:
   - **VISE:** the `plugins` folder
   - **ViceHook:** the `mods` folder, next to `ViceHook.dll`

   Put it in only one of them.
3. Start the game. The mod has no menu.

To remove it, delete `ChamberCheckOnDemand.asi`, `.ini` and `.log`.

## Settings

`ChamberCheckOnDemand.ini` appears next to the mod. Changes work at once, also in the game.

- `Enabled`: 1 on, 0 off
- `Log`: 1 writes events to `ChamberCheckOnDemand.log`
- `ReloadButton`: 1 plays the check on the reload button with a full magazine
- `Key`, `PadButton`: a separate key and controller button or combination, for example `K` and `LB+Down`
- `ClipCarbine`, `ClipAssault`, `ClipPistol`, `ClipPump`: one chosen animation by name; empty plays all of them in turn, for pistols `rack_03`
- `Test`: 1 shows on the screen which animation plays, or why none does
- `[Weapons]`, `[Experimental]`: 1 or 0 for each type of weapon

## Reporting bugs

Open an issue and attach `ChamberCheckOnDemand.log`. Copy it **before starting the game again**: each
start overwrites it.

## Build

`sh build.sh` on Linux with Rust, its `rust-src` component and mingw-w64. The result,
`target/x86_64-pc-windows-gnu/release/ChamberCheckOnDemand.dll`, is the `.asi`.

`cargo test --lib` runs the unit tests. `sh test/run.sh <ChamberCheckOnDemand.dll>` runs the mod in a
synthetic game under Wine.

## Credits

- **lagman** (kGierek): this mod
- **VISE**, **Vice Lens** and **Kerosene** (MIT): findings about the game
- **ViceHook** (Ethan Aldrich): the plugin loader

GPL-3.0-or-later, see `LICENSE`.
