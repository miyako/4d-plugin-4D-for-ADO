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

* The silent install could still die on the very first cmdlet of a Windows
  PowerShell 5.1 session, which reports its own type data as already present
  when PowerShell 7's module path is inherited from whatever started the setup.
  The script now drops that path and gives 5.1 one harmless cmdlet before errors
  become fatal, and the installer retries the script once -- the same second
  attempt that succeeded by hand on the runner.
* The installer registered the service and the service exited with status 1: the
  generated configuration pointed `log.file` at
  `...\dbgateway.toml\dbgateway.log`, a directory that cannot exist, because
  the script escaped the configuration file path where it meant its parent. The
  log now sits beside the configuration, and `dbgateway` creates a missing log
  directory instead of refusing to start.
* Diagnosing that took three releases because nothing said why. `service
  install` and `service start` now read the service configuration back (they
  were opened without `QUERY_CONFIG`, so the diagnosis they already had never
  printed), show the last lines of the service log, and show what the service
  itself recorded in `service-error.log` beside its configuration; the setup
  script records the reason it gave up in `%ProgramData%\DBGateway\install-error.log`;
  and the setup workflow prints all three logs when a silent install ends
  without a service.
* The installer starts the service script from `CurStepChanged` rather than
  `[Run]`, which ignores the exit code of what it starts; the setup executable
  no longer reports success when it did not register the service.
* The generated token comes from a cryptographic generator into an explicit
  `byte[]`: the earlier pipeline form cannot bind in Windows PowerShell 5.1, the
  shell the installer actually runs, and `Get-Random` was the wrong tool for a
  client token in any case.
* `verify-windows` printed the signer's Japanese subject on a Windows console
  under a cp1252 code page and crashed with a `UnicodeEncodeError`; the report
  tools now reconfigure their streams to UTF-8.
