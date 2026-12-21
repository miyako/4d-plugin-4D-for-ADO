//! `dbgateway` command-line interface.

use dbgateway::backend::{self, odbc::OdbcBackend, Backend, FetchLimits, OpenSpec};
use dbgateway::config::Config;
use dbgateway::log::{self, Level};
use dbgw_protocol::connstr;
use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc;

const USAGE: &str = "dbgateway — DBGateway service for the 4D for ADO replacement plugin

USAGE:
    dbgateway serve [--config FILE]          Run in the foreground (also used by service managers)
    dbgateway check-config --config FILE     Validate a configuration file
    dbgateway info [--config FILE]           Show version, listeners, TLS/auth summary and backends
    dbgateway drivers [--config FILE]        List installed ODBC drivers and data sources
    dbgateway test-connection [--config FILE] CONNSTR|-
                                             Open and close a database connection locally
    dbgateway query [--config FILE] CONNSTR|- SQL
                                             Run a query locally and print up to 20 rows
    dbgateway hash-token                     Read a token on standard input, print its SHA-256 for auth.token_sha256
    dbgateway service VERB [options]         Windows service control (install, uninstall, start, stop, query)
    dbgateway version

A CONNSTR of '-' is read from standard input so that passwords stay out of
the process list and shell history. DBGW_* attributes are accepted and removed.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {}", e);
            ExitCode::from(1)
        }
    }
}

struct Opts {
    config: Option<PathBuf>,
    rest: Vec<String>,
}

fn parse_opts(args: &[String]) -> Result<Opts, String> {
    let mut config = None;
    let mut rest = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--config" || a == "-c" {
            config = Some(PathBuf::from(it.next().ok_or("--config needs a file")?));
        } else if let Some(v) = a.strip_prefix("--config=") {
            config = Some(PathBuf::from(v));
        } else {
            rest.push(a.clone());
        }
    }
    Ok(Opts { config, rest })
}

fn load(o: &Opts) -> Result<Config, String> {
    match &o.config {
        Some(p) => Config::load(p),
        None => Config::parse(""),
    }
}

/// Reads a connection string and selects its backend (DBGW_Backend or the
/// shape of the string). Returns the backend name and the native string.
fn read_connstr(arg: &str) -> Result<(String, String), String> {
    let raw = if arg == "-" {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s).map_err(|e| e.to_string())?;
        s.trim_end_matches(['\r', '\n']).to_string()
    } else {
        arg.to_string()
    };
    let split = connstr::split(&raw).map_err(|e| e.0)?;
    let backend = connstr::select_backend(&split).map_err(|e| e.0)?;
    Ok((backend, split.native))
}

fn backends(cfg: &Config) -> Vec<std::sync::Arc<dyn Backend>> {
    backend::registry(cfg.odbc.enabled.then(|| cfg.odbc.driver_manager.clone()))
}

fn run(args: Vec<String>) -> Result<(), String> {
    let cmd = args.first().cloned().unwrap_or_default();
    let o = parse_opts(&args[1.min(args.len())..])?;
    match cmd.as_str() {
        "serve" => {
            let cfg = load(&o)?;
            log::init(
                Level::parse(&cfg.log.level),
                cfg.log.file.as_deref(),
                cfg.log.max_bytes,
            )?;
            let handle = dbgateway::start(cfg)?;
            let (tx, rx) = mpsc::channel();
            ctrlc::set_handler(move || {
                let _ = tx.send(());
            })
            .map_err(|e| format!("cannot install signal handler: {}", e))?;
            let _ = rx.recv();
            handle.shutdown();
            Ok(())
        }
        "check-config" => {
            let p = o.config.as_ref().ok_or("check-config needs --config FILE")?;
            let cfg = Config::load(p)?;
            dbgateway::tls::server_config(&cfg.tls)?;
            println!("configuration OK");
            Ok(())
        }
        "info" => {
            let cfg = load(&o)?;
            println!("dbgateway {} (protocol {}.{})", env!("CARGO_PKG_VERSION"), dbgw_protocol::PROTOCOL_MAJOR, dbgw_protocol::PROTOCOL_MINOR);
            println!("target: {}-{}", std::env::consts::OS, std::env::consts::ARCH);
            println!("pointer width: {} bits", usize::BITS);
            for l in &cfg.server.listen {
                println!("listen: {}", l);
            }
            println!("remote access: {}", if cfg.is_remote()? { "enabled" } else { "disabled (loopback only)" });
            println!(
                "tls: {}{}",
                if cfg.tls.enabled() { "enabled" } else { "disabled" },
                if cfg.tls.client_ca.is_some() { " (mutual TLS)" } else { "" }
            );
            println!("auth: {} ({} token hash(es) configured)", cfg.auth.mode, cfg.auth.token_sha256.len());
            println!("pool: {}", if cfg.pool.enabled { "enabled" } else { "disabled" });
            let all = backends(&cfg);
            for name in ["odbc", "oledb", "ado"] {
                match all.iter().find(|b| b.name() == name).map(|b| b.check_available()) {
                    Some(Ok(d)) => println!("backend {}: available — {}", name, d),
                    Some(Err(e)) => println!("backend {}: unavailable — {}", name, e.message),
                    None => println!("backend {}: unavailable — {}", name, dbgateway::session::unavailable_reason(name)),
                }
            }
            Ok(())
        }
        "drivers" => {
            let cfg = load(&o)?;
            let odbc = OdbcBackend::new(cfg.odbc.driver_manager.clone());
            println!("{}", odbc.check_available().map_err(|e| e.message)?);
            println!("ODBC drivers:");
            for (name, attrs) in odbc.drivers().map_err(|e| e.message)? {
                println!("  {}  {}", name, attrs);
            }
            println!("ODBC data sources:");
            for (name, desc) in odbc.data_sources().map_err(|e| e.message)? {
                println!("  {}  ({})", name, desc);
            }
            Ok(())
        }
        "test-connection" | "query" => {
            let cfg = load(&o)?;
            let (name, cs) = read_connstr(o.rest.first().ok_or("missing connection string")?)?;
            let backend = backends(&cfg)
                .into_iter()
                .find(|b| b.name() == name)
                .ok_or_else(|| format!("backend '{}' is unavailable: {}", name, dbgateway::session::unavailable_reason(&name)))?;
            let mut conn = backend
                .connect(&OpenSpec {
                    conn_str: cs,
                    login_timeout: Some(cfg.limits.login_timeout_secs).filter(|t| *t > 0),
                    command_timeout: None,
                    app_name: None,
                })
                .map_err(|e| e.display_string())?;
            println!("connected ({}): dbms={:?} driver={:?}", name, conn.dbms_name(), conn.driver_name());
            println!("capabilities: {}", serde_json::to_string(&conn.capabilities()).unwrap_or_default());
            if cmd == "query" {
                let sql = o.rest.get(1).ok_or("missing SQL")?;
                let mut cur = conn
                    .query(sql, &[], None, FetchLimits { max_cell_bytes: cfg.limits.max_cell_bytes })
                    .map_err(|e| e.display_string())?;
                let names: Vec<String> = cur.columns().iter().map(|c| format!("{} ({})", c.name, c.family)).collect();
                println!("{}", names.join(" | "));
                for _ in 0..20 {
                    match cur.next_row().map_err(|e| e.display_string())? {
                        Some(r) => println!("{:?}", r),
                        None => break,
                    }
                }
            }
            Ok(())
        }
        "hash-token" => {
            let mut s = String::new();
            std::io::stdin().read_to_string(&mut s).map_err(|e| e.to_string())?;
            let t = s.trim_end_matches(['\r', '\n']);
            if t.len() < 16 {
                return Err("token must be at least 16 characters".into());
            }
            println!("{}", dbgateway::auth::hash_token(t));
            Ok(())
        }
        "service" => dbgateway::service::run_cli(&args[1..]),
        "version" | "--version" | "-V" => {
            println!("dbgateway {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        "" | "help" | "--help" | "-h" => {
            println!("{}", USAGE);
            Ok(())
        }
        other => Err(format!("unknown command '{}'\n\n{}", other, USAGE)),
    }
}
