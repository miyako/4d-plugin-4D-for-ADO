//! Canonical, backend-independent value representation.
//!
//! JSON encoding (externally tagged):
//!
//! | Variant     | JSON                                    |
//! |-------------|-----------------------------------------|
//! | Null        | `"null"`                                |
//! | Bool        | `{"bool": true}`                        |
//! | Int         | `{"int": -42}` (signed 64-bit)          |
//! | Decimal     | `{"decimal": "-123.4500"}` (exact text) |
//! | Float       | `{"float": 1.5}` or `{"float": "NaN"}`  |
//! | Text        | `{"text": "..."}` (UTF-8)               |
//! | Date        | `{"date": [2024, 1, 31]}`               |
//! | Time        | `{"time": [13, 45, 30, 123000000]}`     |
//! | Timestamp   | `{"timestamp": [y, mo, d, h, mi, s, ns]}` (no time zone) |
//! | Binary      | `{"binary": 0}` (index of a blob attached to the message) |
//! | Deferred    | `{"deferred": {"len": 123456, "binary": true}}` |

use serde::de::{self, Deserializer, Visitor};
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Date(pub i32, pub u8, pub u8);

/// Hour, minute, second, nanoseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Time(pub u8, pub u8, pub u8, pub u32);

/// Year, month, day, hour, minute, second, nanoseconds. Time-zone free: the
/// value is transported exactly as the database reported it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timestamp(pub i32, pub u8, pub u8, pub u8, pub u8, pub u8, pub u32);

impl Timestamp {
    pub fn date(&self) -> Date {
        Date(self.0, self.1, self.2)
    }
    pub fn time(&self) -> Time {
        Time(self.3, self.4, self.5, self.6)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deferred {
    pub len: u64,
    pub binary: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Decimal(String),
    Float(#[serde(with = "f64_json")] f64),
    Text(String),
    Date(Date),
    Time(Time),
    Timestamp(Timestamp),
    /// Index into the message's attached blobs.
    Binary(u32),
    /// Large value not sent inline; retrieve with `get_value`.
    Deferred(Deferred),
}

impl Value {
    pub fn kind_name(&self) -> &'static str {
        match self {
            Value::Null => "null",
            Value::Bool(_) => "bool",
            Value::Int(_) => "int",
            Value::Decimal(_) => "decimal",
            Value::Float(_) => "float",
            Value::Text(_) => "text",
            Value::Date(_) => "date",
            Value::Time(_) => "time",
            Value::Timestamp(_) => "timestamp",
            Value::Binary(_) => "binary",
            Value::Deferred(_) => "deferred",
        }
    }
}

pub fn is_valid_date(d: &Date) -> bool {
    let Date(y, m, day) = *d;
    if !(1..=12).contains(&m) || day == 0 {
        return false;
    }
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let dim = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if leap {
                29
            } else {
                28
            }
        }
    };
    day <= dim
}

pub fn is_valid_time(t: &Time) -> bool {
    t.0 < 24 && t.1 < 60 && t.2 < 61 && t.3 < 1_000_000_000
}

mod f64_json {
    use super::*;

    pub fn serialize<S: Serializer>(v: &f64, s: S) -> Result<S::Ok, S::Error> {
        if v.is_finite() {
            s.serialize_f64(*v)
        } else if v.is_nan() {
            s.serialize_str("NaN")
        } else if *v > 0.0 {
            s.serialize_str("Infinity")
        } else {
            s.serialize_str("-Infinity")
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = f64;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a number or NaN/Infinity/-Infinity")
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<f64, E> {
                Ok(v)
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<f64, E> {
                Ok(v as f64)
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<f64, E> {
                Ok(v as f64)
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<f64, E> {
                match v {
                    "NaN" => Ok(f64::NAN),
                    "Infinity" => Ok(f64::INFINITY),
                    "-Infinity" => Ok(f64::NEG_INFINITY),
                    _ => Err(E::custom("invalid float string")),
                }
            }
        }
        d.deserialize_any(V)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rt(v: &Value) -> Value {
        let s = serde_json::to_string(v).unwrap();
        serde_json::from_str(&s).unwrap()
    }

    #[test]
    fn json_encoding_is_stable() {
        assert_eq!(serde_json::to_string(&Value::Null).unwrap(), "\"null\"");
        assert_eq!(serde_json::to_string(&Value::Int(-42)).unwrap(), "{\"int\":-42}");
        assert_eq!(
            serde_json::to_string(&Value::Date(Date(2024, 1, 31))).unwrap(),
            "{\"date\":[2024,1,31]}"
        );
        assert_eq!(
            serde_json::to_string(&Value::Float(f64::NAN)).unwrap(),
            "{\"float\":\"NaN\"}"
        );
    }

    #[test]
    fn round_trips() {
        let vals = vec![
            Value::Null,
            Value::Bool(true),
            Value::Int(i64::MIN),
            Value::Int(i64::MAX),
            Value::Decimal("12345678901234567890.123456789".into()),
            Value::Float(0.1),
            Value::Float(f64::INFINITY),
            Value::Float(f64::NEG_INFINITY),
            Value::Text("日本語 😀 \u{0}".into()),
            Value::Time(Time(23, 59, 59, 999_999_999)),
            Value::Timestamp(Timestamp(1, 1, 1, 0, 0, 0, 0)),
            Value::Binary(3),
            Value::Deferred(Deferred { len: 10, binary: true }),
        ];
        for v in &vals {
            assert_eq!(&rt(v), v);
        }
        match rt(&Value::Float(f64::NAN)) {
            Value::Float(f) => assert!(f.is_nan()),
            _ => panic!(),
        }
    }

    #[test]
    fn date_validation() {
        assert!(is_valid_date(&Date(2024, 2, 29)));
        assert!(!is_valid_date(&Date(2023, 2, 29)));
        assert!(!is_valid_date(&Date(1900, 2, 29)));
        assert!(is_valid_date(&Date(2000, 2, 29)));
        assert!(!is_valid_date(&Date(2000, 13, 1)));
        assert!(!is_valid_date(&Date(2000, 0, 1)));
    }
}
