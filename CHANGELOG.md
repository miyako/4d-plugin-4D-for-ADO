# Changelog

## 0.1.0 — unreleased

* DBGateway protocol v1 with specification and test vectors.
* `dbgateway` service: loopback and TLS listeners, token authentication,
  mutual TLS, limits, idle and handshake timeouts, cancellation, optional
  pooling, JSON logs with secrets redacted, graceful shutdown, diagnostics
  commands (`info`, `check-config`, `drivers`, `test-connection`, `query`,
  `hash-token`).
* ODBC backend (Unicode API, dynamic driver-manager loading, chunked large
  values, multi-cursor support for single-statement drivers).
* Client library and 4D plugin with the 27 `DBGateway_*` commands and
  `DBGW_ERR_*` constants.
* OLE DB and ADO backends (Windows): a C++ COM bridge with one worker
  thread per connection; OLE DB cancellation through `ICommand::Cancel`;
  ADO cancellation reported as unsupported. `dbgateway info`,
  `test-connection` and `query` cover all three backends.
* Signed release pipeline: the Windows `DBGateway.4DX` is signed by the
  central `miyako/4d-windows-signing` workflow and re-verified before
  publication; macOS payloads are Developer ID signed and notarized.
* Windows service integration: `dbgateway service install|start|stop|query|
  uninstall` registers the gateway with the Service Control Manager, and
  `service run` is the SCM entry point with graceful shutdown on stop and
  shutdown controls.
* Windows packaging: a signed `dbgateway-<version>-windows-x64.zip` with
  service scripts and a reproducible manifest, and a signed Inno Setup
  installer, both produced by consumer-owned workflows through the central
  signer.
* The two Windows signing callers are checked offline against what the central
  signer accepts — pinned full commit, `workflow_dispatch` only, the artifact
  name it derives from the run, the exact approved file, and an OIDC token — so
  a mistake fails in CI instead of on the owner's first live dispatch.
* Not yet included: the gateway package and installer workflows stay inert
  until the central policy enrolls their callers and their repository
  variables are set.

### Fixed

* The setup executable no longer reports success when it did not register the
  service. The service script was started from `[Run]`, which ignores the exit
  code of what it starts, and Windows PowerShell 5.1 rejected the token
  generation inside it, so 0.1.4 installed cleanly and left no service. The
  script now seeds the token with a cryptographic generator and an explicit
  `byte[]`, and the installer runs it from `CurStepChanged` so a failure is
  reported. When the script does fail it now records the reason in
  `%ProgramData%\DBGateway\install-error.log`, because the setup runs it with
  its output hidden and a silent failure is what made 0.1.4 hard to diagnose.

* The Windows package workflow no longer dies printing the signer's subject:
  the console there is not UTF-8, so the Japanese subject of a real signature
  raised `UnicodeEncodeError` after the evidence had already verified, and the
  run looked like a verification failure.

* `service install` updates a service that already exists (same path, new
  binary) instead of failing, and the setup program stops a running service
  before it replaces `dbgateway.exe` and keeps
  `%ProgramData%\DBGateway\dbgateway.toml` instead of issuing a new token,
  so upgrading an installation no longer breaks existing clients.
* `service install` arms SCM recovery, so an unexpected stop is restarted after
  5 s, 30 s and then every 5 minutes instead of leaving the gateway down until
  someone notices.
* The log file rotates at `log.max_bytes` (16 MiB by default) and keeps one
  previous generation, so an unattended gateway cannot fill the disk; `0` keeps
  a single unbounded file for an external collector.
* `service start` prints the last lines of the configured log file when the
  service does not reach running, and the guide no longer claims the gateway
  writes to the Windows event log — it does not.

