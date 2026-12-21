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
* Not yet included: Windows service integration and installers.
