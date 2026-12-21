//! Secrets never reach the log. Separate binary: the logger is process-global.

use dbgw_integration::*;

#[test]
fn passwords_and_tokens_are_not_logged() {
    let log = scratch_dir().join(format!("log{}.jsonl", proc_id()));
    // Rotation off: the whole session must land in the one file this test reads.
    dbgateway::log::init(dbgateway::log::Level::Debug, Some(log.to_str().unwrap()), 0)
        .unwrap();
    let (_h, host) = start(&format!(
        "[auth]\nmode=\"token\"\nfailure_delay_ms=1\ntoken_sha256=[\"{}\"]\n[log]\nlevel=\"debug\"",
        dbgateway::auth::hash_token("tok-SECRET-123456")
    ));
    let p = proc_id();
    let cs = format!("{};PWD=pw-SECRET-1;DBGW_GatewayToken=tok-SECRET-123456", sqlite_connstr());
    let c = api::connect(p, &host, &cs);
    assert!(c > 0, "{}", api::error_string(p, 0));
    api::add_param(p, c, 1, dbgw_protocol::messages::ParamKind::Text, api::ParamValue::Text("param-SECRET".into()));
    api::execute(p, c, "SELECT %1");
    api::close(p, c);
    assert_eq!(api::connect(p, &host, "Driver=x;PWD=pw-SECRET-2;DBGW_GatewayToken=bad-SECRET"), 0);
    std::thread::sleep(std::time::Duration::from_millis(200));
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(text.contains("connection opened"), "{}", text);
    assert!(!text.contains("SECRET"), "secret leaked into log:\n{}", text);
}
