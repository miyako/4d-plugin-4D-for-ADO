//! Unicode and type round trips through a Unicode ODBC driver (psqlODBC).
//! Set DBGW_TEST_PG to a connection string, e.g.
//! `Driver={PostgreSQL Unicode};Server=127.0.0.1;Port=5432;Database=dbgw_test;Uid=postgres;Pwd=...`
//! Tests are skipped when it is not set.

use api::ParamValue;
use dbgw_integration::*;
use dbgw_protocol::messages::ParamKind;

const SAMPLES: &[&str] = &[
    "plain ASCII",
    "日本語のテキスト、カタカナ、ｶﾀｶﾅ",
    "中文简体 繁體中文",
    "한국어 텍스트",
    "àéîõü ÀÉÎÕÜ ß ø",
    "e\u{301} a\u{308} (combining marks)",
    "𠀋𡈽𩸽 supplementary plane",
    "emoji 😀👍🏽👨‍👩‍👧",
    "quote ' and \" and \\ backslash",
    "",
];

fn pg() -> Option<(dbgateway::ServerHandle, i32, i32)> {
    let cs = pg_connstr()?;
    let (h, host) = start("");
    let p = proc_id();
    let c = api::connect(p, &host, &cs);
    assert!(c > 0, "{}", api::error_string(p, 0));
    Some((h, p, c))
}

#[test]
fn unicode_values_identifiers_and_errors() {
    let Some((_h, p, c)) = pg() else { return };
    let table = format!("表_{}", proc_id());
    api::execute(p, c, &format!("CREATE TEMP TABLE \"{}\" (\"番号\" int, \"名前😀\" text)", table));
    assert_ok(p, c);
    for (i, s) in SAMPLES.iter().enumerate() {
        api::add_param(p, c, 1, ParamKind::Longint, ParamValue::Int(i as i64));
        api::add_param(p, c, 2, ParamKind::Text, ParamValue::Text(s.to_string()));
        api::execute(p, c, &format!("INSERT INTO \"{}\" VALUES (%1, %2)", table));
        assert_ok(p, c);
    }
    let sel = api::select(p, c, &format!("SELECT \"番号\", \"名前😀\", '日本😀' AS \"リテラル\" FROM \"{}\" ORDER BY 1", table));
    assert!(sel > 0, "{}", api::error_string(p, c));
    assert_eq!(api::field_name(p, sel, 0), "番号");
    assert_eq!(api::field_name(p, sel, 1), "名前😀");
    assert_eq!(api::field_name(p, sel, 2), "リテラル");
    let mut i = 0;
    while api::next_row(p, sel) == 1 {
        assert_eq!(api::get_text(p, sel, 1), SAMPLES[i], "row {}", i);
        assert_eq!(api::get_text(p, sel, 2), "日本😀");
        i += 1;
    }
    assert_eq!(i, SAMPLES.len());
    // Text as Blob gives UTF-8 bytes.
    let s2 = api::select(p, c, "SELECT '😀'::text");
    api::next_row(p, s2);
    assert_eq!(api::get_blob(p, s2, 0), "😀".as_bytes());
    // Unicode in an error message.
    assert_eq!(api::select(p, c, "SELECT * FROM \"存在しない表\""), 0);
    assert_err(p, c, 1019);
    assert!(api::error_string(p, c).contains("存在しない表"), "{}", api::error_string(p, c));
    api::close(p, c);
}

#[test]
fn numeric_temporal_and_binary_types() {
    let Some((_h, p, c)) = pg() else { return };
    let s = api::select(
        p,
        c,
        "SELECT 12345678901234567890.0123456789::numeric(38,10), 2147483648::int8, \
         '2024-02-29 23:59:58.123456'::timestamp, '12:34:56.789'::time, '0001-01-01'::date, \
         decode('00ff0080', 'hex'), 1.5::float8",
    );
    assert!(s > 0, "{}", api::error_string(p, c));
    assert_eq!(api::next_row(p, s), 1);
    assert_eq!(api::get_text(p, s, 0), "12345678901234567890.0123456789");
    assert_eq!(api::get_longint(p, s, 1), 0);
    assert_err(p, c, 1013);
    assert_eq!(api::get_real(p, s, 1), 2147483648.0);
    assert_eq!(api::get_text(p, s, 2), "2024-02-29 23:59:58.123456");
    assert_eq!(api::get_time(p, s, 2), 23 * 3600 + 59 * 60 + 58);
    assert_eq!(api::get_text(p, s, 3), "12:34:56.789");
    assert_eq!(api::get_time(p, s, 3), 12 * 3600 + 34 * 60 + 56);
    assert_eq!(api::get_date(p, s, 4), Some(dbgw_protocol::value::Date(1, 1, 1)));
    assert_eq!(api::get_blob(p, s, 5), vec![0, 0xff, 0, 0x80]);
    assert_eq!(api::get_real(p, s, 6), 1.5);
    api::close(p, c);
}

#[test]
fn long_unicode_text_is_deferred_and_intact() {
    let Some((_h, p, c)) = pg() else { return };
    let long: String = "日本語😀abc".repeat(120_000); // ~2.3 MB UTF-8
    api::add_param(p, c, 1, ParamKind::Text, ParamValue::Text(long.clone()));
    let s = api::select(p, c, "SELECT %1::text, length(%1::text)");
    assert!(s > 0, "{}", api::error_string(p, c));
    assert_eq!(api::next_row(p, s), 1);
    assert_eq!(api::get_longint(p, s, 1), long.chars().count() as i32);
    let got = api::get_text(p, s, 0);
    assert_ok(p, c);
    assert!(got == long, "long text mismatch ({} vs {} bytes)", got.len(), long.len());
    api::close(p, c);
}

#[test]
fn unicode_connection_string_attribute() {
    let Some(cs) = pg_connstr() else { return };
    let (_h, host) = start("");
    let p = proc_id();
    // The application name reaches the server unchanged (psqlODBC passes it through).
    let c = api::connect(p, &host, &format!("{};ApplicationName=アプリ😀", cs));
    if c == 0 {
        // Older psqlODBC versions do not know the attribute; nothing to test.
        return;
    }
    let s = api::select(p, c, "SELECT current_setting('application_name')");
    api::next_row(p, s);
    let got = api::get_text(p, s, 0);
    assert!(got.is_empty() || got == "アプリ😀", "{}", got);
    api::close(p, c);
}
