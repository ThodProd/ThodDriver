//! Файловый журнал для диагностики: пишет всё, что нужно для разбора поиска
//! и скачивания драйверов, в `THODHUB_DATA_DIR/logs`.
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

struct Logger {
    file: File,
    path: PathBuf,
}

static LOGGER: OnceLock<Mutex<Option<Logger>>> = OnceLock::new();
static START: OnceLock<SystemTime> = OnceLock::new();

/// Создаёт (или дописывает) файл журнала в указанной папке и возвращает путь.
pub fn init(log_dir: &Path) -> PathBuf {
    START.get_or_init(SystemTime::now);
    let _ = fs::create_dir_all(log_dir);
    let path = log_dir.join(format!("driver-{}.log", compact_timestamp(SystemTime::now())));
    let file = OpenOptions::new().create(true).append(true).open(&path);
    let logger = file.ok().map(|file| Logger { file, path: path.clone() });
    let _ = LOGGER.set(Mutex::new(logger));
    let _ = fs::write(log_dir.join("latest.txt"), path.display().to_string());
    write_line(&format!(
        "=== ThodDriver {} | {} | {} | журнал в UTC ===",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
    ));
    write_line(&format!("exe: {}", std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default()));
    write_line(&format!("cwd: {}", std::env::current_dir().map(|p| p.display().to_string()).unwrap_or_default()));
    write_line(&format!("log: {}", path.display()));
    path
}

/// Добавляет строку в журнал. Вне приложения (тесты) дублирует в stderr.
pub fn log(message: impl AsRef<str>) {
    let message = message.as_ref();
    if LOGGER.get().is_none() {
        eprintln!("{message}");
        return;
    }
    for line in message.lines() {
        write_line(line);
    }
    if message.is_empty() {
        write_line("");
    }
}

fn write_line(line: &str) {
    let line = format!("[{}] {line}\n", timestamp(SystemTime::now()));
    let Some(lock) = LOGGER.get() else {
        eprint!("{line}");
        return;
    };
    if let Ok(mut guard) = lock.lock() {
        if let Some(logger) = guard.as_mut() {
            let _ = logger.file.write_all(line.as_bytes());
            let _ = logger.file.flush();
        } else {
            eprint!("{line}");
        }
    }
}

pub fn path() -> Option<PathBuf> {
    LOGGER.get()?.lock().ok()?.as_ref().map(|logger| logger.path.clone())
}

pub fn directory() -> Option<PathBuf> {
    path().and_then(|path| path.parent().map(Path::to_path_buf))
}

/// Открывает папку журналов или выделяет файл журнала в Проводнике.
pub fn reveal(select_file: bool) {
    let Some(path) = path() else { return };
    let mut command = std::process::Command::new("explorer");
    if select_file {
        command.arg(format!("/select,{}", path.display()));
    } else if let Some(directory) = path.parent() {
        command.arg(directory);
    } else {
        return;
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let _ = command.spawn();
}

/// Секунды с эпохи -> "ГГГГ-ММ-ДД ЧЧ:ММ:СС.ммм" (UTC).
fn timestamp(time: SystemTime) -> String {
    let duration = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let seconds = duration.as_secs() as i64;
    let days = seconds.div_euclid(86_400);
    let of_day = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}.{:03}",
        of_day / 3600,
        (of_day % 3600) / 60,
        of_day % 60,
        duration.subsec_millis(),
    )
}

fn compact_timestamp(time: SystemTime) -> String {
    timestamp(time).replace([' ', ':'], "-").replace('.', "-")
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_epoch() {
        let time = UNIX_EPOCH + std::time::Duration::from_millis(1_765_000_000_123);
        assert_eq!(timestamp(time), "2025-12-06 05:46:40.123");
    }
}
