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
* Not yet included: OLE DB and ADO backends, Windows service integration,
  installers, signed releases.
