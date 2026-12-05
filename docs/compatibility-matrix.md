# Compatibility matrix

Only combinations that were actually run are marked **Tested**. Everything
else is **Untested**: it may work, but no claim is made. Update this file
whenever a provider is tested (specification §23.10), with the versions used.

## Platforms

| Component | Platform | Status |
|---|---|---|
| Gateway | Linux x86-64 (Ubuntu 24.04) | Tested — development and CI only, not a supported deployment target |
| Gateway | macOS universal (arm64 + x86-64) | Builds in CI; arm64 slice tested end to end in CI (macos-latest) |
| Gateway | Windows x86-64 | Builds in CI; tested end to end in CI (windows-latest) |
| Plugin | macOS universal `.bundle` | Tested in CI with tool4d 21.1 (arm64): offline tests and end to end with PostgreSQL |
| Plugin | Windows x86-64 `.4DX` | Tested in CI with tool4d 21.1: offline tests and end to end with PostgreSQL |
| 4D | tool4d 21.1 (test project `compatibilityVersion` 2101) | Tested in CI; full 4D (non-headless, compiled mode, preemptive callers) untested |

## Backends

| Backend | Platform | Status |
|---|---|---|
| ODBC | Windows, macOS | Implemented; see drivers below |
| OLE DB | Windows | Implemented. Any registered provider through the OLE DB service components (`IDataInitialize`). Cancellation through `ICommand::Cancel`. Selected with `DBGW_Backend=oledb`. |
| ADO | Windows | Implemented (ADODB, `msado15.dll`). Cancellation is reported as unsupported (synchronous execution); command timeouts apply. Connection strings containing `Provider=` select this backend unless `DBGW_Backend` says otherwise. |
| OLE DB / ADO on macOS | macOS | Not applicable: COM exists only on Windows; requests fail with 1025. |

## OLE DB providers

| Provider | Through | Status | Notes |
|---|---|---|---|
| Microsoft OLE DB Provider for ODBC (MSDASQL) | psqlODBC Unicode (Chocolatey `psqlodbc` 18.0.8), runner-image PostgreSQL | **Tested in CI** (`windows-com-tests`), both ADO and OLE DB | Types, every parameter kind (including long text and 20 KB binary), Unicode, provider errors with SQLSTATE, several open selections, connect errors, command timeout, OLE DB cancel. |
| Microsoft OLE DB Driver for SQL Server (MSOLEDBSQL) | — | Untested | |
| Microsoft Access Database Engine (ACE.OLEDB) | — | Untested | |
| Oracle Provider for OLE DB | — | Untested | |

Known limits of the COM backends:

* OLE DB fetches `DBTYPE_DBTIME` columns as hours, minutes and seconds;
  fractional seconds of TIME columns are not returned (timestamps keep them).
* ADO returns date/time values as OLE automation dates; fractions below a
  millisecond are lost.
* ADO returns NUMERIC/DECIMAL values as `VT_DECIMAL`, which holds at most
  28–29 significant digits; longer values lose their last digits (ADO
  behaviour, as in the legacy ADO-based product). OLE DB reads them as text
  and keeps every digit: use `DBGW_Backend=oledb` for wider numerics.
* Values are fetched whole (no chunking), bounded by `limits.max_cell_bytes`.

## ODBC drivers

| Driver | Version | Driver manager | Status | Notes |
|---|---|---|---|---|
| PostgreSQL Unicode (psqlODBC) | 16.00.0000, server 16.15 | unixODBC 2.3.12, Linux | **Tested** | Unicode values, identifiers and error text (BMP and supplementary plane), numeric/temporal/binary types, deferred large text. |
| SQLite3 ODBC (Christian Werner) | 0.99991 | unixODBC 2.3.12, Linux | **Tested, ASCII only** | The Debian build exports only ANSI functions; unixODBC narrows UTF-16 to the locale code page, so non-ASCII text is corrupted by the driver manager. All non-Unicode API tests pass. Do not use for non-ASCII data. |
| Microsoft ODBC Driver 17/18 for SQL Server | — | Windows / unixODBC macOS | Untested |
| Oracle Instant Client ODBC | — | — | Untested |
| MySQL Connector/ODBC (Unicode driver) | — | — | Untested |
| MariaDB Connector/ODBC | — | — | Untested |
| Microsoft Access Database Engine (ACE) ODBC | — | Windows | Untested |
| PostgreSQL Unicode (psqlODBC) | Homebrew `psqlodbc` / Chocolatey `psqlodbc`, server 16 (macOS) and runner-image PostgreSQL (Windows) | unixODBC (macOS), Windows ODBC | **Tested in CI** | Through the plugin in tool4d: LongInt, Text, Real, Date and Blob parameters, Unicode text, Blob, date, time, overflow and backend errors. |

## Driver requirements

* The gateway calls only the Unicode (`W`) ODBC functions. A driver that
  implements only ANSI functions works for ASCII data only (see SQLite above).
* On macOS the gateway looks for unixODBC first, then iODBC. Drivers built for
  one driver manager usually do not load in the other.
* The gateway process and the driver must have the same architecture
  (a universal gateway runs arm64 natively; an x86-64-only driver needs the
  gateway started under Rosetta, e.g. `arch -x86_64 dbgateway serve`).
* Database vendor drivers are not bundled.
