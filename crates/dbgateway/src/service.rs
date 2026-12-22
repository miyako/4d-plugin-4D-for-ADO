//! Windows Service Control Manager integration.
//!
//! The executable is its own service installer. `dbgateway service install`
//! registers it with the SCM and stores the configuration path in the service
//! command line; the SCM then starts it as `dbgateway service run --config
//! <file>`, which runs the same server as `serve` but reports start, running
//! and stop transitions to the SCM instead of waiting for a console signal.
//!
//! Everything except the SCM calls themselves lives outside `cfg(windows)` so
//! that argument and configuration validation is testable everywhere.

use crate::config::Config;
use std::path::{Path, PathBuf};

/// Service name used when `--name` is not given.
pub const DEFAULT_NAME: &str = "dbgateway";
/// Display name used when `--display-name` is not given.
pub const DEFAULT_DISPLAY_NAME: &str = "DBGateway";
/// Description used when `--description` is not given.
pub const DEFAULT_DESCRIPTION: &str = "DBGateway service for the 4D for ADO replacement plugin";

pub const USAGE: &str = "dbgateway service — Windows service control

USAGE:
    dbgateway service install --config FILE [--name NAME] [--display-name TEXT]
                              [--description TEXT] [--account ACCOUNT]
                              [--password PASSWORD] [--manual] [--no-start]
    dbgateway service uninstall [--name NAME]
    dbgateway service start|stop|query [--name NAME]
    dbgateway service run [--config FILE]

`install` requires an elevated prompt and an absolute configuration path; the
path is stored in the service command line because the SCM starts the service
with a system working directory. `--account` defaults to LocalSystem; system
accounts need no `--password`. `--manual` sets a manual start type instead of
automatic, `--no-start` leaves the service stopped after installation.

`run` is the SCM entry point and is not meant to be typed by hand: it reports
status to the SCM and stops gracefully on a stop or shutdown control. On other
platforms use launchd instead; only `--help` is available here.";

/// What `dbgateway service install` should register.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallOptions {
    pub name: String,
    pub display_name: String,
    pub description: String,
    pub config: PathBuf,
    pub account: Option<String>,
    pub password: Option<String>,
    pub start: bool,
    pub automatic: bool,
}

/// What the remaining verbs act on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceOptions {
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    Run,
    Install,
    Uninstall,
    Start,
    Stop,
    Query,
}

/// Fails unless `name` is a service name the SCM can store.
pub fn validate_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > 256 {
        return Err("service name must be 1 to 256 characters".into());
    }
    if name.contains('/') || name.contains('\\') {
        return Err("service name must not contain '/' or '\\'".into());
    }
    if name.chars().any(|c| c.is_control()) {
        return Err("service name must not contain control characters".into());
    }
    Ok(())
}

/// Rejects a configuration path the service could not open later.
///
/// The SCM starts a service in a system working directory, so a relative path
/// that works in the installing shell would silently fall back to defaults.
pub fn validate_config_path(path: &Path) -> Result<PathBuf, String> {
    if path.as_os_str().is_empty() {
        return Err("--config needs a file".into());
    }
    if !path.is_absolute() {
        return Err("--config must be an absolute path when installing a service".into());
    }
    if !path.is_file() {
        return Err(format!("configuration file not found: {}", path.display()));
    }
    let canonical = path
        .canonicalize()
        .map_err(|e| format!("cannot resolve {}: {}", path.display(), e))?;
    // Load it now: an invalid file must fail at install time, not at boot.
    Config::load(&canonical)?;
    Ok(canonical)
}

fn option_value(it: &mut std::slice::Iter<'_, String>, name: &str) -> Result<String, String> {
    it.next()
        .cloned()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| format!("{} needs a value", name))
}

/// Parses `service <verb> [flags]` and validates it without touching the SCM.
pub fn parse(args: &[String]) -> Result<(Verb, InstallOptions, ServiceOptions), String> {
    let verb = match args.first().map(String::as_str) {
        Some("run") => Verb::Run,
        Some("install") => Verb::Install,
        Some("uninstall") => Verb::Uninstall,
        Some("start") => Verb::Start,
        Some("stop") => Verb::Stop,
        Some("query") | Some("status") => Verb::Query,
        Some(other) => return Err(format!("unknown service command '{}'\n\n{}", other, USAGE)),
        None => return Err(USAGE.to_string()),
    };
    let mut install = InstallOptions {
        name: DEFAULT_NAME.to_string(),
        display_name: DEFAULT_DISPLAY_NAME.to_string(),
        description: DEFAULT_DESCRIPTION.to_string(),
        config: PathBuf::new(),
        account: None,
        password: None,
        start: true,
        automatic: true,
    };
    let mut it = args[1..].iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--config" | "-c" => install.config = PathBuf::from(option_value(&mut it, arg)?),
            "--name" => install.name = option_value(&mut it, arg)?,
            "--display-name" => install.display_name = option_value(&mut it, arg)?,
            "--description" => install.description = option_value(&mut it, arg)?,
            "--account" => install.account = Some(option_value(&mut it, arg)?),
            "--password" => install.password = Some(option_value(&mut it, arg)?),
            "--manual" => install.automatic = false,
            "--no-start" => install.start = false,
            other => {
                if let Some(value) = other.strip_prefix("--config=") {
                    install.config = PathBuf::from(value);
                } else if let Some(value) = other.strip_prefix("--name=") {
                    install.name = value.to_string();
                } else if let Some(value) = other.strip_prefix("--display-name=") {
                    install.display_name = value.to_string();
                } else if let Some(value) = other.strip_prefix("--description=") {
                    install.description = value.to_string();
                } else if let Some(value) = other.strip_prefix("--account=") {
                    install.account = Some(value.to_string());
                } else if let Some(value) = other.strip_prefix("--password=") {
                    install.password = Some(value.to_string());
                } else {
                    return Err(format!("unknown service option '{}'\n\n{}", other, USAGE));
                }
            }
        }
    }
    validate_name(&install.name)?;
    if install.display_name.is_empty() || install.display_name.len() > 256 {
        return Err("display name must be 1 to 256 characters".into());
    }
    if install.description.len() > 1024 {
        return Err("description must be at most 1024 characters".into());
    }
    if install.account.as_deref() == Some("") {
        return Err("--account needs a value".into());
    }
    if install.password.is_some() && install.account.is_none() {
        return Err("--password requires --account".into());
    }
    if verb == Verb::Install || verb == Verb::Run {
        install.config = validate_config_path(&install.config)?;
    }
    let service = ServiceOptions {
        name: install.name.clone(),
    };
    Ok((verb, install, service))
}

/// Runs `dbgateway service ...` and reports the outcome on stderr/exit code.
pub fn run_cli(args: &[String]) -> Result<(), String> {
    if args
        .iter()
        .any(|a| a == "--help" || a == "-h" || a == "help")
        || args.is_empty()
    {
        println!("{}", USAGE);
        return Ok(());
    }
    let (verb, install, service) = parse(args)?;
    platform::run(verb, &install, &service)
}

/// The `--config` value of a service command line, which the SCM stores as one
/// string: `"C:\\path\\dbgateway.exe" service run --config "C:\\path\\dbgateway.toml"`.
pub fn config_argument(command_line: &str) -> Option<std::path::PathBuf> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    for c in command_line.chars() {
        match c {
            '"' => quoted = !quoted,
            ' ' | '\t' if !quoted => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(c),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    let mut tokens = tokens.into_iter();
    while let Some(token) = tokens.next() {
        if token == "--config" {
            return tokens.next().map(std::path::PathBuf::from);
        }
        if let Some(value) = token.strip_prefix("--config=") {
            return Some(std::path::PathBuf::from(value));
        }
    }
    None
}

#[cfg(windows)]
mod platform {
    use super::{InstallOptions, ServiceOptions, Verb};
    use crate::config::Config;
    use crate::log::{self, Level};
    use std::ffi::{OsStr, OsString};
    use std::path::PathBuf;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    use windows_service::service::{
        Service, ServiceAccess, ServiceAction, ServiceActionType, ServiceControl,
        ServiceControlAccept, ServiceErrorControl, ServiceExitCode, ServiceFailureActions,
        ServiceFailureResetPeriod, ServiceInfo, ServiceStartType, ServiceState, ServiceStatus,
        ServiceType,
    };
    use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
    use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
    use windows_service::{define_windows_service, service_dispatcher};

    const HANDLE_NAME: &str = "dbgateway";
    /// Restart delays after an unexpected stop, escalating so a gateway that
    /// cannot start does not spin: 5 s, 30 s, then every 5 min until the SCM
    /// resets the failure count a day later.
    const RECOVERY_DELAYS: [Duration; 3] = [
        Duration::from_secs(5),
        Duration::from_secs(30),
        Duration::from_secs(300),
    ];
    const RECOVERY_RESET: Duration = Duration::from_secs(24 * 60 * 60);
    const WAIT_TIMEOUT: Duration = Duration::from_secs(60);
    const POLL_INTERVAL: Duration = Duration::from_millis(200);

    pub fn run(
        verb: Verb,
        install: &InstallOptions,
        service: &ServiceOptions,
    ) -> Result<(), String> {
        match verb {
            Verb::Run => dispatch(install.config.clone()),
            Verb::Install => install_service(install),
            Verb::Uninstall => uninstall_service(&service.name),
            Verb::Start => start_service(&service.name),
            Verb::Stop => stop_service(&service.name),
            Verb::Query => query_service(&service.name),
        }
    }

    fn manager(access: ServiceManagerAccess) -> Result<ServiceManager, String> {
        ServiceManager::local_computer(None::<&str>, access).map_err(|e| {
            format!(
                "cannot open the service control manager ({}); \
                 run this command from an elevated prompt",
                e
            )
        })
    }

    fn install_service(options: &InstallOptions) -> Result<(), String> {
        let executable =
            std::env::current_exe().map_err(|e| format!("cannot locate this executable: {}", e))?;
        let executable = std::fs::canonicalize(&executable)
            .map_err(|e| format!("cannot resolve {}: {}", executable.display(), e))?;
        let mut arguments: Vec<OsString> = vec![
            "service".into(),
            "run".into(),
            "--config".into(),
            options.config.as_os_str().to_os_string(),
        ];
        if options.name != super::DEFAULT_NAME {
            arguments.push("--name".into());
            arguments.push(options.name.clone().into());
        }
        let info = ServiceInfo {
            name: OsString::from(&options.name),
            display_name: OsString::from(&options.display_name),
            service_type: ServiceType::OWN_PROCESS,
            start_type: if options.automatic {
                ServiceStartType::AutoStart
            } else {
                ServiceStartType::OnDemand
            },
            error_control: ServiceErrorControl::Normal,
            executable_path: executable.clone(),
            launch_arguments: arguments,
            dependencies: vec![],
            account_name: options.account.as_ref().map(OsString::from),
            account_password: options.password.as_ref().map(OsString::from),
        };
        let manager =
            manager(ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE)?;
        // ChangeServiceConfig2 needs CHANGE_CONFIG on the returned handle.
        let access = ServiceAccess::QUERY_STATUS
            | ServiceAccess::START
            | ServiceAccess::STOP
            | ServiceAccess::CHANGE_CONFIG
            // start_diagnosis reads the configuration back through this handle.
            | ServiceAccess::QUERY_CONFIG;
        let (service, replaced) = match manager.create_service(&info, access) {
            Ok(service) => (service, false),
            Err(error) => {
                // Upgrading in place: the service already runs from this path, so
                // the new registration replaces the old one instead of failing.
                // The caller stops the old service (or the installer does) before
                // the executable is replaced.
                let service = manager
                    .open_service(OsStr::new(&options.name), access)
                    .map_err(|open| {
                        format!(
                            "cannot create service '{}' ({}), and cannot open an \
                     existing one either ({})",
                            options.name, error, open
                        )
                    })?;
                service
                    .change_config(&info)
                    .map_err(|e| format!("cannot update service '{}': {}", options.name, e))?;
                (service, true)
            }
        };
        // The description is cosmetic: a service that is registered and running
        // is more useful than a failed install that leaves a half-configured
        // service behind.
        if let Err(error) = service.set_description(&options.description) {
            eprintln!("warning: cannot set the service description: {}", error);
        }
        apply_recovery(&service, &options.name)?;
        println!(
            "{} service '{}' ({}): {} service run --config {}",
            if replaced { "updated" } else { "installed" },
            options.name,
            if options.automatic {
                "automatic"
            } else {
                "manual"
            },
            executable.display(),
            options.config.display()
        );
        if options.start {
            start_service(&options.name)?;
        }
        Ok(())
    }

    /// Lets the SCM restart the gateway after an unexpected stop. Without this
    /// the default recovery takes no action, so a crash leaves the gateway down
    /// until an operator notices.
    fn apply_recovery(service: &Service, name: &str) -> Result<(), String> {
        let failure = ServiceFailureActions {
            reset_period: ServiceFailureResetPeriod::After(RECOVERY_RESET),
            reboot_msg: None,
            command: None,
            actions: Some(
                RECOVERY_DELAYS
                    .iter()
                    .map(|delay| ServiceAction {
                        action_type: ServiceActionType::Restart,
                        delay: *delay,
                    })
                    .collect(),
            ),
        };
        let context = |error| {
            format!(
                "cannot configure recovery for service '{}': {}",
                name, error
            )
        };
        service.update_failure_actions(failure).map_err(context)?;
        // A gateway that exits with an error without reporting a stop is a
        // failure as well, not only a crash.
        service
            .set_failure_actions_on_non_crash_failures(true)
            .map_err(context)?;
        Ok(())
    }

    fn uninstall_service(name: &str) -> Result<(), String> {
        let manager = manager(ServiceManagerAccess::CONNECT)?;
        let service = manager
            .open_service(
                OsStr::new(name),
                ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::DELETE,
            )
            .map_err(|e| format!("cannot open service '{}': {}", name, e))?;
        if matches!(
            service.query_status(),
            Ok(ServiceStatus {
                current_state: ServiceState::Running
                    | ServiceState::StartPending
                    | ServiceState::StopPending,
                ..
            })
        ) {
            stop_service(name)?;
        }
        service
            .delete()
            .map_err(|e| format!("cannot delete service '{}': {}", name, e))?;
        // DeleteService only marks the entry, and the SCM drops it when the last
        // handle closes, so release ours and wait instead of letting a caller see
        // a service that is already gone.
        drop(service);
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            match manager.open_service(OsStr::new(name), ServiceAccess::QUERY_STATUS) {
                Ok(_) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(250))
                }
                Ok(_) => return Err(format!("service '{}' survived deletion", name)),
                Err(_) => break,
            }
        }
        println!("removed service '{}'", name);
        Ok(())
    }

    /// Why a service did not start lives in its log file, which a service has
    /// instead of a console. Point at it rather than leaving the operator with
    /// an SCM error code.
    fn start_diagnosis(service: &Service) -> String {
        // `executable_path` is the whole binary path name, arguments included,
        // so the configuration the service was given is recoverable from it.
        let config_path = service
            .query_config()
            .ok()
            .and_then(|config| super::config_argument(&config.executable_path.to_string_lossy()));
        let Some(config_path) = config_path else {
            return String::new();
        };
        let mut report = String::new();
        if let Some(path) = crate::config::Config::load(&config_path)
            .ok()
            .and_then(|config| config.log.file)
        {
            let lines = log::tail(std::path::Path::new(&path), 10);
            if lines.is_empty() {
                report.push_str(&format!("\n  the service log {} is empty", path));
            } else {
                report.push_str(&format!("\n  last lines of the service log {}:", path));
                for line in lines {
                    report.push_str("\n    ");
                    report.push_str(&line);
                }
            }
        }
        if let Ok(notes) = std::fs::read_to_string(start_error_file(&config_path)) {
            let lines: Vec<&str> = notes.lines().rev().take(10).collect();
            if !lines.is_empty() {
                report.push_str(&format!(
                    "\n  the service last reported, in {}:",
                    start_error_file(&config_path).display()
                ));
                for line in lines.into_iter().rev() {
                    report.push_str("\n    ");
                    report.push_str(line);
                }
            }
        }
        report
    }

    fn start_service(name: &str) -> Result<(), String> {
        let manager = manager(ServiceManagerAccess::CONNECT)?;
        let service = manager
            .open_service(
                OsStr::new(name),
                ServiceAccess::QUERY_STATUS
                    | ServiceAccess::START
                    | ServiceAccess::STOP
                    // start_diagnosis reads the configuration back through this handle.
                    | ServiceAccess::QUERY_CONFIG,
            )
            .map_err(|e| format!("cannot open service '{}': {}", name, e))?;
        let status = service
            .query_status()
            .map_err(|e| format!("cannot query service '{}': {}", name, e))?;
        if status.current_state == ServiceState::Running {
            println!("service '{}' is already running", name);
            return Ok(());
        }
        service
            .start::<&OsStr>(&[])
            .map_err(|e| format!("cannot start service '{}': {}", name, e))?;
        if let Err(error) = wait_for(
            &service,
            name,
            ServiceState::Running,
            "start",
            status.checkpoint,
        ) {
            return Err(format!("{}{}", error, start_diagnosis(&service)));
        }
        println!("service '{}' is running", name);
        Ok(())
    }

    fn stop_service(name: &str) -> Result<(), String> {
        let manager = manager(ServiceManagerAccess::CONNECT)?;
        let service = manager
            .open_service(
                OsStr::new(name),
                ServiceAccess::QUERY_STATUS | ServiceAccess::STOP,
            )
            .map_err(|e| format!("cannot open service '{}': {}", name, e))?;
        let status = service
            .query_status()
            .map_err(|e| format!("cannot query service '{}': {}", name, e))?;
        match status.current_state {
            ServiceState::Stopped => {
                println!("service '{}' is already stopped", name);
                return Ok(());
            }
            ServiceState::StopPending => {}
            _ => {
                service
                    .stop()
                    .map_err(|e| format!("cannot stop service '{}': {}", name, e))?;
            }
        }
        wait_for(
            &service,
            name,
            ServiceState::Stopped,
            "stop",
            status.checkpoint,
        )?;
        println!("service '{}' is stopped", name);
        Ok(())
    }

    fn query_service(name: &str) -> Result<(), String> {
        let manager = manager(ServiceManagerAccess::CONNECT)?;
        let service = manager
            .open_service(OsStr::new(name), ServiceAccess::QUERY_STATUS)
            .map_err(|e| format!("cannot open service '{}': {}", name, e))?;
        let status = service
            .query_status()
            .map_err(|e| format!("cannot query service '{}': {}", name, e))?;
        println!("service '{}': {}", name, state_name(status.current_state));
        Ok(())
    }

    fn wait_for(
        service: &windows_service::service::Service,
        name: &str,
        wanted: ServiceState,
        action: &str,
        checkpoint: u32,
    ) -> Result<(), String> {
        let started = Instant::now();
        let mut checkpoint = checkpoint;
        loop {
            let status = service
                .query_status()
                .map_err(|e| format!("cannot query service '{}': {}", name, e))?;
            if status.current_state == wanted {
                return Ok(());
            }
            if status.current_state == ServiceState::Stopped && wanted == ServiceState::Running {
                return Err(format!(
                    "service '{}' stopped while {}ing{}",
                    name,
                    action,
                    exit_code(status.exit_code)
                ));
            }
            if started.elapsed() > WAIT_TIMEOUT {
                return Err(format!(
                    "service '{}' is still {} after {}s",
                    name,
                    state_name(status.current_state),
                    WAIT_TIMEOUT.as_secs()
                ));
            }
            checkpoint = checkpoint.wrapping_add(1);
            let _ = checkpoint;
            std::thread::sleep(POLL_INTERVAL);
        }
    }

    fn exit_code(code: ServiceExitCode) -> String {
        match code {
            ServiceExitCode::Win32(0) => String::new(),
            ServiceExitCode::Win32(c) => {
                format!(" (Windows error {}, see 'dbgateway service query')", c)
            }
            ServiceExitCode::ServiceSpecific(c) => format!(" (service exit code {})", c),
        }
    }

    fn state_name(state: ServiceState) -> &'static str {
        match state {
            ServiceState::Stopped => "stopped",
            ServiceState::StartPending => "start pending",
            ServiceState::StopPending => "stop pending",
            ServiceState::Running => "running",
            ServiceState::ContinuePending => "continue pending",
            ServiceState::PausePending => "pause pending",
            ServiceState::Paused => "paused",
        }
    }

    define_windows_service!(ffi_service_main, service_main);

    fn service_main(_arguments: Vec<OsString>) {
        if let Err(e) = run_as_service() {
            eprintln!("dbgateway service: {}", e);
            note_start_failure(&e);
            std::process::exit(1);
        }
    }

    /// Where a service that could not start leaves its reason: next to its
    /// configuration, because the SCM discards the standard error of a service
    /// process and a customer cannot be asked to read an event log we do not use.
    fn start_error_file(config: &std::path::Path) -> PathBuf {
        config.with_file_name("service-error.log")
    }

    /// The configuration the SCM passed to this process, if it passed one.
    fn service_config_path() -> Option<PathBuf> {
        std::env::args()
            .skip_while(|a| a != "run")
            .skip(1)
            .collect::<Vec<String>>()
            .windows(2)
            .find(|pair| pair[0] == "--config" || pair[0] == "-c")
            .map(|pair| PathBuf::from(pair[1].clone()))
    }

    fn note_start_failure(message: &str) {
        let Some(config) = service_config_path() else {
            return;
        };
        let line = format!("{} {}\n", log::timestamp(), message);
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(start_error_file(&config))
        {
            let _ = std::io::Write::write_all(&mut file, line.as_bytes());
        }
    }

    fn dispatch(config: PathBuf) -> Result<(), String> {
        // The SCM passes the configuration path in the service command line,
        // which `run_as_service` reads from `std::env::args`.
        service_dispatcher::start(HANDLE_NAME, ffi_service_main).map_err(|e| {
            format!(
                "cannot start the service dispatcher ({}); 'service run' is only \
                 started by the service control manager, use 'dbgateway serve' \
                 to run in the foreground",
                e
            )
        })?;
        let _ = config;
        Ok(())
    }

    fn run_as_service() -> Result<(), String> {
        let config_path = std::env::args()
            .skip_while(|a| a != "run")
            .skip(1)
            .collect::<Vec<String>>();
        let config_path = match config_path
            .iter()
            .position(|a| a == "--config" || a == "-c")
        {
            Some(i) => PathBuf::from(
                config_path
                    .get(i + 1)
                    .ok_or("--config needs a file")?
                    .clone(),
            ),
            None => PathBuf::from(""),
        };
        let (tx, rx) = mpsc::channel::<()>();
        let status = service_control_handler::register(HANDLE_NAME, move |control| match control {
            ServiceControl::Stop | ServiceControl::Shutdown | ServiceControl::Preshutdown => {
                let _ = tx.send(());
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            _ => ServiceControlHandlerResult::NotImplemented,
        })
        .map_err(|e| format!("cannot register the service control handler: {}", e))?;
        report(
            &status,
            ServiceState::StartPending,
            ServiceControlAccept::empty(),
            ServiceExitCode::NO_ERROR,
            1,
            Duration::from_secs(30),
        )?;
        let started = (|| -> Result<crate::ServerHandle, String> {
            let config = if config_path.as_os_str().is_empty() {
                Config::parse("")?
            } else {
                Config::load(&config_path)?
            };
            log::init(
                Level::parse(&config.log.level),
                config.log.file.as_deref(),
                config.log.max_bytes,
            )?;
            crate::start(config)
        })();
        let handle = match started {
            Ok(handle) => handle,
            Err(e) => {
                let _ = report(
                    &status,
                    ServiceState::Stopped,
                    ServiceControlAccept::empty(),
                    ServiceExitCode::ServiceSpecific(1),
                    0,
                    Duration::ZERO,
                );
                return Err(format!("cannot start the gateway: {}", e));
            }
        };
        report(
            &status,
            ServiceState::Running,
            ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
            ServiceExitCode::NO_ERROR,
            0,
            Duration::ZERO,
        )?;
        let _ = rx.recv();
        report(
            &status,
            ServiceState::StopPending,
            ServiceControlAccept::empty(),
            ServiceExitCode::NO_ERROR,
            1,
            Duration::from_secs(30),
        )?;
        handle.shutdown();
        report(
            &status,
            ServiceState::Stopped,
            ServiceControlAccept::empty(),
            ServiceExitCode::NO_ERROR,
            0,
            Duration::ZERO,
        )?;
        Ok(())
    }

    fn report(
        status: &service_control_handler::ServiceStatusHandle,
        state: ServiceState,
        accepted: ServiceControlAccept,
        exit_code: ServiceExitCode,
        checkpoint: u32,
        wait_hint: Duration,
    ) -> Result<(), String> {
        status
            .set_service_status(ServiceStatus {
                service_type: ServiceType::OWN_PROCESS,
                current_state: state,
                controls_accepted: accepted,
                exit_code,
                checkpoint,
                wait_hint,
                process_id: None,
            })
            .map_err(|e| format!("cannot report service status: {}", e))
    }
}

#[cfg(not(windows))]
mod platform {
    use super::{InstallOptions, ServiceOptions, Verb};

    pub fn run(
        verb: Verb,
        _install: &InstallOptions,
        _service: &ServiceOptions,
    ) -> Result<(), String> {
        let verb = match verb {
            Verb::Run => "run",
            Verb::Install => "install",
            Verb::Uninstall => "uninstall",
            Verb::Start => "start",
            Verb::Stop => "stop",
            Verb::Query => "query",
        };
        Err(format!(
            "'dbgateway service {}' is only available on Windows. \
             Windows services are managed by the Service Control Manager; on \
             macOS use the launchd job in packaging/macos instead, and \
             'dbgateway serve' runs the gateway in the foreground on any \
             platform.",
            verb
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn finds_the_configuration_in_a_service_command_line() {
        let line = "\"C:\\Program Files\\DBGateway\\dbgateway.exe\" service run \
                    --config \"C:\\ProgramData\\DBGateway\\dbgateway.toml\"";
        assert_eq!(
            config_argument(line),
            Some(PathBuf::from("C:\\ProgramData\\DBGateway\\dbgateway.toml"))
        );
        assert_eq!(
            config_argument("dbgateway.exe service run --config=/etc/dbgw.toml"),
            Some(PathBuf::from("/etc/dbgw.toml"))
        );
        assert_eq!(config_argument("dbgateway.exe service run"), None);
        assert_eq!(config_argument(""), None);
        // A flag that only starts with the same letters is not the flag.
        assert_eq!(config_argument("dbgateway.exe --config-file x"), None);
    }

    fn config_file(dir: &std::path::Path) -> PathBuf {
        let path = dir.join("dbgateway.toml");
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(b"[server]\nlisten = [\"127.0.0.1:19790\"]\n")
            .unwrap();
        path
    }

    #[test]
    fn rejects_names_the_scm_cannot_store() {
        assert!(validate_name("dbgateway").is_ok());
        assert!(validate_name("").is_err());
        assert!(validate_name("a/b").is_err());
        assert!(validate_name("a\\b").is_err());
        assert!(validate_name(&"a".repeat(257)).is_err());
    }

    #[test]
    fn install_requires_an_absolute_existing_config() {
        let dir = std::env::temp_dir().join("dbgw-service-test-install");
        std::fs::create_dir_all(&dir).unwrap();
        let path = config_file(&dir);
        assert!(validate_config_path(&path).unwrap().is_absolute());
        assert!(validate_config_path(std::path::Path::new("dbgateway.toml"))
            .unwrap_err()
            .contains("absolute"));
        assert!(validate_config_path(&dir.join("missing.toml"))
            .unwrap_err()
            .contains("not found"));
    }

    #[test]
    fn parses_install_defaults_and_flags() {
        let dir = std::env::temp_dir().join("dbgw-service-test-parse");
        std::fs::create_dir_all(&dir).unwrap();
        let path = config_file(&dir);
        let args: Vec<String> = vec![
            "install".into(),
            "--config".into(),
            path.display().to_string(),
            "--name".into(),
            "dbgateway-test".into(),
            "--account".into(),
            "NT AUTHORITY\\LocalService".into(),
            "--manual".into(),
            "--no-start".into(),
        ];
        let (verb, install, service) = parse(&args).unwrap();
        assert_eq!(verb, Verb::Install);
        assert_eq!(install.name, "dbgateway-test");
        assert_eq!(service.name, "dbgateway-test");
        assert_eq!(install.display_name, DEFAULT_DISPLAY_NAME);
        assert_eq!(install.description, DEFAULT_DESCRIPTION);
        assert_eq!(
            install.account.as_deref(),
            Some("NT AUTHORITY\\LocalService")
        );
        assert!(!install.automatic);
        assert!(!install.start);
    }

    #[test]
    fn accepts_equals_syntax_and_query_aliases() {
        let dir = std::env::temp_dir().join("dbgw-service-test-equals");
        std::fs::create_dir_all(&dir).unwrap();
        let path = config_file(&dir);
        let args: Vec<String> = vec!["install".into(), format!("--config={}", path.display())];
        let (verb, install, _) = parse(&args).unwrap();
        assert_eq!(verb, Verb::Install);
        assert_eq!(install.config, path.canonicalize().unwrap());
        let args: Vec<String> = vec!["status".into()];
        assert_eq!(parse(&args).unwrap().0, Verb::Query);
    }

    #[test]
    fn rejects_unknown_verbs_and_options() {
        let dir = std::env::temp_dir().join("dbgw-service-test-unknown");
        std::fs::create_dir_all(&dir).unwrap();
        let path = config_file(&dir);
        assert!(parse(&["pause".to_string()])
            .unwrap_err()
            .contains("unknown service command"));
        assert!(parse(&[
            "install".to_string(),
            "--config".to_string(),
            path.display().to_string(),
            "--bogus".to_string(),
        ])
        .unwrap_err()
        .contains("unknown service option"));
        assert!(parse(&["install".to_string()])
            .unwrap_err()
            .contains("--config needs a file"));
        assert!(parse(&[
            "install".to_string(),
            "--config".to_string(),
            "dbgateway.toml".to_string(),
        ])
        .unwrap_err()
        .contains("absolute"));
        assert!(parse(&[
            "install".to_string(),
            "--config".to_string(),
            path.display().to_string(),
            "--password".to_string(),
            "x".to_string(),
        ])
        .unwrap_err()
        .contains("requires --account"));
    }

    #[test]
    fn non_windows_platform_reports_launchd() {
        if cfg!(windows) {
            return;
        }
        let dir = std::env::temp_dir().join("dbgw-service-test-platform");
        std::fs::create_dir_all(&dir).unwrap();
        let path = config_file(&dir);
        let args: Vec<String> = vec!["query".into()];
        let error = run_cli(&args).unwrap_err();
        assert!(error.contains("only available on Windows"));
        let args: Vec<String> = vec![
            "install".into(),
            "--config".into(),
            path.display().to_string(),
        ];
        assert!(run_cli(&args).unwrap_err().contains("launchd"));
    }
}
