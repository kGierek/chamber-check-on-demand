//! Plugin entry points: loading, registration with ViceHook, unload and reload (from
//! Enhanced Triggers, GPL-3.0).

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::*};

use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN, GetModuleFileNameW, GetModuleHandleExW, GetModuleHandleW,
};
use windows_sys::Win32::System::SystemServices::{DLL_PROCESS_ATTACH, DLL_PROCESS_DETACH};

use crate::script::Script;
use crate::settings::Ini;
use crate::{log, say, title, vh};

const NAME: &str = "ChamberCheckOnDemand";
/// Environment variable holding the id of the process whose log was already started, so that
/// a reloaded copy appends to it.
const LOGGED: &str = "CHAMBER_CHECK_LOG";

/// This module, and whether it found ViceHook and registered (once).
static MODULE: AtomicUsize = AtomicUsize::new(0);
static ATTACHED: AtomicBool = AtomicBool::new(false);
/// Incremented on every unload: a script of an earlier turn stops working.
static TURN: AtomicU32 = AtomicU32::new(0);

/// ViceHook's unload handler. Natives must not be called here. VISE may load the same module
/// again afterwards, so the state is reset.
unsafe extern "C" fn on_unload() {
    TURN.fetch_add(1, AcqRel);
    ATTACHED.store(false, Release);
    log::close();
}

fn folder(module: HMODULE) -> Option<PathBuf> {
    let mut buf = [0u16; 2048];
    // SAFETY: a buffer and its length.
    let n = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    use std::os::windows::ffi::OsStringExt;
    Some(PathBuf::from(std::ffi::OsString::from_wide(&buf[..n])).parent()?.to_path_buf())
}

/// Where the log goes: ViceHook's own folder (it loads plugins from copies elsewhere); under
/// VISE this file's own (plugins\), or the one above where VISE keeps a copy for itself.
fn home(api: &vh::Api) -> Option<PathBuf> {
    // SAFETY: a plain lookup of a loaded module.
    let vise = !unsafe { GetModuleHandleW(windows_sys::core::w!("vise_core.dll")) }.is_null();
    let own = folder(MODULE.load(Acquire) as HMODULE).filter(|_| vise);
    let Some(own) = own else { return folder(api.module) };
    if own.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')) { own.parent().map(PathBuf::from) } else { Some(own) }
}

fn start(api: &vh::Api) -> Option<Script> {
    log::mute(false);
    std::panic::set_hook(Box::new(|e| say!("error: {e}")));
    let dir = home(api);
    let pid = std::process::id().to_string();
    let again = std::env::var(LOGGED).is_ok_and(|p| p == pid);
    if let Some(d) = &dir {
        log::open(&d.join(format!("{NAME}.log")), again);
    }
    // SAFETY: the process's own environment, as any program sets it.
    unsafe { std::env::set_var(LOGGED, &pid) };
    let v = api.hook_version();
    say!("{NAME} {} on ViceHook {}.{}.{}{}", env!("CARGO_PKG_VERSION"), v >> 16 & 255, v >> 8 & 255, v & 255, if again { ", loaded again" } else { "" });
    let ini = Ini::open(dir.map(|d| d.join(format!("{NAME}.ini"))));
    for p in &ini.problems {
        say!("ini: {p}");
    }
    let (enabled, logged, build) = (ini.now.enabled, ini.now.log, api.game_version());
    let script = (build == title::BUILD).then(|| Script::new(api.game_base(), ini));
    let state = match &script {
        Some(_) if enabled => "running",
        Some(_) => "running, but switched off in its ini",
        None => "not running: this version of the game is not supported",
    };
    say!("{state} (game build {build})");
    api.log(&format!("{NAME} {}: {state}", env!("CARGO_PKG_VERSION")));
    log::mute(!logged);
    if script.is_none() {
        api.notify(&format!("Chamber Check on Demand: {state}"));
    }
    script
}

unsafe extern "C" fn script() {
    let Some(api) = vh::api() else { return };
    let turn = TURN.load(Acquire);
    let mut script = start(api);
    loop {
        if TURN.load(Acquire) == turn {
            if let Some(s) = &mut script {
                s.frame(api);
            }
        } else if let Some(mut s) = script.take() {
            // Unloaded, but the fibre still runs: the only place where a playing animation can
            // be stopped. If the fibre is not resumed any more, the clip ends by itself.
            s.stop(api);
        }
        api.wait();
    }
}

fn attach(module: HMODULE) -> bool {
    let Some(api) = vh::api() else { return false };
    if ATTACHED.swap(true, AcqRel) {
        return true;
    }
    match api.unload_register {
        // SAFETY: ViceHook's export, with this module and a function of it.
        Some(register) => unsafe { register(module, on_unload) },
        None => {
            // Without an unload notification the module is pinned, as its fibre runs in it.
            let mut pinned = std::ptr::null_mut();
            // SAFETY: an address in this module.
            unsafe { GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_PIN | GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, attach as *const () as *const u16, &mut pinned) };
        }
    }
    // SAFETY: ViceHook's export, with this module and a function of it.
    unsafe { (api.script_register)(module, script) };
    true
}

/// Under VISE: called once the mod is loaded, outside the loader lock. Exporting it is also
/// how VISE recognises a ViceHook mod and provides its own ViceHook.
#[unsafe(no_mangle)]
pub extern "C" fn ViceHookOnLoad() {
    let module = MODULE.load(Acquire) as HMODULE;
    if !module.is_null() && !ATTACHED.load(Acquire) {
        attach(module);
    }
}

#[unsafe(no_mangle)]
unsafe extern "system" fn DllMain(module: HMODULE, reason: u32, reserved: *mut c_void) -> i32 {
    match reason {
        DLL_PROCESS_ATTACH => {
            MODULE.store(module as usize, Release);
            attach(module);
        }
        // Skipped at process exit and after ViceHook's unload handler ran, as ViceHook has
        // dropped the script by then.
        DLL_PROCESS_DETACH if reserved.is_null() && ATTACHED.load(Acquire) => {
            if let Some(api) = vh::api() {
                // SAFETY: ViceHook's export, with this module.
                unsafe { (api.script_unregister)(module) };
            }
        }
        _ => {}
    }
    1
}
