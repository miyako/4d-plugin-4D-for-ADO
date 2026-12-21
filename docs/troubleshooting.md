# Troubleshooting

Start on the gateway machine with `dbgateway info`, `dbgateway drivers` and
`dbgateway test-connection - ` (connection string on standard input). If the
connection works there but not from 4D, the problem is between 4D and the
gateway; otherwise it is between the gateway and the database.

| Symptom | Error | Check |
|---|---|---|
| `Connect` returns 0 at once | 1003 | Is the gateway running? Right host and port? Firewall? `dbgateway info` shows the listeners. |
| Remote connect fails | 1007 | Certificate not trusted (use `DBGW_GatewayCA` for a private CA), name mismatch (`DBGW_GatewayServerName`), or the client was told `tcp://` for a remote host. |
| | 1008 | Token missing or wrong. Compare `dbgateway hash-token` of the client's token with `auth.token_sha256`. |
| | 1026 | `server.max_clients` reached. |
| Connect fails with database message | 1020 | Driver name, server, credentials. Reproduce with `dbgateway test-connection`. |
| "backend unavailable" | 1025 | On macOS, `Provider=` in the string selects ADO, which exists only on Windows; use an ODBC string or `DBGW_Backend=odbc`. On Windows, `dbgateway info` says whether ADO (`ADODB.Connection`) and OLE DB (service components) are registered. No ODBC driver manager found on macOS: install unixODBC or set `odbc.driver_manager`. |
| ADO query cannot be cancelled | — | ADO runs statements synchronously; use `DBGW_CommandTimeout`, or `DBGW_Backend=oledb` with the same `Provider=` string to get cancellation. |
| Unknown option | 1009 | A misspelled `DBGW_` attribute. |
| Accented or Asian characters become `?` or garbage | — | The ODBC driver is ANSI-only or set to a non-Unicode mode. Use the driver's Unicode variant (e.g. "PostgreSQL Unicode", MySQL "Unicode Driver"). See the compatibility matrix. |
| Driver fails to load on macOS | 1020 / 1019 | Architecture mismatch (arm64 gateway, x86-64 driver) or driver built for the other driver manager (iODBC vs unixODBC). |
| Commands fail with 1004 after a while | 1004 | Gateway restarted or `server.idle_timeout_secs` closed the idle session. Reconnect. |
| Long query fails | 1006 | `DBGW_CommandTimeout` or `limits.query_timeout_secs`; `DBGW_NetworkTimeout` must be longer than the query. |
| Large values fail | 1017 | `limits.max_blob_bytes`, `max_cell_bytes`, `max_buffered_bytes`. |
| `%1` not replaced | 1015 / 1016 | Parameters are cleared after each successful statement; add them again. `%01` and `%0` are invalid. |
| Getter returns nothing | 1010 | Call `DBGateway_NextRow` before the first getter. |
| Windows: the service starts and stops again at once | — | `dbgateway.exe service query` shows the state and `dbgateway.exe service start` prints the last lines of the log file when the service does not reach running. The gateway writes nothing to the Windows event log; the reason is only in `[log] file`. Run `dbgateway.exe service run --config <file>` from a console to see it live. |
| Windows: `service install` refuses the configuration | — | The path must be absolute (the SCM starts the service in `C:\Windows\System32`) and must pass `dbgateway.exe check-config`. |
| Windows: clients cannot connect to the service | 1003 | The service account may lack access to the ODBC driver or to files the connection string names; try `-Account` with a dedicated account and check the log. |
| Windows: two services fight over port 19790 | 1026 | Only one gateway can own a port: `server.listen` must be unique per service instance. |

Gateway log lines are JSON with `session`, `conn` and `code` fields; raise
`log.level` to `debug` to see each request.
