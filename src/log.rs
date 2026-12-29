//! ChamberCheckOnDemand.log, next to the mod: one line per event, with a UTC time stamp.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime;

static FILE: Mutex<Option<File>> = Mutex::new(None);
static MUTED: AtomicBool = AtomicBool::new(false);

/// `Log = 0` in the ini: lines are dropped until it is switched on again.
pub fn mute(muted: bool) {
    MUTED.store(muted, Relaxed);
}

/// `again`: this process has already written the file, so it is appended to instead of
/// truncated. Returns whether the file is open.
pub fn open(path: &Path, again: bool) -> bool {
    // Always opened in append mode: an unloading copy may still write while the next starts.
    let fresh = again || File::create(path).is_ok();
    let file = OpenOptions::new().append(true).create(true).open(path).ok().filter(|_| fresh);
    let open = file.is_some();
    *FILE.lock().unwrap_or_else(|e| e.into_inner()) = file;
    open
}

/// Called before a reload; later lines are dropped.
pub fn close() {
    *FILE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// `2026-12-23T15:01:42.131882Z` from 100 ns since 1601.
fn stamp(ticks: u64) -> String {
    let (seconds, micros) = (ticks / 10_000_000, ticks / 10 % 1_000_000);
    let (days, s) = (seconds / 86_400, seconds % 86_400);
    // Days since 1601 to a civil date, years starting in March (Howard Hinnant's algorithm).
    let z = days as i64 - 134_774 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{micros:06}Z", s / 3600, s / 60 % 60, s % 60)
}

pub fn line(text: std::fmt::Arguments) {
    if MUTED.load(Relaxed) {
        return;
    }
    let mut t = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    // SAFETY: fills the struct it is given.
    unsafe { GetSystemTimeAsFileTime(&mut t) };
    let now = stamp(u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime));
    if let Some(file) = &mut *FILE.lock().unwrap_or_else(|e| e.into_inner()) {
        // A single write, so that lines of different threads do not interleave.
        let _ = file.write_all(format!("{now}  {text}\n").as_bytes());
    }
}

#[macro_export]
macro_rules! say {
    ($($a:tt)*) => { $crate::log::line(format_args!($($a)*)) };
}

#[cfg(test)]
mod tests {
    #[test]
    fn dates() {
        assert_eq!(super::stamp(116_444_736_000_000_000), "1970-01-01T00:00:00.000000Z");
        assert_eq!(super::stamp(116_444_736_000_000_000 + 1_798_038_102_131_882 * 10), "2026-12-23T15:01:42.131882Z");
        assert_eq!(super::stamp(116_444_736_000_000_000 + 951_782_400_000_000 * 10), "2000-02-29T00:00:00.000000Z");
    }
}
