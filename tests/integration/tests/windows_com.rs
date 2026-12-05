//! ADO and OLE DB backends (Windows) end to end: legacy API -> protocol ->
//! gateway -> COM bridge -> provider -> database.
//!
//! Set DBGW_TEST_COM to an OLE DB connection string for a PostgreSQL
//! database, e.g. through the OLE DB provider for ODBC and psqlODBC:
//! `Provider=MSDASQL;Driver={PostgreSQL Unicode};Server=127.0.0.1;Port=5432;Database=dbgw_test;Uid=postgres;Pwd=...`
//! Every test runs once with DBGW_Backend=ado and once with DBGW_Backend=oledb.
//! Tests are skipped when the variable is not set.

use api::ParamValue;
use dbgw_integration::*;
use dbgw_protocol::messages::ParamKind;
use dbgw_protocol::value::Date;
use std::time::{Duration, Instant};

const BACKENDS: &[&str] = &["ado", "oledb"];

fn com_connstr() -> Option<String> {
    std::env::var("DBGW_TEST_COM").ok().filter(|s| !s.is_empty())
}

/// Runs `f(proc, conn, backend)` against each COM backend.
fn each_backend(f: impl Fn(i32, i32, &str)) {
    let Some(cs) = com_connstr() else { return };
    let (_h, host) = start("");
    for &b in BACKENDS {
        let p = proc_id();
        let c = api::connect(p, &host, &format!("{};DBGW_Backend={}", cs, b));
        assert!(c > 0, "[{}] {}", b, api::error_string(p, 0));
        f(p, c, b);
        api::close(p, c);
    }
}

#[test]
fn types_round_trip() {
    each_backend(|p, c, b| {
        let s = api::select(
            p,
            c,
            "SELECT 42::int4, 2147483648::int8, 1.5::float8, 12345678901234567890.0123456789::numeric(38,10), \
             '日本語😀'::text, '2024-02-29'::date, '2024-02-29 23:59:58.123'::timestamp, \
             decode('00ff0080', 'hex'), true, NULL::text",
        );
        assert!(s > 0, "[{}] {}", b, api::error_string(p, c));
        assert_eq!(api::field_count(p, s), 10, "[{}]", b);
        assert_eq!(api::next_row(p, s), 1, "[{}] {}", b, api::error_string(p, c));
        assert_eq!(api::get_longint(p, s, 0), 42, "[{}]", b);
        assert_eq!(api::get_real(p, s, 1), 2147483648.0, "[{}]", b);
        assert_eq!(api::get_real(p, s, 2), 1.5, "[{}]", b);
        if b == "oledb" {
            // OLE DB reads NUMERIC as text: every digit is kept.
            assert_eq!(api::get_text(p, s, 3), "12345678901234567890.0123456789", "[{}]", b);
        }
        assert_eq!(api::get_text(p, s, 4), "日本語😀", "[{}]", b);
        assert_eq!(api::get_date(p, s, 5), Some(Date(2024, 2, 29)), "[{}]", b);
        assert_eq!(api::get_date(p, s, 6), Some(Date(2024, 2, 29)), "[{}]", b);
        assert_eq!(api::get_time(p, s, 6), 23 * 3600 + 59 * 60 + 58, "[{}]", b);
        assert_eq!(api::get_blob(p, s, 7), vec![0, 0xff, 0, 0x80], "[{}]", b);
        assert_eq!(api::get_text(p, s, 9), "", "[{}]", b);
        assert_eq!(api::next_row(p, s), 0, "[{}]", b);
        // ADO gives NUMERIC as VT_DECIMAL (at most 28 significant digits);
        // values within that range are exact on both backends.
        let s = api::select(p, c, "SELECT 123456789012345678.0123456789::numeric(28,10), (-0.5)::numeric(3,1)");
        assert!(s > 0, "[{}] {}", b, api::error_string(p, c));
        assert_eq!(api::next_row(p, s), 1, "[{}] {}", b, api::error_string(p, c));
        assert_eq!(api::get_text(p, s, 0), "123456789012345678.0123456789", "[{}]", b);
        assert_eq!(api::get_text(p, s, 1), "-0.5", "[{}]", b);
        assert_ok(p, c);
    });
}

#[test]
fn parameters_of_every_kind() {
    each_backend(|p, c, b| {
        let t = format!("com_{}_{}", b, p);
        api::execute(
            p,
            c,
            &format!("CREATE TEMP TABLE {} (s varchar(50), x text, i int2, l int4, r float8, d date, bl bytea)", t),
        );
        assert_ok(p, c);
        let blob: Vec<u8> = (0..=255u8).cycle().take(20_000).collect();
        let long: String = "ünïcödé😀".repeat(1000);
        api::add_param(p, c, 1, ParamKind::String, ParamValue::Text("short 日本".into()));
        api::add_param(p, c, 2, ParamKind::Text, ParamValue::Text(long.clone()));
        api::add_param(p, c, 3, ParamKind::Integer, ParamValue::Int(-32768));
        api::add_param(p, c, 4, ParamKind::Longint, ParamValue::Int(2147483647));
        api::add_param(p, c, 5, ParamKind::Real, ParamValue::Real(-0.25));
        api::add_param(p, c, 6, ParamKind::Date, ParamValue::Date(Some(Date(1999, 12, 31))));
        api::add_param(p, c, 7, ParamKind::Blob, ParamValue::Bytes(blob.clone()));
        api::execute(p, c, &format!("INSERT INTO {} VALUES (%1, %2, %3, %4, %5, %6, %7)", t));
        assert_ok(p, c);
        // Empty date and empty text are NULL and '' respectively.
        api::add_param(p, c, 1, ParamKind::String, ParamValue::Text(String::new()));
        api::add_param(p, c, 2, ParamKind::Date, ParamValue::Date(None));
        api::execute(p, c, &format!("INSERT INTO {} (s, d) VALUES (%1, %2)", t));
        assert_ok(p, c);

        let s = api::select(p, c, &format!("SELECT s, x, i, l, r, d, bl, CASE WHEN d IS NULL THEN 1 ELSE 0 END FROM {} ORDER BY i NULLS LAST", t));
        assert!(s > 0, "[{}] {}", b, api::error_string(p, c));
        assert_eq!(api::next_row(p, s), 1, "[{}] {}", b, api::error_string(p, c));
        assert_eq!(api::get_text(p, s, 0), "short 日本", "[{}]", b);
        assert!(api::get_text(p, s, 1) == long, "[{}] long text mismatch", b);
        assert_eq!(api::get_integer(p, s, 2), -32768, "[{}]", b);
        assert_eq!(api::get_longint(p, s, 3), 2147483647, "[{}]", b);
        assert_eq!(api::get_real(p, s, 4), -0.25, "[{}]", b);
        assert_eq!(api::get_date(p, s, 5), Some(Date(1999, 12, 31)), "[{}]", b);
        assert!(api::get_blob(p, s, 6) == blob, "[{}] blob mismatch", b);
        assert_eq!(api::next_row(p, s), 1, "[{}]", b);
        assert_eq!(api::get_text(p, s, 0), "", "[{}]", b);
        assert_eq!(api::get_longint(p, s, 7), 1, "[{}]", b);
        assert_eq!(api::next_row(p, s), 0, "[{}]", b);
        assert_ok(p, c);
    });
}

#[test]
fn errors_carry_provider_details() {
    each_backend(|p, c, b| {
        assert_eq!(api::select(p, c, "SELECT * FROM \"存在しない表\""), 0, "[{}]", b);
        assert_err(p, c, 1019);
        let e = api::last_error(p, c).expect("error recorded");
        assert_eq!(e.backend.as_deref(), Some(b));
        assert!(e.message.contains("存在しない表"), "[{}] {}", b, e.message);
        assert!(e.sqlstate.is_some(), "[{}] no SQLSTATE: {:?}", b, e);
        // The connection is still usable.
        api::execute(p, c, "SELECT 1");
        assert_ok(p, c);
    });
}

#[test]
fn several_selections_at_once() {
    each_backend(|p, c, b| {
        let s1 = api::select(p, c, "SELECT g FROM generate_series(1, 50) g");
        let s2 = api::select(p, c, "SELECT g * 10 FROM generate_series(1, 50) g");
        assert!(s1 > 0 && s2 > 0, "[{}] {}", b, api::error_string(p, c));
        let mut n = 0;
        while api::next_row(p, s1) == 1 {
            assert_eq!(api::next_row(p, s2), 1, "[{}]", b);
            n += 1;
            assert_eq!(api::get_longint(p, s1, 0), n, "[{}]", b);
            assert_eq!(api::get_longint(p, s2, 0), n * 10, "[{}]", b);
        }
        assert_eq!(n, 50, "[{}]", b);
        assert_ok(p, c);
    });
}

#[test]
fn bad_connection_reports_connect_error() {
    let Some(cs) = com_connstr() else { return };
    let (_h, host) = start("");
    for &b in BACKENDS {
        let p = proc_id();
        // Replace (rather than repeat) the database: providers differ on
        // which of two duplicate keywords wins.
        let bad = format!("{};DBGW_Backend={}", cs.replace("Database=dbgw_test", "Database=dbgw_no_such_database"), b);
        assert_eq!(api::connect(p, &host, &bad), 0, "[{}]", b);
        let code = api::error_code(p, 0);
        assert_eq!(code, 1020, "[{}] {}", b, api::error_string(p, 0));
    }
}

#[test]
fn oledb_cancel_running_query() {
    let Some(cs) = com_connstr() else { return };
    let (_h, host) = start("");
    let p = proc_id();
    let c = api::connect(p, &host, &format!("{};DBGW_Backend=oledb", cs));
    assert!(c > 0, "{}", api::error_string(p, 0));
    let t = std::thread::spawn(move || {
        let t0 = Instant::now();
        api::execute(p, c, "SELECT pg_sleep(60)");
        (api::error_code(p, c), t0.elapsed())
    });
    std::thread::sleep(Duration::from_secs(2));
    let cancelled = api::cancel(c).expect("cancel request");
    let (code, elapsed) = t.join().unwrap();
    assert!(cancelled, "cancel was not delivered");
    assert_ne!(code, 0, "query should not complete");
    assert!(elapsed < Duration::from_secs(30), "cancel took {:?}", elapsed);
    api::execute(p, c, "SELECT 1");
    assert_ok(p, c);
    api::close(p, c);
}

#[test]
fn ado_reports_cancellation_unsupported() {
    let Some(cs) = com_connstr() else { return };
    let (_h, host) = start("");
    let p = proc_id();
    let c = api::connect(p, &host, &format!("{};DBGW_Backend=ado", cs));
    assert!(c > 0, "{}", api::error_string(p, 0));
    // Nothing running and no canceller: nothing is cancelled.
    assert!(!api::cancel(c).unwrap_or(false));
    api::close(p, c);
}

#[test]
fn command_timeout_applies() {
    let Some(cs) = com_connstr() else { return };
    let (_h, host) = start("");
    for &b in BACKENDS {
        let p = proc_id();
        let c = api::connect(p, &host, &format!("{};DBGW_Backend={};DBGW_CommandTimeout=2", cs, b));
        assert!(c > 0, "[{}] {}", b, api::error_string(p, 0));
        let t0 = Instant::now();
        api::execute(p, c, "SELECT pg_sleep(30)");
        let code = api::error_code(p, c);
        assert_ne!(code, 0, "[{}] query should time out", b);
        assert!(t0.elapsed() < Duration::from_secs(20), "[{}] timeout took {:?}", b, t0.elapsed());
        api::close(p, c);
    }
}
