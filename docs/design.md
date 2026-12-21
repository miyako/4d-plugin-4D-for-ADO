# Design document

This document covers the items required by §23.5 of the developer
specification: protocol framing and schema, connection-string parsing,
backend interface, canonical values, the parameter-tag scanner, handle and
resource ownership, and COM threading. Section numbers in source comments
(`docs/design.md §n`) refer to this file.

Behaviour that the specification leaves open is listed, with the decision
taken, in the [ambiguity register](ambiguity-register.md).

## 1. Components

```
4D process ──► DBGateway plugin (.bundle / .4DX)
                 C++ layer: plugin/src/DBGateway-4dplugin.cpp
                 Rust client: crates/dbgw-client (static library, C ABI)
                     │  DBGateway protocol v1 (TCP, TLS for remote)
                     ▼
               dbgateway service (crates/dbgateway)
                 session ─► connection ─► cursor
                     │
                     ▼
               backend: ODBC (Windows, macOS), OLE DB and ADO (Windows)
```

| Crate / directory | Role |
|---|---|
| `crates/dbgw-protocol` | Frame codec, message schema, error codes, canonical values, `%n` scanner, connection-string splitter. Shared by client and gateway. |
| `crates/dbgateway` | The service: listeners, TLS, authentication, sessions, limits, cancellation, pooling, logging, backends, diagnostics CLI. |
| `crates/dbgw-client` | Client used by the plugin: handle tables, per-process error state, conversion to 4D types, parameter lists, C ABI (`ffi.rs`). |
| `plugin/` | 4D plugin: manifest, constants, CMake build on top of the pinned template, C++ marshaling between 4D parameters and the C ABI. |
| `tests/integration` | End-to-end tests: real gateway process, real ODBC drivers. |
| `tests/plugin-harness` | Runs the C++ plugin layer against a stand-in for the 4D runtime. |

The plugin never talks to a database directly; every database call goes
through a gateway, also in local mode (a gateway on `127.0.0.1`). This keeps
one code path, keeps driver crashes out of the 4D process, and lets the
gateway run with a different bitness or account than 4D.

## 2. Protocol framing and schema

Full specification: [`protocol/specification.md`](../protocol/specification.md).
Summary:

* TCP, one session per connection, optionally wrapped in TLS 1.2+ (rustls).
* 16-byte big-endian frame header: magic `DG`, major version, frame kind
  (JSON control / blob chunk), flags (`MORE`), `aux` (number of blobs after a
  JSON frame), request id, payload length.
* A message is one JSON frame followed by `aux` blobs; blobs are split into
  chunks (1 MiB written, 4 MiB accepted) so binary data is never base64 encoded
  and never needs to be held twice.
* Requests are `{"op": ..., "args": {...}}`; responses `{"ok": true, "result": ...}`
  or `{"ok": false, "error": {"code", "category", "message", "backend", "sqlstate", "native_code", "operation", "retryable"}}`.
* Values are externally tagged JSON (`{"int": 5}`, `{"date": [2024, 2, 29]}`,
  `{"binary": 0}`, ...). Large cells are returned as `{"deferred": {...}}` and
  fetched on demand with `get_value`.
* Version negotiation: the client sends its major/minor in `hello`; a different
  major is refused with error 1023 before anything else happens.
* Every limit (JSON size, blob size, total blob bytes, blob count, rows per
  fetch, bytes per fetch, buffered bytes, cursors, connections, clients) is
  enforced on the receiving side before allocation.

## 3. Connection-string parsing

`DBGateway_Connect(host; connStr)`:

1. `connStr` is split into `key=value` attributes (`;` separated; values may be
   wrapped in `{}` (ODBC), `""` or `''` (OLE DB); a doubled closing delimiter
   escapes it). Splitting is only used to find attributes; the native string is
   forwarded unchanged.
2. Attributes whose key begins with `DBGW_` are removed and interpreted by the
   plugin or gateway (table below). An unknown `DBGW_` key is an error (1009),
   so a typo cannot silently change behaviour.
3. The backend is chosen by `DBGW_Backend` (`odbc`, `oledb`, `ado`) if present.
   Otherwise the legacy rule applies: a `Provider=` attribute means `ado`
   (the 2004 product passed such strings to ADO), anything else means `odbc`.
4. Everything else is forwarded byte-for-byte to the backend, in its original
   order.

| Attribute | Meaning | Default |
|---|---|---|
| `DBGW_Backend` | `odbc`, `oledb`, `ado` | legacy rule |
| `DBGW_LoginTimeout` | Seconds for the database login | gateway `limits.login_timeout_secs` (30) |
| `DBGW_CommandTimeout` | Seconds per statement (0 = driver default) | gateway `limits.query_timeout_secs` |
| `DBGW_AppName` | Application name shown in gateway logs | none |
| `DBGW_NullPolicy` | `empty` or `error` (see register A-07) | `empty` |
| `DBGW_FetchRows` | Rows per fetch round trip, 1–10000 | 100 |
| `DBGW_GatewayToken` | Token for gateway authentication (or env `DBGATEWAY_TOKEN`) | none |
| `DBGW_GatewayTLS` | `auto`, `require`, `disable` | `auto` |
| `DBGW_GatewayCA` | PEM CA bundle that replaces the system roots | system roots |
| `DBGW_GatewayServerName` | Name to verify in the gateway certificate | host part |
| `DBGW_ClientCert`, `DBGW_ClientKey` | PEM client certificate and key (mutual TLS) | none |
| `DBGW_ConnectTimeout` | Seconds to reach the gateway | 10 |
| `DBGW_NetworkTimeout` | Seconds to wait for any gateway reply | command timeout + 60, else 600 |

The `host` argument: empty means `127.0.0.1:19790`; otherwise `host[:port]`,
`[ipv6]:port`, optionally prefixed `tls://` (TLS required) or `tcp://`
(plaintext, accepted for loopback addresses only). With `auto`, TLS is used for
every non-loopback address and plaintext for loopback.

Secrets (`PWD`, `Password`, tokens, keys) are redacted wherever a connection
string is logged or echoed in an error message.

## 4. Backend interface

`crates/dbgateway/src/backend/mod.rs` defines four traits:

* `Backend` — `name()`, `availability()` (whether its native library loads),
  `open(conn_str, options) -> Connection`.
* `Connection` — `query`, `exec` (with bound parameters), `capabilities`,
  `canceller`, `reset` (for pooling), `max_active_statements`.
* `Cursor` — `columns`, `next_row` (returns `Cell`s), `read_cell` for deferred
  large values, `close`.
* `Canceller` — thread-safe; `cancel()` may be called from the cancel
  connection while another thread is inside `query`/`next_row`.

A backend reports what it can do through the protocol's `capabilities`
object; the gateway does not pretend capabilities exist. When a backend's
library is missing (no ODBC driver manager) or the backend is not built for
the platform (OLE DB / ADO outside Windows, and currently on Windows too), the
`open` request fails with **1025 backend unavailable** and the reason. There
are no placeholder backends.

### ODBC

* The driver manager is loaded at run time (`libloading`): `odbc32.dll` on
  Windows; on macOS unixODBC (`libodbc.2.dylib`, Homebrew paths) and then
  iODBC; `libodbc.so.2` on Linux (development/CI). `odbc.driver_manager` in the
  configuration overrides the search. Not linking at build time means the
  gateway starts and reports a clear error when no driver manager is installed.
* Only the wide (`W`) entry points are used. Text is UTF-16 on the wire to the
  driver (with 4-byte `SQLWCHAR` handling for iODBC). Invalid UTF-16 from a
  driver is reported as an error, never silently replaced.
* Long values are read with chunked `SQLGetData`; decimals are read as text to
  keep their exact digits; time values are read as text so fractional seconds
  survive drivers that truncate `SQL_TIME_STRUCT`.
* Drivers that allow one active statement per connection
  (`SQL_MAX_CONCURRENT_ACTIVITIES = 1`) get the legacy multi-cursor behaviour by
  materializing the other open cursors (bounded by `limits.max_buffered_bytes`)
  before a new statement runs.
* Cancellation uses `SQLCancel` on the statement handle from the cancel thread.

### OLE DB and ADO (Windows)

Separate adapters in a C++ COM bridge (`native/windows-com-bridge`), compiled
by `crates/dbgateway/build.rs` with MSVC and linked into the Windows gateway.
`dbgw_com.h` is the C contract; `crates/dbgateway/src/backend/com.rs` wraps it
behind the same `Backend` / `Connection` / `Cursor` traits as ODBC.

* **Threads and apartments.** Every gateway connection owns one worker thread
  (`Worker` in `common.cpp`) that initializes COM once and on which every
  COM object of that connection is created, used and released. Gateway
  threads hand work to it and wait. ADO classes are registered with the
  *Apartment* threading model, so ADO workers are single-threaded
  apartments; OLE DB workers join the multithreaded apartment. No interface
  pointer crosses to another apartment.
* **Cancellation.** OLE DB: the command being executed is published under a
  mutex and `ICommand::Cancel` is called on it from the cancel thread (the
  multithreaded apartment allows this). ADO: `Command.Cancel` only stops
  asynchronous operations, and asynchronous execution does not report rows
  affected, so ADO executes synchronously and reports
  `capabilities.cancellation = false`; command timeouts still apply.
* **ADO** uses `#import` of the system `msado15.dll` (path written by the
  build script into `ado_import.h`): `Connection.Open`, `Command` with
  `CreateParameter` (`adVarWChar`/`adLongVarWChar`, `adSmallInt`,
  `adInteger`, `adDouble`, `adDBDate`, `adVarBinary`/`adLongVarBinary`),
  server-side forward-only recordsets and the `Errors` collection
  (description, SQLSTATE, native error). It is its own adapter, not a layer
  over OLE DB, because ADO applies its own coercions and error collection.
* **OLE DB** creates the data source through `IDataInitialize::GetDataSource`
  (standard `Provider=...` strings, service components), sets
  `DBPROP_INIT_TIMEOUT` and `DBPROP_COMMANDTIMEOUT`, declares parameter types
  with `ICommandWithParameters::SetParameterInfo` and binds them through a
  parameter accessor. Columns are fetched in ordinal order with one accessor
  each: `DBTYPE_WSTR` (by reference) for text and exact decimals,
  `DBTYPE_BYTES` (by reference) for binary, `DBDATE`/`DBTIME`/`DBTIMESTAMP`
  structures, and `VARIANT` for numbers and booleans. Errors come from
  `IErrorRecords` and `ISQLErrorInfo`.
* **Values.** `VT_DECIMAL` and `VT_CY` become exact decimal text; text is
  UTF-16 throughout and decoded strictly (unpaired surrogates → 1012).
* **Cursors.** Both adapters report `multiple_active_cursors = false`; the
  session materializes an open selection before another statement runs, as
  for single-statement ODBC drivers.
* **Reset before pooling.** OLE DB aborts any transaction through
  `ITransaction::Abort`; ADO calls `RollbackTrans` and ignores the error when
  none is active.

## 5. Parameter-tag scanner

`crates/dbgw-protocol/src/sqltags.rs`. The SQL passed to `DBGateway_Select` and
`DBGateway_Execute` is scanned once; `%n` tags outside literals, quoted
identifiers and comments are replaced by native `?` markers, and the parameter
values are bound with the driver's own binding (`SQLBindParameter`). Values are
never formatted into SQL text.

Lexical rules (baseline dialect):

* `'...'` string literal, `''` escapes a quote;
* `"..."` quoted identifier, `""` escapes;
* `[...]` bracketed identifier, `]]` escapes;
* `` `...` `` backtick identifier;
* `-- ...` to end of line; `/* ... */` (not nesting);
* outside those, `%` followed by ASCII digits is a tag; `%` followed by
  anything else is ordinary text (`a % b`).

Errors (1016 tag syntax): unterminated literal/identifier/comment, `%0`,
leading zeros (`%01`), tags above 32767, and native `?` markers mixed with
tags in one statement. A tag used twice is bound twice. If the SQL has tags
and the connection has no parameter for one of them: 1015.

## 6. Error state

* Every connection has a last error (code, text). A command that succeeds on a
  connection clears it; a failing command replaces it.
* Every 4D process has a connection-less last error, read with
  `DBGateway_ErrorCode(0)` / `DBGateway_ErrorString(0)`. It receives errors
  that have no live connection: failed `Connect`, invalid connection or
  selection handles. A successful `Connect` clears it.
* `ErrorString` is `[backend] [SQLSTATE] [native N] message`, with the parts
  that are unknown omitted.
* Codes are stable numbers 1001–1026, exported as constants `DBGW_ERR_*`.
  See the [user guide](user-guide.md#error-codes).

## 7. Canonical values and the conversion matrix

Values on the wire: `null`, `bool`, `int` (i64), `decimal` (exact text),
`float` (f64; NaN/±Infinity as strings), `text` (UTF-8), `date`, `time`
(with nanoseconds), `timestamp`, `binary` (attached blob), `deferred`.

The client converts with these rules (`crates/dbgw-client/src/convert.rs`):

| From \ getter | Text/String | Integer (16-bit) / LongInt (32-bit) | Real | Date | Time | Blob | Picture |
|---|---|---|---|---|---|---|---|
| NULL | `""` | 0 | 0 | `!00-00-00!` | `?00:00:00?` | empty | empty |
| bool | `True` / `False` | 1 / 0 | 1 / 0 | error | error | error | error |
| int | decimal digits | range-checked (1013) | exact if representable | error | error | error | error |
| decimal | exact text | parsed, rounded half away from zero, range-checked | parsed | error | error | error | error |
| float | shortest round-trip text | rounded half away from zero, range-checked | as is | error | error | error | error |
| text | as is | parsed as integer or decimal, rounded, range-checked | parsed | `YYYY-MM-DD[ time]` | `HH:MM:SS[.f]` | UTF-8 bytes | error |
| date | `YYYY-MM-DD` | error | error | as is | error | error | error |
| time | `HH:MM:SS[.f]` | error | error | error | seconds (fraction truncated) | error | error |
| timestamp | `YYYY-MM-DD HH:MM:SS[.f]` | error | error | date part | time part | error | error |
| binary | error (1012) | error | error | error | error | bytes | 4D picture from bytes |

NULL behaviour can be switched to an error with `DBGW_NullPolicy=error`.
A getter that fails leaves the 4D variable unchanged and records the error.

Parameters: String/Text → text; Integer/LongInt → int; Real → float; Date →
date (the empty date binds SQL NULL); Blob → binary; Picture → binary
containing the picture's first stored representation (codec bytes as 4D
stores them).

## 8. Handles and resource ownership

* Connection and selection handles are positive Longints from one global
  counter that starts at a random value and is never reused in the life of the
  plugin, so a stale handle is reported as invalid rather than reaching an
  unrelated object.
* Handles are valid in every 4D process (the legacy API had no per-process
  rule); calls on one connection are serialized by a mutex.
* A selection belongs to its connection. `DBGateway_Close` closes its
  selections. Closing a connection whose gateway is gone succeeds silently.
* When a 4D process ends (`kCloseProcess`), its process error entry and its
  worker thread are released; connections stay open because another process
  may use them. On `kDeinitPlugin` all connections are closed and threads
  joined.
* Gateway side: a session owns its connections, a connection its cursors;
  everything is released when the session ends for any reason (client
  close, network error, idle timeout, shutdown). Pooling (off by default)
  returns a connection only after all its cursors are closed and `reset`
  succeeded; the pool key includes the full native connection string.

## 9. Threading in the plugin

All 27 commands are declared `threadSafe: false` (cooperative processes),
matching the original product. A command that waits for the network does not
block the whole 4D application: each 4D process has a worker thread that
performs the blocking client call while the 4D process yields with
`PA_PutProcessToSleep`, polling for completion (a 3 ms fast path handles
quick calls without yielding). The worker never calls the 4D runtime; only the
4D process thread reads or writes 4D parameters. The module is pinned on
`kInitPlugin` so that worker threads never outlive mapped code.

## 10. Gateway sessions, limits and shutdown

* One thread per session; `server.max_clients` caps sessions.
* The handshake must complete within `server.handshake_timeout_secs`; idle
  sessions are closed after `server.idle_timeout_secs`.
* Non-loopback listeners require TLS and `auth.mode = "token"`; the
  configuration is rejected otherwise. Tokens are stored as SHA-256 hashes;
  failed authentication is delayed and the session closed after three failures.
* Cancellation: the `hello` reply carries a random cancel key; a second
  connection sends `cancel {session, key}` and the gateway calls the
  backend's canceller for that session's running statement.
* Shutdown (Ctrl-C, SIGTERM, service stop): listeners close, running requests
  get `server.shutdown_grace_secs` to finish, then sessions are closed and all
  database connections released.
* Service managers are thin adapters over that shutdown path: macOS uses the
  launchd job in `packaging/macos`, and on Windows `dbgateway service install`
  registers the executable with the Service Control Manager, whose `service
  run` entry point reports start, running and stop states and turns a stop or
  shutdown control into the same graceful shutdown. Nothing in the server
  depends on either adapter.
* The Windows adapter also arms SCM recovery, so a gateway that dies without
  being asked to is restarted after 5 s, 30 s and then every 5 minutes; an
  operator-requested stop is a normal stop, not a failure, and is not restarted.
* Logging is JSON lines to standard error or to `log.file`. A file log rotates
  at `log.max_bytes` and keeps one previous generation, because the machines
  this runs on are usually not watched.

## 11. Windows packaging and signing

* The release publishes two Windows assets: `dbgateway-<VERSION>-windows-x64.zip`
  (the executable, the install and uninstall scripts, an example configuration
  and a README) and `DBGateway-<VERSION>-windows-x64-setup.exe`, the same tree
  wrapped in an Inno Setup installer that runs those scripts.
* Both artifacts are signed by the central signer in `miyako/4d-windows-signing`,
  which accepts portable executables only. That is why the installer is Inno
  Setup rather than MSI: a PE can be signed, an MSI cannot enter that pipeline.
* Each signed file is its own caller. The central policy approves an exact file
  set per caller workflow, and the signer's `caller_file_sets` keeps the two
  apart even though both callers present the same repository subject. The setup
  therefore does not rebuild the executable: it consumes the already signed ZIP,
  so the installer embeds the bytes the signer approved.
* Both callers need a signer revision that supports `caller_file_sets`, which is
  newer than the revision the plugin release uses. That is the reason for the
  repository-specific credential described in `docs/signing/activation.md`; it
  authorizes this repository's two gateway workflows and nothing else.
* A package records what signed it in `PACKAGE.json`, and `verify-package`
  refuses a package without that record. A rehearsal package — built without
  signing — therefore cannot be published by accident.
