//! Minimal structured logger writing JSON lines.
//!
//! Callers must never pass secrets; connection strings go through
//! `dbgw_protocol::connstr::redact` and parameter values are never logged.

use std::io::Write;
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

struct Logger {
    level: Level,
    out: Mutex<Box<dyn Write + Send>>,
}

static LOGGER: OnceLock<Logger> = OnceLock::new();

pub fn init(level: Level, file: Option<&str>) -> Result<(), String> {
    let out: Box<dyn Write + Send> = match file {
        Some(f) if !f.is_empty() => Box::new(
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(f)
                .map_err(|e| format!("cannot open log file {}: {}", f, e))?,
        ),
        _ => Box::new(std::io::stderr()),
    };
    let _ = LOGGER.set(Logger { level, out: Mutex::new(out) });
    Ok(())
}

pub fn enabled(level: Level) -> bool {
    LOGGER.get().map(|l| level <= l.level).unwrap_or(level <= Level::Warn)
}

/// RFC 3339 UTC timestamp with milliseconds.
pub fn timestamp() -> String {
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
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
        Some(l) => {
            let mut o = l.out.lock().unwrap_or_else(|p| p.into_inner());
            let _ = writeln!(o, "{}", line);
            let _ = o.flush();
        }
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
    #[test]
    fn timestamp_format() {
        let t = super::timestamp();
        assert_eq!(t.len(), 24);
        assert!(t.ends_with('Z'));
        assert_eq!(&t[4..5], "-");
    }
}
