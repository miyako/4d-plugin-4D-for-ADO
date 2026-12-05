//! SQL-aware scanner for legacy `%n` parameter tags.
//!
//! Baseline lexical grammar (see docs/design.md §5):
//!
//! * `'...'` string literal, `''` is an escaped quote;
//! * `"..."` quoted identifier, `""` is an escaped quote;
//! * `[...]` bracketed identifier (SQL Server / Access), `]]` escapes `]`;
//! * `` `...` `` backtick identifier (MySQL), ` `` ` escapes a backtick;
//! * `-- ...` line comment up to end of line;
//! * `/* ... */` block comment (non-nesting unless the dialect says so);
//! * optional backslash escapes inside string literals (MySQL dialect).
//!
//! Outside those regions `%` followed by one or more ASCII digits is a tag.
//! `%` followed by anything else is left untouched (e.g. modulo with a space).
//! Every tag occurrence becomes a native `?` marker; the returned list maps
//! marker positions to tag numbers, so a tag used twice is bound twice.

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dialect {
    pub backslash_escapes: bool,
    pub bracket_identifiers: bool,
    pub backtick_identifiers: bool,
    pub nested_block_comments: bool,
}

impl Default for Dialect {
    fn default() -> Self {
        Dialect {
            backslash_escapes: false,
            bracket_identifiers: true,
            backtick_identifiers: true,
            nested_block_comments: false,
        }
    }
}

pub const MAX_TAG: u32 = 32767;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TagError {
    /// A `%` tag with an invalid number (zero, leading zero, too large).
    Malformed { offset: usize, text: String },
    /// A quoted region or block comment that is never closed.
    Unterminated { offset: usize, what: &'static str },
    /// A native `?` marker in code while tags are in use.
    NativeMarker { offset: usize },
}

impl fmt::Display for TagError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TagError::Malformed { offset, text } => {
                write!(f, "malformed parameter tag '{}' at character {}", text, offset)
            }
            TagError::Unterminated { offset, what } => {
                write!(f, "unterminated {} starting at character {}", what, offset)
            }
            TagError::NativeMarker { offset } => write!(
                f,
                "native '?' parameter marker at character {} cannot be mixed with %n tags",
                offset
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scanned {
    /// SQL with each tag replaced by `?`.
    pub sql: String,
    /// Tag number for each `?`, in order.
    pub markers: Vec<u32>,
    /// Character offsets of native `?` markers found in code regions.
    pub native_markers: Vec<usize>,
}

impl Scanned {
    pub fn has_tags(&self) -> bool {
        !self.markers.is_empty()
    }
}

/// Scan `sql`. Native `?` markers are reported in `native_markers` but are not
/// an error here; see [`check_for_binding`].
pub fn scan(sql: &str, d: &Dialect) -> Result<Scanned, TagError> {
    let chars: Vec<char> = sql.chars().collect();
    let n = chars.len();
    let mut out = String::with_capacity(sql.len());
    let mut markers = Vec::new();
    let mut native = Vec::new();
    let mut i = 0;

    // Copy a quoted region delimited by `close`, where a doubled `close`
    // escapes it. Returns the index after the closing delimiter.
    let quoted = |i: usize, close: char, what: &'static str, bs: bool, out: &mut String| -> Result<usize, TagError> {
        let start = i;
        out.push(chars[i]);
        let mut j = i + 1;
        while j < n {
            let c = chars[j];
            if bs && c == '\\' && j + 1 < n {
                out.push(c);
                out.push(chars[j + 1]);
                j += 2;
                continue;
            }
            out.push(c);
            j += 1;
            if c == close {
                if j < n && chars[j] == close {
                    out.push(close);
                    j += 1;
                    continue;
                }
                return Ok(j);
            }
        }
        Err(TagError::Unterminated { offset: start, what })
    };

    while i < n {
        let c = chars[i];
        match c {
            '\'' => i = quoted(i, '\'', "string literal", d.backslash_escapes, &mut out)?,
            '"' => i = quoted(i, '"', "quoted identifier", false, &mut out)?,
            '[' if d.bracket_identifiers => i = quoted(i, ']', "bracketed identifier", false, &mut out)?,
            '`' if d.backtick_identifiers => i = quoted(i, '`', "backtick identifier", false, &mut out)?,
            '-' if i + 1 < n && chars[i + 1] == '-' => {
                while i < n && chars[i] != '\n' {
                    out.push(chars[i]);
                    i += 1;
                }
            }
            '/' if i + 1 < n && chars[i + 1] == '*' => {
                let start = i;
                let mut depth = 0usize;
                loop {
                    if i >= n {
                        return Err(TagError::Unterminated { offset: start, what: "block comment" });
                    }
                    if i + 1 < n && chars[i] == '/' && chars[i + 1] == '*' && (depth == 0 || d.nested_block_comments) {
                        depth += 1;
                        out.push_str("/*");
                        i += 2;
                    } else if i + 1 < n && chars[i] == '*' && chars[i + 1] == '/' {
                        depth -= 1;
                        out.push_str("*/");
                        i += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        out.push(chars[i]);
                        i += 1;
                    }
                }
            }
            '%' if i + 1 < n && chars[i + 1].is_ascii_digit() => {
                let start = i;
                let mut j = i + 1;
                while j < n && chars[j].is_ascii_digit() {
                    j += 1;
                }
                let digits: String = chars[i + 1..j].iter().collect();
                let text: String = chars[start..j].iter().collect();
                let num = if digits.starts_with('0') { None } else { digits.parse::<u32>().ok() };
                match num {
                    Some(v) if (1..=MAX_TAG).contains(&v) => {
                        markers.push(v);
                        out.push('?');
                    }
                    _ => return Err(TagError::Malformed { offset: start, text }),
                }
                i = j;
            }
            '?' => {
                native.push(i);
                out.push('?');
                i += 1;
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    Ok(Scanned { sql: out, markers, native_markers: native })
}

/// Validate a scan result for binding with the given registered tags.
/// Returns the first missing tag, if any.
pub fn first_missing(scanned: &Scanned, has_tag: impl Fn(u32) -> bool) -> Option<u32> {
    scanned.markers.iter().copied().find(|t| !has_tag(*t))
}

/// Native markers cannot be combined with tags: the bind order would be ambiguous.
pub fn check_for_binding(scanned: &Scanned) -> Result<(), TagError> {
    if scanned.has_tags() {
        if let Some(&offset) = scanned.native_markers.first() {
            return Err(TagError::NativeMarker { offset });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(sql: &str) -> Scanned {
        scan(sql, &Dialect::default()).unwrap()
    }

    #[test]
    fn simple_tags() {
        let r = s("SELECT * FROM t WHERE a = %1 AND b = %2");
        assert_eq!(r.sql, "SELECT * FROM t WHERE a = ? AND b = ?");
        assert_eq!(r.markers, vec![1, 2]);
    }

    #[test]
    fn repeated_and_out_of_order() {
        let r = s("x=%2 or y=%1 or z=%2");
        assert_eq!(r.markers, vec![2, 1, 2]);
        assert_eq!(r.sql, "x=? or y=? or z=?");
    }

    #[test]
    fn multi_digit() {
        let r = s("%10,%1");
        assert_eq!(r.markers, vec![10, 1]);
    }

    #[test]
    fn ignored_in_literals_identifiers_comments() {
        let sql = "SELECT '%1', 'it''s %2', \"col%3\", \"a\"\"%4\", [x%5], [a]]%6], `b%7` -- %8\n/* %9 */ FROM t WHERE c = %1";
        let r = s(sql);
        assert_eq!(r.markers, vec![1]);
        assert!(r.sql.ends_with("WHERE c = ?"));
        assert!(r.sql.contains("'%1'"));
        assert!(r.sql.contains("-- %8\n"));
    }

    #[test]
    fn like_patterns_and_modulo_are_untouched() {
        let r = s("SELECT a % 2 FROM t WHERE n LIKE 'abc%' AND m LIKE %1");
        assert_eq!(r.sql, "SELECT a % 2 FROM t WHERE n LIKE 'abc%' AND m LIKE ?");
        assert_eq!(r.markers, vec![1]);
        let r = s("100%");
        assert_eq!(r.sql, "100%");
    }

    #[test]
    fn malformed_tags() {
        for bad in ["%0", "%01", "%99999999999", "%32768"] {
            assert!(matches!(scan(bad, &Dialect::default()), Err(TagError::Malformed { .. })), "{}", bad);
        }
        assert!(scan("%32767", &Dialect::default()).is_ok());
    }

    #[test]
    fn unterminated() {
        assert!(matches!(scan("select 'abc", &Dialect::default()), Err(TagError::Unterminated { .. })));
        assert!(matches!(scan("select /* abc", &Dialect::default()), Err(TagError::Unterminated { .. })));
        assert!(matches!(scan("select \"abc", &Dialect::default()), Err(TagError::Unterminated { .. })));
    }

    #[test]
    fn backslash_dialect() {
        let d = Dialect { backslash_escapes: true, ..Dialect::default() };
        let r = scan(r"select 'a\'%1' , %2", &d).unwrap();
        assert_eq!(r.markers, vec![2]);
        // Without backslash escapes the same text is a string 'a\' followed by %1 then an unterminated quote.
        assert!(scan(r"select 'a\'%1' , %2", &Dialect::default()).is_err());
    }

    #[test]
    fn nested_comments() {
        let d = Dialect { nested_block_comments: true, ..Dialect::default() };
        let r = scan("/* a /* %1 */ %2 */ %3", &d).unwrap();
        assert_eq!(r.markers, vec![3]);
        let r = scan("/* a /* %1 */ %2 */ %3", &Dialect::default());
        // Non-nesting: the comment ends at the first */, %2 is code, then "*/" is code.
        assert_eq!(r.unwrap().markers, vec![2, 3]);
    }

    #[test]
    fn unicode_preserved() {
        let r = s("SELECT \"名前😀\" FROM 表 WHERE 列 = %1 AND x = 'é%2'");
        assert_eq!(r.sql, "SELECT \"名前😀\" FROM 表 WHERE 列 = ? AND x = 'é%2'");
        assert_eq!(r.markers, vec![1]);
    }

    #[test]
    fn native_markers() {
        let r = s("select ? , %1, '?'");
        assert_eq!(r.native_markers, vec![7]);
        assert!(matches!(check_for_binding(&r), Err(TagError::NativeMarker { offset: 7 })));
        let r = s("select ?");
        assert!(check_for_binding(&r).is_ok());
    }

    #[test]
    fn missing() {
        let r = s("%1 %2 %3");
        assert_eq!(first_missing(&r, |t| t != 2), Some(2));
        assert_eq!(first_missing(&r, |_| true), None);
    }

    #[test]
    fn injection_payload_stays_in_value() {
        // The scanner never sees values; a payload can only arrive through binding.
        let r = s("SELECT * FROM users WHERE name = %1");
        assert_eq!(r.sql, "SELECT * FROM users WHERE name = ?");
    }
}
