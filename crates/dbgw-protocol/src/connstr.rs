//! Connection-string handling for `DBGateway_Connect(host; connStr)`.
//!
//! The string is a `;`-separated list of `key=value` attributes as used by
//! ODBC and ADO/OLE DB. Values may be wrapped in `{...}` (ODBC), `"..."` or
//! `'...'` (OLE DB); the closing delimiter is escaped by doubling it.
//!
//! Attributes whose key starts with `DBGW_` (case-insensitive) configure the
//! gateway and the plugin. They are removed before the string reaches the
//! database backend. Every other attribute is forwarded byte-for-byte, in the
//! original order; unknown native attributes are never rewritten.

use std::collections::BTreeMap;

pub const PREFIX: &str = "DBGW_";

/// Gateway attributes understood by this version. Keys are compared
/// case-insensitively. Unknown `DBGW_*` keys are rejected so that typos do not
/// silently change behaviour.
pub const KNOWN_KEYS: &[&str] = &[
    "DBGW_Backend",
    "DBGW_LoginTimeout",
    "DBGW_CommandTimeout",
    "DBGW_AppName",
    "DBGW_NullPolicy",
    "DBGW_FetchRows",
    "DBGW_GatewayToken",
    "DBGW_GatewayTLS",
    "DBGW_GatewayCA",
    "DBGW_GatewayServerName",
    "DBGW_ClientCert",
    "DBGW_ClientKey",
    "DBGW_ConnectTimeout",
    "DBGW_NetworkTimeout",
];

/// Keys whose values are secrets and must never be logged.
pub const SECRET_KEYS: &[&str] = &[
    "pwd",
    "password",
    "dbgw_gatewaytoken",
    "token",
    "accesstoken",
    "access token",
    "secret",
    "clientsecret",
    "jet oledb:database password",
    "authentication key",
    "key",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    /// Raw text of the segment, without the trailing separator.
    pub raw: String,
    /// Trimmed key, if the segment contains `=`.
    pub key: Option<String>,
    /// Unquoted value.
    pub value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError(pub String);

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Split into segments. Quote-aware: separators inside quoted values are kept.
pub fn parse(s: &str) -> Result<Vec<Segment>, ParseError> {
    let chars: Vec<char> = s.chars().collect();
    let n = chars.len();
    let mut segs = Vec::new();
    let mut i = 0;
    loop {
        let start = i;
        // key
        while i < n && chars[i] != '=' && chars[i] != ';' {
            i += 1;
        }
        if i >= n || chars[i] == ';' {
            let raw: String = chars[start..i].iter().collect();
            segs.push(Segment { raw, key: None, value: None });
            if i >= n {
                break;
            }
            i += 1;
            continue;
        }
        let key: String = chars[start..i].iter().collect::<String>().trim().to_string();
        i += 1; // '='
        // skip leading spaces of value
        let mut j = i;
        while j < n && chars[j] == ' ' {
            j += 1;
        }
        let value;
        if j < n && (chars[j] == '{' || chars[j] == '"' || chars[j] == '\'') {
            let close = if chars[j] == '{' { '}' } else { chars[j] };
            let qstart = j;
            j += 1;
            let mut v = String::new();
            loop {
                if j >= n {
                    return Err(ParseError(format!(
                        "unterminated quoted value for attribute '{}' at character {}",
                        key, qstart
                    )));
                }
                if chars[j] == close {
                    if j + 1 < n && chars[j + 1] == close {
                        v.push(close);
                        j += 2;
                        continue;
                    }
                    j += 1;
                    break;
                }
                v.push(chars[j]);
                j += 1;
            }
            // allow trailing spaces before ';'
            while j < n && chars[j] == ' ' {
                j += 1;
            }
            if j < n && chars[j] != ';' {
                return Err(ParseError(format!(
                    "unexpected text after quoted value of attribute '{}' at character {}",
                    key, j
                )));
            }
            value = v;
        } else {
            while j < n && chars[j] != ';' {
                j += 1;
            }
            value = chars[i..j].iter().collect::<String>().trim().to_string();
        }
        let raw: String = chars[start..j].iter().collect();
        segs.push(Segment { raw, key: Some(key), value: Some(value) });
        if j >= n {
            break;
        }
        i = j + 1;
    }
    Ok(segs)
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Split {
    /// Native connection string (all non-`DBGW_` segments, verbatim).
    pub native: String,
    /// `DBGW_*` attributes, keyed by canonical (KNOWN_KEYS) spelling.
    pub gateway: BTreeMap<String, String>,
    /// Lower-cased keys of the native attributes.
    pub native_keys: Vec<String>,
}

impl Split {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.gateway.get(key).map(|s| s.as_str())
    }
}

pub fn split(s: &str) -> Result<Split, ParseError> {
    let segs = parse(s)?;
    let mut native_parts = Vec::new();
    let mut out = Split::default();
    for seg in segs {
        match &seg.key {
            Some(k) if k.len() >= PREFIX.len() && k[..PREFIX.len()].eq_ignore_ascii_case(PREFIX) => {
                let canon = KNOWN_KEYS
                    .iter()
                    .find(|kk| kk.eq_ignore_ascii_case(k))
                    .ok_or_else(|| ParseError(format!("unknown gateway attribute '{}'", k)))?;
                if out.gateway.contains_key(*canon) {
                    return Err(ParseError(format!("duplicate gateway attribute '{}'", canon)));
                }
                out.gateway.insert(canon.to_string(), seg.value.clone().unwrap_or_default());
            }
            _ => {
                if let Some(k) = &seg.key {
                    out.native_keys.push(k.to_ascii_lowercase());
                }
                native_parts.push(seg.raw);
            }
        }
    }
    out.native = native_parts.join(";");
    Ok(out)
}

/// Legacy backend selection rule (docs/design.md §3):
/// explicit `DBGW_Backend` wins; otherwise a `Provider=` attribute selects
/// ADO (the historical product's access path); otherwise ODBC.
pub fn select_backend(split: &Split) -> Result<String, ParseError> {
    if let Some(b) = split.get("DBGW_Backend") {
        let b = b.trim().to_ascii_lowercase();
        return match b.as_str() {
            "odbc" | "oledb" | "ado" => Ok(b),
            "auto" | "" => Ok(auto_backend(split)),
            _ => Err(ParseError(format!("unknown backend '{}' (expected odbc, oledb, ado or auto)", b))),
        };
    }
    Ok(auto_backend(split))
}

fn auto_backend(split: &Split) -> String {
    if split.native_keys.iter().any(|k| k == "provider") {
        "ado".into()
    } else {
        "odbc".into()
    }
}

/// Redact secret values for logs and diagnostics.
pub fn redact(s: &str) -> String {
    match parse(s) {
        Ok(segs) => segs
            .iter()
            .map(|seg| match &seg.key {
                Some(k) if SECRET_KEYS.iter().any(|sk| sk.eq_ignore_ascii_case(k.trim())) => format!("{}=***", k),
                _ => seg.raw.clone(),
            })
            .collect::<Vec<_>>()
            .join(";"),
        Err(_) => "<unparseable connection string redacted>".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_gateway_attributes() {
        let s = split("DSN=Sales;UID=bob;DBGW_Backend=odbc;PWD={a;b}};c};dbgw_commandtimeout=30").unwrap();
        assert_eq!(s.native, "DSN=Sales;UID=bob;PWD={a;b}};c}");
        assert_eq!(s.get("DBGW_Backend"), Some("odbc"));
        assert_eq!(s.get("DBGW_CommandTimeout"), Some("30"));
        assert_eq!(select_backend(&s).unwrap(), "odbc");
    }

    #[test]
    fn native_string_untouched_without_gateway_keys() {
        for cs in [
            "Driver={SQLite3};Database=/tmp/x.db;",
            "Provider=Microsoft.ACE.OLEDB.12.0;Data Source=\"C:\\a;b.accdb\";Persist Security Info=False",
            "DSN=x",
            "",
            "weird;;format",
        ] {
            assert_eq!(split(cs).unwrap().native, cs, "{}", cs);
        }
    }

    #[test]
    fn quoted_values() {
        let segs = parse("A={x}}y};B=\"p\"\"q\";C='r;s'").unwrap();
        assert_eq!(segs[0].value.as_deref(), Some("x}y"));
        assert_eq!(segs[1].value.as_deref(), Some("p\"q"));
        assert_eq!(segs[2].value.as_deref(), Some("r;s"));
        assert!(parse("A={x").is_err());
        assert!(parse("A={x}z").is_err());
    }

    #[test]
    fn legacy_backend_rule() {
        assert_eq!(select_backend(&split("Provider=SQLOLEDB;Data Source=x").unwrap()).unwrap(), "ado");
        assert_eq!(select_backend(&split("DSN=x").unwrap()).unwrap(), "odbc");
        assert_eq!(select_backend(&split("Provider=SQLOLEDB;DBGW_Backend=oledb").unwrap()).unwrap(), "oledb");
        assert_eq!(select_backend(&split("Provider=x;DBGW_Backend=auto").unwrap()).unwrap(), "ado");
        assert!(select_backend(&split("DBGW_Backend=jdbc").unwrap()).is_err());
    }

    #[test]
    fn unknown_and_duplicate_gateway_keys_rejected() {
        assert!(split("DBGW_Backnd=odbc").is_err());
        assert!(split("DBGW_Backend=odbc;DBGW_BACKEND=ado").is_err());
    }

    #[test]
    fn unicode() {
        let s = split("DSN=販売;UID=ユーザー😀;DBGW_AppName=アプリ").unwrap();
        assert_eq!(s.native, "DSN=販売;UID=ユーザー😀");
        assert_eq!(s.get("DBGW_AppName"), Some("アプリ"));
    }

    #[test]
    fn redaction() {
        assert_eq!(redact("DSN=a;PWD=secret;Uid=u"), "DSN=a;PWD=***;Uid=u");
        assert_eq!(redact("Password = {x;y};DBGW_GatewayToken=t"), "Password=***;DBGW_GatewayToken=***");
        assert!(!redact("pwd={unterminated").contains("unterminated"));
    }
}
