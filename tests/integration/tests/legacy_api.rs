//! Compatibility tests for the 27 legacy commands, through the real gateway
//! and the SQLite ODBC driver. (SQLite's Debian driver is ANSI-only, so
//! non-ASCII round trips are covered by `unicode_pg.rs`.)

use dbgw_integration::*;
use dbgw_protocol::messages::ParamKind;
use dbgw_protocol::value::Date;
use api::ParamValue;

fn setup() -> (dbgateway::ServerHandle, i32, i32) {
    let (h, host) = start("");
    let p = proc_id();
    let c = api::connect(p, &host, &sqlite_connstr());
    assert!(c > 0, "connect failed: {}", api::error_string(p, 0));
    api::execute(p, c, "CREATE TABLE t (id INTEGER, name TEXT, amount REAL, born DATE, data BLOB)");
    assert_ok(p, c);
    (h, p, c)
}

#[test]
fn manual_example_pattern_and_first_next_row() {
    let (_h, p, c) = setup();
    api::execute(p, c, "INSERT INTO t (id, name) VALUES (1, 'a'), (2, 'b'), (3, 'c')");
    assert_ok(p, c);
    let s = api::select(p, c, "SELECT id, name FROM t ORDER BY id");
    assert!(s > 0);
    assert_eq!(api::field_count(p, s), 2);
    assert_eq!(api::field_name(p, s, 0), "id");
    assert_eq!(api::field_name(p, s, 1), "name");
    let mut seen = vec![];
    while api::next_row(p, s) == 1 {
        seen.push((api::get_longint(p, s, 0), api::get_text(p, s, 1)));
    }
    // The first NextRow lands on the first row: nothing is skipped.
    assert_eq!(seen, vec![(1, "a".to_string()), (2, "b".into()), (3, "c".into())]);
    assert_ok(p, c);
    // Exhausted: keeps returning 0 without error.
    assert_eq!(api::next_row(p, s), 0);
    assert_ok(p, c);
    api::close_select(p, s);
    assert_ok(p, c);
    api::close(p, c);
}

#[test]
fn empty_result_and_no_current_row() {
    let (_h, p, c) = setup();
    let s = api::select(p, c, "SELECT id FROM t");
    assert!(s > 0);
    assert_eq!(api::field_count(p, s), 1);
    // Reading before NextRow is an error.
    assert_eq!(api::get_longint(p, s, 0), 0);
    assert_err(p, c, 1010);
    assert_eq!(api::next_row(p, s), 0);
    assert_ok(p, c);
    api::close(p, c);
}

#[test]
fn field_index_is_zero_based_and_checked() {
    let (_h, p, c) = setup();
    let s = api::select(p, c, "SELECT 10 AS a, 20 AS b");
    assert_eq!(api::next_row(p, s), 1);
    assert_eq!(api::get_longint(p, s, 0), 10);
    assert_eq!(api::get_longint(p, s, 1), 20);
    assert_eq!(api::get_longint(p, s, 2), 0);
    assert_err(p, c, 1011);
    assert_eq!(api::get_longint(p, s, -1), 0);
    assert_err(p, c, 1011);
    assert_eq!(api::field_name(p, s, 2), "");
    assert_err(p, c, 1011);
    api::close(p, c);
}

#[test]
fn many_rows_cross_batches() {
    let (_h, p, c) = setup();
    api::execute(
        p,
        c,
        "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x < 1234) INSERT INTO t (id) SELECT x FROM n",
    );
    assert_ok(p, c);
    let s = api::select(p, c, "SELECT id FROM t ORDER BY id");
    let mut n = 0;
    while api::next_row(p, s) == 1 {
        n += 1;
        assert_eq!(api::get_longint(p, s, 0), n);
    }
    assert_eq!(n, 1234);
    api::close(p, c);
}

#[test]
fn all_getters() {
    let (_h, p, c) = setup();
    let s = api::select(
        p,
        c,
        "SELECT 'txt', 123, 70000, 2.5, '2024-02-29', '13:45:30', x'0001FF00', '2024-02-29 08:09:10', NULL",
    );
    assert_eq!(api::next_row(p, s), 1);
    assert_eq!(api::get_text(p, s, 0), "txt");
    assert_eq!(api::get_integer(p, s, 1), 123);
    assert_eq!(api::get_longint(p, s, 2), 70000);
    assert_eq!(api::get_integer(p, s, 2), 0);
    assert_err(p, c, 1013); // overflow, not a silent wrap
    assert_eq!(api::get_real(p, s, 3), 2.5);
    assert_eq!(api::get_date(p, s, 4), Some(Date(2024, 2, 29)));
    assert_eq!(api::get_time(p, s, 5), 13 * 3600 + 45 * 60 + 30);
    assert_eq!(api::get_blob(p, s, 6), vec![0, 1, 0xFF, 0]);
    assert_eq!(api::get_picture(p, s, 6), vec![0, 1, 0xFF, 0]);
    assert_eq!(api::get_date(p, s, 7), Some(Date(2024, 2, 29)));
    assert_eq!(api::get_time(p, s, 7), 8 * 3600 + 9 * 60 + 10);
    assert_eq!(api::get_text(p, s, 1), "123");
    assert_ok(p, c);
    // Binary is never silently decoded as text.
    assert_eq!(api::get_text(p, s, 6), "");
    assert_err(p, c, 1012);
    // NULL, default policy: empty value, no error.
    assert_eq!(api::get_text(p, s, 8), "");
    assert_ok(p, c);
    assert_eq!(api::get_date(p, s, 8), None);
    assert_ok(p, c);
    api::close(p, c);
}

#[test]
fn null_policy_error() {
    let (h, host) = start("");
    let p = proc_id();
    let c = api::connect(p, &host, &format!("{};DBGW_NullPolicy=error", sqlite_connstr()));
    assert!(c > 0, "{}", api::error_string(p, 0));
    let s = api::select(p, c, "SELECT NULL");
    assert_eq!(api::next_row(p, s), 1);
    assert_eq!(api::get_longint(p, s, 0), 0);
    assert_err(p, c, 1014);
    drop(h);
}

#[test]
fn all_parameter_kinds() {
    let (_h, p, c) = setup();
    let blob: Vec<u8> = (0..=255u8).chain([0, 0, 0]).collect();
    api::add_param(p, c, 1, ParamKind::Longint, ParamValue::Int(42));
    api::add_param(p, c, 2, ParamKind::Text, ParamValue::Text("O'Brien \"quoted\" ; --".into()));
    api::add_param(p, c, 3, ParamKind::Real, ParamValue::Real(-1.25));
    api::add_param(p, c, 4, ParamKind::Date, ParamValue::Date(Some(Date(1999, 12, 31))));
    api::add_param(p, c, 5, ParamKind::Blob, ParamValue::Bytes(blob.clone()));
    assert_ok(p, c);
    api::execute(p, c, "INSERT INTO t (id, name, amount, born, data) VALUES (%1, %2, %3, %4, %5)");
    assert_ok(p, c);
    api::add_param(p, c, 1, ParamKind::Integer, ParamValue::Int(7));
    api::add_param(p, c, 2, ParamKind::String, ParamValue::Text("".into()));
    api::add_param(p, c, 3, ParamKind::Picture, ParamValue::Bytes(vec![]));
    api::add_param(p, c, 4, ParamKind::Date, ParamValue::Date(None));
    api::execute(p, c, "INSERT INTO t (id, name, data, born) VALUES (%1, %2, %3, %4)");
    assert_ok(p, c);

    let s = api::select(p, c, "SELECT id, name, amount, born, data FROM t ORDER BY id DESC");
    assert_eq!(api::next_row(p, s), 1);
    assert_eq!(api::get_longint(p, s, 0), 42);
    assert_eq!(api::get_text(p, s, 1), "O'Brien \"quoted\" ; --");
    assert_eq!(api::get_real(p, s, 2), -1.25);
    assert_eq!(api::get_text(p, s, 3), "1999-12-31");
    assert_eq!(api::get_blob(p, s, 4), blob);
    assert_eq!(api::next_row(p, s), 1);
    assert_eq!(api::get_longint(p, s, 0), 7);
    assert_eq!(api::get_text(p, s, 1), "");
    // empty 4D date is bound as NULL
    let s2 = api::select(p, c, "SELECT count(*) FROM t WHERE born IS NULL");
    api::next_row(p, s2);
    assert_eq!(api::get_longint(p, s2, 0), 1);
    api::close(p, c);
}

#[test]
fn injection_payload_is_bound_not_executed() {
    let (_h, p, c) = setup();
    api::execute(p, c, "INSERT INTO t (id, name) VALUES (1, 'x')");
    api::add_param(p, c, 1, ParamKind::Text, ParamValue::Text("x' OR '1'='1".into()));
    let s = api::select(p, c, "SELECT count(*) FROM t WHERE name = %1");
    assert_ok(p, c);
    api::next_row(p, s);
    assert_eq!(api::get_longint(p, s, 0), 0);
    api::add_param(p, c, 1, ParamKind::Text, ParamValue::Text("1); DROP TABLE t; --".into()));
    api::execute(p, c, "INSERT INTO t (name) VALUES (%1)");
    assert_ok(p, c);
    let s = api::select(p, c, "SELECT count(*) FROM t");
    assert!(s > 0, "table still exists");
    api::next_row(p, s);
    assert_eq!(api::get_longint(p, s, 0), 2);
    api::close(p, c);
}

#[test]
fn tag_rules() {
    let (_h, p, c) = setup();
    // Repeated tag binds the same value twice.
    api::add_param(p, c, 1, ParamKind::Longint, ParamValue::Int(5));
    let s = api::select(p, c, "SELECT %1 + %1, '%1', \"%1\" -- %1\n/* %1 */");
    assert_ok(p, c);
    api::next_row(p, s);
    assert_eq!(api::get_longint(p, s, 0), 10);
    assert_eq!(api::get_text(p, s, 1), "%1");
    // Parameters are consumed by a successful execution.
    let s = api::select(p, c, "SELECT %1");
    assert_eq!(s, 0);
    assert_err(p, c, 1015);
    // Missing tag among registered ones.
    api::add_param(p, c, 1, ParamKind::Longint, ParamValue::Int(1));
    let s = api::select(p, c, "SELECT %1, %2");
    assert_eq!(s, 0);
    assert_err(p, c, 1015);
    // Kept after a failed execution, so the statement can be corrected.
    api::add_param(p, c, 2, ParamKind::Longint, ParamValue::Int(2));
    let s = api::select(p, c, "SELECT %1, %2");
    assert!(s > 0);
    // Malformed tag.
    api::add_param(p, c, 1, ParamKind::Longint, ParamValue::Int(1));
    assert_eq!(api::select(p, c, "SELECT %01"), 0);
    assert_err(p, c, 1016);
    // Invalid tag index.
    api::add_param(p, c, 0, ParamKind::Longint, ParamValue::Int(1));
    assert_err(p, c, 1009);
    // Modulo and LIKE patterns are untouched when no parameters are registered.
    let c2 = c;
    let s = api::select(p, c2, "SELECT 7 % 3, 'abc' LIKE 'a%'");
    assert!(s > 0, "{}", api::error_string(p, c2));
    api::next_row(p, s);
    assert_eq!(api::get_longint(p, s, 0), 1);
    api::close(p, c);
}

#[test]
fn integer_parameter_range() {
    let (_h, p, c) = setup();
    api::add_param(p, c, 1, ParamKind::Integer, ParamValue::Int(40000));
    api::execute(p, c, "INSERT INTO t (id) VALUES (%1)");
    assert_err(p, c, 1012);
    api::close(p, c);
}

#[test]
fn large_blob_round_trip_deferred() {
    let (_h, p, c) = setup();
    // 3 MiB with zeros, larger than the 1 MiB inline threshold.
    let big: Vec<u8> = (0..3 * 1024 * 1024u32).map(|i| (i % 7) as u8).collect();
    api::add_param(p, c, 1, ParamKind::Blob, ParamValue::Bytes(big.clone()));
    api::execute(p, c, "INSERT INTO t (id, data) VALUES (1, %1)");
    assert_ok(p, c);
    api::execute(p, c, "INSERT INTO t (id, data) VALUES (2, x'00')");
    let s = api::select(p, c, "SELECT id, data FROM t ORDER BY id");
    assert_eq!(api::next_row(p, s), 1);
    assert_eq!(api::get_longint(p, s, 0), 1);
    let got = api::get_blob(p, s, 1);
    assert_ok(p, c);
    assert_eq!(got.len(), big.len());
    assert!(got == big);
    // Reading twice uses the cached value.
    assert_eq!(api::get_blob(p, s, 1).len(), big.len());
    assert_eq!(api::next_row(p, s), 1);
    assert_eq!(api::get_blob(p, s, 1), vec![0]);
    assert_eq!(api::next_row(p, s), 0);
    api::close(p, c);
}

#[test]
fn handles_are_validated() {
    let (_h, p, c) = setup();
    let s = api::select(p, c, "SELECT 1");
    // A connection ID is not a selection ID and vice versa.
    assert_eq!(api::next_row(p, c), 0);
    assert_eq!(api::error_code(p, 0), 1002);
    api::execute(p, s, "SELECT 1");
    assert_eq!(api::error_code(p, 0), 1001);
    // Stale and repeated closes fail deterministically.
    api::close_select(p, s);
    api::close_select(p, s);
    assert_eq!(api::error_code(p, 0), 1002);
    assert_eq!(api::field_count(p, s), 0);
    api::close(p, c);
    api::close(p, c);
    assert_eq!(api::error_code(p, 0), 1001);
    assert_eq!(api::error_code(p, c), 1001);
    assert!(api::error_string(p, c).contains("invalid connection"));
}

#[test]
fn close_connection_invalidates_selections() {
    let (_h, p, c) = setup();
    let s1 = api::select(p, c, "SELECT 1");
    let s2 = api::select(p, c, "SELECT 2");
    assert!(s1 > 0 && s2 > 0 && s1 != s2);
    api::close(p, c);
    assert_eq!(api::next_row(p, s1), 0);
    assert_eq!(api::error_code(p, 0), 1002);
    assert_eq!(api::field_count(p, s2), 0);
}

#[test]
fn interleaved_selections_keep_their_position() {
    let (_h, p, c) = setup();
    api::execute(p, c, "INSERT INTO t (id) VALUES (1),(2),(3)");
    let a = api::select(p, c, "SELECT id FROM t ORDER BY id");
    let b = api::select(p, c, "SELECT id FROM t ORDER BY id DESC");
    assert_eq!(api::next_row(p, a), 1);
    assert_eq!(api::next_row(p, b), 1);
    assert_eq!(api::get_longint(p, a, 0), 1);
    assert_eq!(api::get_longint(p, b, 0), 3);
    assert_eq!(api::next_row(p, a), 1);
    assert_eq!(api::get_longint(p, a, 0), 2);
    assert_eq!(api::get_longint(p, b, 0), 3);
    api::close(p, c);
}

#[test]
fn backend_errors_are_reported_and_cleared() {
    let (_h, p, c) = setup();
    assert_eq!(api::select(p, c, "SELECT * FROM no_such_table"), 0);
    assert_err(p, c, 1019);
    let msg = api::error_string(p, c);
    assert!(msg.contains("no_such_table"), "{}", msg);
    assert!(msg.starts_with("[odbc]"), "{}", msg);
    // The next successful command clears the error.
    api::execute(p, c, "SELECT 1");
    assert_ok(p, c);
    assert_eq!(api::error_string(p, c), "");
    api::close(p, c);
}

#[test]
fn connect_failures() {
    let (_h, host) = start("");
    let p = proc_id();
    assert_eq!(api::connect(p, &host, "Driver={No Such Driver};Database=x"), 0);
    assert_eq!(api::error_code(p, 0), 1020);
    assert_eq!(api::connect(p, &host, "DBGW_Backnd=odbc"), 0);
    assert_eq!(api::error_code(p, 0), 1009);
    if !cfg!(windows) {
        assert_eq!(api::connect(p, &host, "Provider=SQLOLEDB;Data Source=x"), 0);
        assert_eq!(api::error_code(p, 0), 1025);
        assert!(api::error_string(p, 0).contains("Windows"));
    }
    // A later successful connect clears the process error.
    let c = api::connect(p, &host, &sqlite_connstr());
    assert!(c > 0);
    assert_eq!(api::error_code(p, 0), 0);
    api::close(p, c);
}

#[test]
fn process_errors_are_per_process() {
    let (_h, host) = start("");
    let p1 = proc_id();
    let p2 = proc_id();
    assert_eq!(api::connect(p1, &host, "Driver={No Such Driver}"), 0);
    assert_eq!(api::error_code(p1, 0), 1020);
    assert_eq!(api::error_code(p2, 0), 0);
}

#[test]
fn select_on_non_query_gives_zero_columns() {
    let (_h, p, c) = setup();
    let s = api::select(p, c, "UPDATE t SET id = 1");
    assert!(s > 0, "{}", api::error_string(p, c));
    assert_eq!(api::field_count(p, s), 0);
    assert_eq!(api::next_row(p, s), 0);
    assert_ok(p, c);
    api::close(p, c);
}
