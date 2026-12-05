//! Conversion matrix from canonical values to the 4D getter types.
//! The normative table is docs/design.md §7; tests below mirror it.

use dbgw_protocol::value::{is_valid_date, Date, Time, Timestamp};
use dbgw_protocol::{ErrorCode, WireError};

/// Client-side value: like `dbgw_protocol::Value` with binary data owned.
#[derive(Debug, Clone, PartialEq)]
pub enum CVal {
    Null,
    Bool(bool),
    Int(i64),
    Decimal(String),
    Float(f64),
    Text(String),
    Date(Date),
    Time(Time),
    Timestamp(Timestamp),
    Bytes(Vec<u8>),
    /// Not yet transferred; `len` bytes, `binary` or text.
    Deferred { len: u64, binary: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Text,
    Integer,
    Longint,
    Real,
    Date,
    Time,
    Blob,
    Picture,
}

impl Target {
    pub fn name(self) -> &'static str {
        match self {
            Target::Text => "Text",
            Target::Integer => "Integer",
            Target::Longint => "Longint",
            Target::Real => "Real",
            Target::Date => "Date",
            Target::Time => "Time",
            Target::Blob => "Blob",
            Target::Picture => "Picture",
        }
    }
}

pub fn conv_err(v: &CVal, t: Target) -> WireError {
    WireError::new(
        ErrorCode::Conversion,
        format!("cannot convert a {} value to {}", kind(v), t.name()),
    )
}

pub fn kind(v: &CVal) -> &'static str {
    match v {
        CVal::Null => "NULL",
        CVal::Bool(_) => "boolean",
        CVal::Int(_) => "integer",
        CVal::Decimal(_) => "decimal",
        CVal::Float(_) => "floating-point",
        CVal::Text(_) => "text",
        CVal::Date(_) => "date",
        CVal::Time(_) => "time",
        CVal::Timestamp(_) => "timestamp",
        CVal::Bytes(_) => "binary",
        CVal::Deferred { .. } => "deferred",
    }
}

fn frac(ns: u32) -> String {
    if ns == 0 {
        String::new()
    } else {
        let s = format!(".{:09}", ns);
        s.trim_end_matches('0').to_string()
    }
}

pub fn format_float(f: f64) -> String {
    if f.is_nan() {
        "NaN".into()
    } else if f.is_infinite() {
        if f > 0.0 { "Infinity".into() } else { "-Infinity".into() }
    } else {
        format!("{}", f)
    }
}

/// Text / String getters.
pub fn to_text(v: &CVal) -> Result<String, WireError> {
    Ok(match v {
        CVal::Null => String::new(),
        CVal::Bool(b) => if *b { "True" } else { "False" }.into(),
        CVal::Int(i) => i.to_string(),
        CVal::Decimal(s) => s.clone(),
        CVal::Float(f) => format_float(*f),
        CVal::Text(s) => s.clone(),
        CVal::Date(d) => format!("{:04}-{:02}-{:02}", d.0, d.1, d.2),
        CVal::Time(t) => format!("{:02}:{:02}:{:02}{}", t.0, t.1, t.2, frac(t.3)),
        CVal::Timestamp(t) => format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}{}",
            t.0, t.1, t.2, t.3, t.4, t.5, frac(t.6)
        ),
        CVal::Bytes(_) | CVal::Deferred { .. } => return Err(conv_err(v, Target::Text)),
    })
}

fn round_half_away(f: f64) -> f64 {
    f.round()
}

fn parse_number(s: &str) -> Option<f64> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    // Accept plain decimal notation (and exponents); reject inf/nan words.
    if !t.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.' | b'e' | b'E')) {
        return None;
    }
    t.parse::<f64>().ok().filter(|f| f.is_finite())
}

/// Integer (16-bit) and Longint (32-bit) getters.
pub fn to_int(v: &CVal, t: Target) -> Result<i64, WireError> {
    let (min, max) = match t {
        Target::Integer => (i16::MIN as i64, i16::MAX as i64),
        _ => (i32::MIN as i64, i32::MAX as i64),
    };
    let i: i64 = match v {
        CVal::Null => 0,
        CVal::Bool(b) => *b as i64,
        CVal::Int(i) => *i,
        CVal::Decimal(s) | CVal::Text(s) => {
            let t2 = s.trim();
            match t2.parse::<i64>() {
                Ok(i) => i,
                Err(_) => {
                    let f = parse_number(t2).ok_or_else(|| conv_err(v, t))?;
                    let r = round_half_away(f);
                    if r < min as f64 || r > max as f64 {
                        return Err(overflow(v, t));
                    }
                    r as i64
                }
            }
        }
        CVal::Float(f) => {
            if !f.is_finite() {
                return Err(conv_err(v, t));
            }
            let r = round_half_away(*f);
            if r < min as f64 || r > max as f64 {
                return Err(overflow(v, t));
            }
            r as i64
        }
        _ => return Err(conv_err(v, t)),
    };
    if i < min || i > max {
        return Err(overflow(v, t));
    }
    Ok(i)
}

fn overflow(v: &CVal, t: Target) -> WireError {
    let shown = match v {
        CVal::Text(s) | CVal::Decimal(s) => s.chars().take(40).collect(),
        CVal::Int(i) => i.to_string(),
        CVal::Float(f) => format_float(*f),
        _ => kind(v).to_string(),
    };
    WireError::new(ErrorCode::Overflow, format!("value {} does not fit in a 4D {}", shown, t.name()))
}

pub fn to_real(v: &CVal) -> Result<f64, WireError> {
    Ok(match v {
        CVal::Null => 0.0,
        CVal::Bool(b) => *b as i64 as f64,
        CVal::Int(i) => *i as f64,
        CVal::Float(f) => *f,
        CVal::Decimal(s) | CVal::Text(s) => parse_number(s).ok_or_else(|| conv_err(v, Target::Real))?,
        _ => return Err(conv_err(v, Target::Real)),
    })
}

/// Returns `None` for the empty 4D date (`!00-00-00!`).
pub fn to_date(v: &CVal) -> Result<Option<Date>, WireError> {
    let d = match v {
        CVal::Null => return Ok(None),
        CVal::Date(d) => *d,
        CVal::Timestamp(t) => t.date(),
        CVal::Text(s) => parse_date_text(s).ok_or_else(|| conv_err(v, Target::Date))?,
        _ => return Err(conv_err(v, Target::Date)),
    };
    if !is_valid_date(&d) || d.0 < 1 || d.0 > 9999 {
        return Err(WireError::new(
            ErrorCode::Conversion,
            format!("date {:04}-{:02}-{:02} is outside the range supported by 4D", d.0, d.1, d.2),
        ));
    }
    Ok(Some(d))
}

fn parse_date_text(s: &str) -> Option<Date> {
    let s = s.trim();
    let date_part = s.split([' ', 'T']).next()?;
    let mut it = date_part.split('-');
    let y: i32 = it.next()?.parse().ok()?;
    let m: u8 = it.next()?.parse().ok()?;
    let d: u8 = it.next()?.parse().ok()?;
    if it.next().is_some() || date_part.len() != 10 {
        return None;
    }
    let dt = Date(y, m, d);
    if is_valid_date(&dt) { Some(dt) } else { None }
}

/// Seconds since midnight; fractions are truncated.
pub fn to_time(v: &CVal) -> Result<i32, WireError> {
    let t = match v {
        CVal::Null => return Ok(0),
        CVal::Time(t) => *t,
        CVal::Timestamp(ts) => ts.time(),
        CVal::Text(s) => {
            let s = s.trim();
            let tp = if s.len() > 10 && (s.as_bytes()[10] == b' ' || s.as_bytes()[10] == b'T') && parse_date_text(&s[..10]).is_some() {
                &s[11..]
            } else {
                s
            };
            parse_time(tp).ok_or_else(|| conv_err(v, Target::Time))?
        }
        _ => return Err(conv_err(v, Target::Time)),
    };
    Ok(t.0 as i32 * 3600 + t.1 as i32 * 60 + t.2 as i32)
}

fn parse_time(s: &str) -> Option<Time> {
    let (hms, f) = match s.split_once('.') {
        Some((a, b)) => (a, Some(b)),
        None => (s, None),
    };
    let mut it = hms.split(':');
    let h: u8 = it.next()?.parse().ok()?;
    let m: u8 = it.next()?.parse().ok()?;
    let sec: u8 = it.next().map(|x| x.parse().ok()).unwrap_or(Some(0))?;
    if it.next().is_some() {
        return None;
    }
    if let Some(f) = f {
        if f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
    }
    let t = Time(h, m, sec, 0);
    if dbgw_protocol::value::is_valid_time(&t) { Some(t) } else { None }
}

pub fn to_bytes(v: &CVal, t: Target) -> Result<Vec<u8>, WireError> {
    match (v, t) {
        (CVal::Null, _) => Ok(Vec::new()),
        (CVal::Bytes(b), _) => Ok(b.clone()),
        (CVal::Text(s), Target::Blob) => Ok(s.as_bytes().to_vec()),
        _ => Err(conv_err(v, t)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_matrix() {
        assert_eq!(to_text(&CVal::Null).unwrap(), "");
        assert_eq!(to_text(&CVal::Bool(true)).unwrap(), "True");
        assert_eq!(to_text(&CVal::Int(-5)).unwrap(), "-5");
        assert_eq!(to_text(&CVal::Float(0.1)).unwrap(), "0.1");
        assert_eq!(to_text(&CVal::Float(1e21)).unwrap(), "1000000000000000000000");
        assert_eq!(to_text(&CVal::Date(Date(2024, 2, 9))).unwrap(), "2024-02-09");
        assert_eq!(to_text(&CVal::Time(Time(1, 2, 3, 500_000_000))).unwrap(), "01:02:03.5");
        assert_eq!(
            to_text(&CVal::Timestamp(Timestamp(2024, 1, 2, 3, 4, 5, 0))).unwrap(),
            "2024-01-02 03:04:05"
        );
        assert!(to_text(&CVal::Bytes(vec![1])).is_err());
        assert_eq!(to_text(&CVal::Text("日本😀".into())).unwrap(), "日本😀");
    }

    #[test]
    fn integer_matrix() {
        assert_eq!(to_int(&CVal::Int(32767), Target::Integer).unwrap(), 32767);
        assert_eq!(to_int(&CVal::Int(32768), Target::Integer).unwrap_err().code, 1013);
        assert_eq!(to_int(&CVal::Int(-32768), Target::Integer).unwrap(), -32768);
        assert_eq!(to_int(&CVal::Int(i32::MAX as i64 + 1), Target::Longint).unwrap_err().code, 1013);
        assert_eq!(to_int(&CVal::Float(2.5), Target::Longint).unwrap(), 3);
        assert_eq!(to_int(&CVal::Float(-2.5), Target::Longint).unwrap(), -3);
        assert_eq!(to_int(&CVal::Decimal("12.49".into()), Target::Longint).unwrap(), 12);
        assert_eq!(to_int(&CVal::Text(" 42 ".into()), Target::Longint).unwrap(), 42);
        assert_eq!(to_int(&CVal::Text("x".into()), Target::Longint).unwrap_err().code, 1012);
        assert_eq!(to_int(&CVal::Text("inf".into()), Target::Longint).unwrap_err().code, 1012);
        assert_eq!(to_int(&CVal::Float(f64::NAN), Target::Longint).unwrap_err().code, 1012);
        assert_eq!(to_int(&CVal::Bool(true), Target::Integer).unwrap(), 1);
        assert_eq!(to_int(&CVal::Null, Target::Integer).unwrap(), 0);
        assert!(to_int(&CVal::Date(Date(2000, 1, 1)), Target::Integer).is_err());
        assert_eq!(to_int(&CVal::Decimal("99999999999999999999".into()), Target::Longint).unwrap_err().code, 1013);
    }

    #[test]
    fn real_matrix() {
        assert_eq!(to_real(&CVal::Decimal("1.25".into())).unwrap(), 1.25);
        assert_eq!(to_real(&CVal::Int(7)).unwrap(), 7.0);
        assert!(to_real(&CVal::Text("abc".into())).is_err());
        assert!(to_real(&CVal::Bytes(vec![])).is_err());
    }

    #[test]
    fn date_time_matrix() {
        assert_eq!(to_date(&CVal::Text("2024-02-29".into())).unwrap(), Some(Date(2024, 2, 29)));
        assert_eq!(to_date(&CVal::Text("2024-02-29 10:00:00".into())).unwrap(), Some(Date(2024, 2, 29)));
        assert!(to_date(&CVal::Text("2023-02-29".into())).is_err());
        assert_eq!(to_date(&CVal::Null).unwrap(), None);
        assert_eq!(
            to_date(&CVal::Timestamp(Timestamp(1999, 12, 31, 23, 0, 0, 0))).unwrap(),
            Some(Date(1999, 12, 31))
        );
        assert!(to_date(&CVal::Date(Date(0, 1, 1))).is_err());
        assert_eq!(to_time(&CVal::Time(Time(1, 1, 1, 999))).unwrap(), 3661);
        assert_eq!(to_time(&CVal::Text("2024-01-01 12:00:30.5".into())).unwrap(), 43230);
        assert_eq!(to_time(&CVal::Text("08:30".into())).unwrap(), 30600);
        assert!(to_time(&CVal::Int(5)).is_err());
    }

    #[test]
    fn binary_matrix() {
        assert_eq!(to_bytes(&CVal::Bytes(vec![0, 1]), Target::Picture).unwrap(), vec![0, 1]);
        assert_eq!(to_bytes(&CVal::Text("é".into()), Target::Blob).unwrap(), vec![0xC3, 0xA9]);
        assert!(to_bytes(&CVal::Text("é".into()), Target::Picture).is_err());
        assert!(to_bytes(&CVal::Int(1), Target::Blob).is_err());
    }
}
