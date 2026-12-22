//! Minimal structured logger writing JSON lines.
//!
//! Callers must never pass secrets; connection strings go through
//! `dbgw_protocol::connstr::redact` and parameter values are never logged.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Error = 0,
    Warn = 1,
    Info = 2,
    Debug = 3,
}

impl Level {
    pub fn parse(s: &str) -> Level {
        match s {
            "error" => Level::Error,
            "warn" => Level::Warn,
            "debug" => Level::Debug,
            _ => Level::Info,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Level::Error => "error",
            Level::Warn => "warn",
            Level::Info => "info",
            Level::Debug => "debug",
        }
    }
}

/// A log file that keeps one previous generation, so a gateway left running
/// for months cannot fill the disk of the machine that hosts it.
struct FileSink {
    path: PathBuf,
    file: std::fs::File,
    written: u64,
    max_bytes: u64,
}

impl FileSink {
    fn open(path: &Path, max_bytes: u64) -> std::io::Result<FileSink> {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        let written = file.metadata()?.len();
        Ok(FileSink {
            path: path.to_path_buf(),
            file,
            written,
            max_bytes,
        })
    }

    fn backup_path(&self) -> PathBuf {
        let mut name = self.path.clone().into_os_string();
        name.push(".1");
        PathBuf::from(name)
    }

    /// Writes one line, rotating first when the file would exceed `max_bytes`.
    /// `max_bytes == 0` disables rotation.
    fn write_line(&mut self, line: &str) -> std::io::Result<()> {
        let size = line.len() as u64 + 1;
        if self.max_bytes > 0 && self.written > 0 && self.written + size > self.max_bytes {
            self.rotate()?;
        }
        self.file.write_all(line.as_bytes())?;
        self.file.write_all(b"\n")?;
        self.file.flush()?;
        self.written += size;
        Ok(())
    }

    fn rotate(&mut self) -> std::io::Result<()> {
        self.file.flush()?;
        let backup = self.backup_path();
        // A stale generation is replaced rather than appended to.
        if backup.exists() {
            std::fs::remove_file(&backup)?;
        }
        std::fs::rename(&self.path, &backup)?;
        self.file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        self.written = 0;
        Ok(())
    }
}

enum Out {
    Stderr,
    File(FileSink),
}

impl Out {
    fn write_line(&mut self, line: &str) {
        match self {
            Out::Stderr => {
                let _ = writeln!(std::io::stderr(), "{}", line);
            }
            Out::File(sink) => {
                // A log write must never take the gateway down.
                let _ = sink.write_line(line);
            }
        }
    }
}

struct Logger {
    level: Level,
    out: Mutex<Out>,
}

static LOGGER: OnceLock<Logger> = OnceLock::new();

pub fn init(level: Level, file: Option<&str>, max_bytes: u64) -> Result<(), String> {
    let out = match file {
        Some(f) if !f.is_empty() => {
            let path = Path::new(f);
            ensure_parent(path);
            Out::File(
                FileSink::open(path, max_bytes)
                    .map_err(|e| format!("cannot open log file {}: {}", f, e))?,
            )
        }
        _ => Out::Stderr,
    };
    let _ = LOGGER.set(Logger {
        level,
        out: Mutex::new(out),
    });
    Ok(())
}

/// The directory of a log file is the operator's to name; creating it is ours,
/// and a service that cannot log still has to run.
fn ensure_parent(path: &Path) {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
}

pub fn enabled(level: Level) -> bool {
    LOGGER
        .get()
        .map(|l| level <= l.level)
        .unwrap_or(level <= Level::Warn)
}

/// RFC 3339 UTC timestamp with milliseconds.
pub fn timestamp() -> String {
    let d = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = d.as_secs() as i64;
    let ms = d.subsec_millis();
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    // Civil-from-days (Howard Hinnant).
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let dd = doy - (153 * mp + 2) / 5 + 1;
    let mm = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mm <= 2 { y + 1 } else { y };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        y,
        mm,
        dd,
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60,
        ms
    )
}

/// The last `lines` lines of a file, read from the end so a large log is not
/// loaded just to show a handful of lines. Best effort: no file, no lines.
pub fn tail(path: &Path, lines: usize) -> Vec<String> {
    use std::io::{Read, Seek, SeekFrom};
    const WINDOW: u64 = 8 * 1024;
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(_) => return Vec::new(),
    };
    let size = file.metadata().map(|m| m.len()).unwrap_or(0);
    let start = size.saturating_sub(WINDOW);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut buffer = Vec::new();
    if file.take(WINDOW).read_to_end(&mut buffer).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&buffer);
    let mut collected: Vec<String> = text.lines().map(|line| line.to_string()).collect();
    // A window that starts mid-line leaves a partial first line; drop it.
    if start > 0 && !collected.is_empty() {
        collected.remove(0);
    }
    let skip = collected.len().saturating_sub(lines);
    collected.split_off(skip)
}

pub fn log(level: Level, msg: &str, fields: &[(&str, serde_json::Value)]) {
    if !enabled(level) {
        return;
    }
    let mut obj = serde_json::Map::new();
    obj.insert("ts".into(), timestamp().into());
    obj.insert("level".into(), level.name().into());
    obj.insert("msg".into(), msg.into());
    for (k, v) in fields {
        obj.insert((*k).into(), v.clone());
    }
    let line = serde_json::Value::Object(obj).to_string();
    match LOGGER.get() {
        Some(l) => l
            .out
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .write_line(&line),
        None => eprintln!("{}", line),
    }
}

#[macro_export]
macro_rules! log_at {
    ($lvl:expr, $msg:expr $(, $k:literal => $v:expr)* $(,)?) => {
        if $crate::log::enabled($lvl) {
            $crate::log::log($lvl, $msg, &[$(($k, serde_json::json!($v))),*]);
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> TempDir {
            let path = std::env::temp_dir().join(format!(
                "dbgw-log-{}-{:?}",
                name,
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            TempDir(path)
        }

        fn join(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn rotates_at_the_configured_size() {
        let dir = TempDir::new("rotate");
        let path = dir.join("gateway.log");
        // 40 bytes per line, 100 bytes per generation: the third line rotates.
        let mut sink = FileSink::open(&path, 100).unwrap();
        for n in 0..4 {
            sink.write_line(&format!("{:0>39}", n)).unwrap();
        }
        let backup = std::fs::read_to_string(dir.join("gateway.log.1")).unwrap();
        let current = std::fs::read_to_string(&path).unwrap();
        assert!(
            backup.contains(&format!("{:0>39}", 0)),
            "old lines move to the backup"
        );
        assert!(
            !current.contains(&format!("{:0>39}", 0)),
            "the active file restarted"
        );
        assert!(
            current.contains(&format!("{:0>39}", 3)),
            "new lines go to the active file"
        );
        assert!(
            current.len() <= 100,
            "the active file stays under the limit"
        );
    }

    #[test]
    fn repeated_rotation_keeps_one_generation() {
        let dir = TempDir::new("regenerate");
        let path = dir.join("gateway.log");
        let mut sink = FileSink::open(&path, 100).unwrap();
        for n in 0..12 {
            sink.write_line(&format!("{:0>39}", n)).unwrap();
        }
        let backup = std::fs::read_to_string(dir.join("gateway.log.1")).unwrap();
        let current = std::fs::read_to_string(&path).unwrap();
        // Two lines per generation: 12 lines leave 8 and 9 in the backup.
        assert!(backup.contains(&format!("{:0>39}", 8)));
        assert!(current.contains(&format!("{:0>39}", 11)));
        assert!(current.len() <= 100);
        assert!(dir.join("gateway.log.1").exists());
        assert!(
            !dir.join("gateway.log.2").exists(),
            "only one generation is kept"
        );
    }

    #[test]
    fn a_line_larger_than_the_limit_is_still_written() {
        let dir = TempDir::new("oversized");
        let path = dir.join("gateway.log");
        let mut sink = FileSink::open(&path, 16).unwrap();
        let line = "x".repeat(64);
        sink.write_line(&line).unwrap();
        sink.write_line(&line).unwrap();
        let current = std::fs::read_to_string(&path).unwrap();
        assert!(current.contains(&line));
    }

    #[test]
    fn zero_disables_rotation() {
        let dir = TempDir::new("unlimited");
        let path = dir.join("gateway.log");
        let mut sink = FileSink::open(&path, 0).unwrap();
        for n in 0..100 {
            sink.write_line(&format!("line {}", n)).unwrap();
        }
        assert!(!dir.join("gateway.log.1").exists());
        assert!(std::fs::metadata(&path).unwrap().len() > 500);
    }

    #[test]
    fn reopening_continues_the_existing_file() {
        let dir = TempDir::new("reopen");
        let path = dir.join("gateway.log");
        {
            let mut sink = FileSink::open(&path, 1_000).unwrap();
            sink.write_line("first").unwrap();
        }
        let mut sink = FileSink::open(&path, 1_000).unwrap();
        sink.write_line("second").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, "first\nsecond\n");
    }

    #[test]
    fn tail_returns_the_last_lines() {
        let dir = TempDir::new("tail");
        let path = dir.join("gateway.log");
        let mut sink = FileSink::open(&path, 0).unwrap();
        for n in 0..50 {
            sink.write_line(&format!("line {}", n)).unwrap();
        }
        let lines = tail(&path, 3);
        assert_eq!(lines, vec!["line 47", "line 48", "line 49"]);
        assert_eq!(tail(&path, 100).len(), 50);
        assert!(tail(&dir.join("missing.log"), 3).is_empty());
    }

    #[test]
    fn tail_survives_a_large_file() {
        let dir = TempDir::new("tail-large");
        let path = dir.join("gateway.log");
        let mut sink = FileSink::open(&path, 0).unwrap();
        for n in 0..2_000 {
            sink.write_line(&format!("{{\"n\":{},\"pad\":\"{}\"}}", n, "x".repeat(40)))
                .unwrap();
        }
        let lines = tail(&path, 2);
        assert_eq!(lines.len(), 2);
        assert!(lines[1].contains("\"n\":1999"), "{}", lines[1]);
        assert!(lines[0].starts_with('{'), "no partial line: {}", lines[0]);
    }

    #[test]
    fn a_missing_log_directory_is_created() {
        let dir = std::env::temp_dir().join("dbgw-log-parent-test");
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("nested").join("dbgateway.log");
        ensure_parent(&path);
        assert!(path.parent().unwrap().is_dir());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn timestamp_format() {
        let t = super::timestamp();
        assert_eq!(t.len(), 24);
        assert!(t.ends_with('Z'));
        assert_eq!(&t[4..5], "-");
    }
}
