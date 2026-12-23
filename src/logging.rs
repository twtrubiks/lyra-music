//! Diagnostics log.
//!
//! A packaged app has no terminal, so `log::error!` / `warn!` / `info!` go to
//! stderr and to `logs/lyra.log` in the data directory. Panics are recorded
//! too. When the log file cannot be opened (read-only or full disk), logging
//! continues on stderr only and the app starts normally.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::lock::LockRecover;

const LOG_FILE: &str = "lyra.log";
/// The one archived file: a full `lyra.log` is renamed to this, replacing
/// the previous archive.
const ARCHIVED_LOG_FILE: &str = "lyra.old.log";
/// At most this much in `lyra.log`, plus as much again in the archive.
const MAX_LOG_BYTES: u64 = 1024 * 1024;

struct LogFile {
    path: PathBuf,
    file: File,
    written: u64,
}

impl LogFile {
    fn open(dir: &Path) -> std::io::Result<Self> {
        fs::create_dir_all(dir)?;
        let path = dir.join(LOG_FILE);
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let written = file.metadata()?.len();
        Ok(Self {
            path,
            file,
            written,
        })
    }

    fn write_line(&mut self, line: &str) {
        if self.written >= MAX_LOG_BYTES {
            self.rotate();
        }
        if self.file.write_all(line.as_bytes()).is_ok() {
            self.written += line.len() as u64;
        }
    }

    fn rotate(&mut self) {
        let archived = self.path.with_file_name(ARCHIVED_LOG_FILE);
        // If the rename fails, keep appending to the full file: losing the
        // size cap is better than losing the log.
        if fs::rename(&self.path, archived).is_ok()
            && let Ok(file) = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.path)
        {
            self.file = file;
            self.written = 0;
        }
    }
}

/// The family name GPUI Kit asks for at start-up to learn what a missing
/// font looks like. GPUI warns that it is not installed, which is the point.
const FONT_PROBE_FAMILY: &str = "gpui-kit-font-that-is-not-installed";

/// Whether a record is that warning: it says nothing about this machine.
fn is_font_probe(target: &str, message: &str) -> bool {
    target.starts_with("gpui") && message.contains(FONT_PROBE_FAMILY)
}

struct Logger {
    file: Mutex<Option<LogFile>>,
}

impl log::Log for Logger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        // Dependencies (symphonia, gpui, zbus, ...) log through the same
        // crate: keep their chatter out, ours in.
        let ours = metadata.target().starts_with(env!("CARGO_CRATE_NAME"))
            || metadata.target().starts_with("lyra_music");
        let max = if ours {
            log::LevelFilter::Info
        } else {
            log::LevelFilter::Warn
        };
        metadata.level() <= max
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let message = record.args().to_string();
        if is_font_probe(record.target(), &message) {
            return;
        }
        let line = format!(
            "[{}][{}][{}] {message}\n",
            utc_timestamp(SystemTime::now()),
            record.level(),
            record.target(),
        );
        write_stderr(&line);
        if let Some(file) = self.file.lock_recover().as_mut() {
            file.write_line(&line);
        }
    }

    fn flush(&self) {
        if let Some(file) = self.file.lock_recover().as_mut() {
            let _ = file.file.flush();
        }
    }
}

/// Write to stderr, ignoring failure. `eprint!` panics when stderr cannot be
/// written to (the terminal the app was started from is gone, or a closed
/// pipe); the panic hook logs, which would panic again and abort the app.
fn write_stderr(text: &str) {
    let _ = std::io::stderr().write_all(text.as_bytes());
}

/// Starts logging to stderr and `<data_dir>/logs/lyra.log`, and records
/// panics. Never fails.
pub fn init(data_dir: Option<&Path>) {
    let file = data_dir.and_then(|dir| match LogFile::open(&dir.join("logs")) {
        Ok(file) => Some(file),
        Err(e) => {
            write_stderr(&format!(
                "[lyra] log file unavailable, logging to stderr only: {e}\n"
            ));
            None
        }
    });
    let logger = Box::new(Logger {
        file: Mutex::new(file),
    });
    if log::set_boxed_logger(logger).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
    install_panic_hook();
}

/// Records panics in the log, then runs the previous hook (which prints to stderr).
fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log::error!("panic: {info}");
        previous(info);
    }));
}

/// `2026-01-31 23:59:59` in UTC. Local time needs the UTC offset, which
/// cannot be read reliably once threads are running.
pub fn utc_timestamp(time: SystemTime) -> String {
    let secs = time
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// Days since 1970-01-01 to (year, month, day) in the proleptic Gregorian
/// calendar (Howard Hinnant's `civil_from_days`).
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn only_the_font_probe_warning_is_dropped() {
        let probe = format!("failed to load font Font {{ family: \"{FONT_PROBE_FAMILY}\" }}");
        assert!(is_font_probe("gpui::text_system", &probe));
        let real = "failed to load font Font { family: \"Some Font\" }";
        assert!(!is_font_probe("gpui::text_system", real));
        assert!(!is_font_probe("lyra_music::ui", &probe));
    }

    #[test]
    fn timestamp_at_epoch() {
        assert_eq!(utc_timestamp(UNIX_EPOCH), "1970-01-01 00:00:00");
    }

    #[test]
    fn timestamp_handles_leap_day_and_year_end() {
        // 2024-02-29 12:34:56 UTC
        let leap = UNIX_EPOCH + Duration::from_secs(1_709_210_096);
        assert_eq!(utc_timestamp(leap), "2024-02-29 12:34:56");
        // 2026-12-31 23:59:59 UTC
        let year_end = UNIX_EPOCH + Duration::from_secs(1_798_761_599);
        assert_eq!(utc_timestamp(year_end), "2026-12-31 23:59:59");
    }

    #[test]
    fn full_log_is_archived_and_restarted() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut log = LogFile::open(dir.path()).expect("open");
        log.written = MAX_LOG_BYTES;
        log.write_line("after rotation\n");
        assert!(dir.path().join(ARCHIVED_LOG_FILE).exists());
        let current = fs::read_to_string(dir.path().join(LOG_FILE)).expect("read");
        assert_eq!(current, "after rotation\n");
    }
}
