# Test plan

Maps the test strategy of specification §18 and the acceptance criteria of §19
to concrete tests. Status: **Pass** = automated and passing in the
development environment (Linux x86-64); **Pending** = needs a platform or
driver not available there.

## How to run

```bash
cargo test --workspace
```

PostgreSQL (Unicode ODBC driver) tests run when `DBGW_TEST_PG` holds an ODBC
connection string, for example:

```bash
DBGW_TEST_PG="Driver={PostgreSQL Unicode};Server=127.0.0.1;Port=5432;Database=dbgw_test;Uid=postgres" cargo test --workspace
```

Plugin layer against the mock 4D runtime (Linux/macOS):

```bash
tests/plugin-harness/run.sh
```

4D test project with tool4d (macOS/Windows, after building the plugin):
run `plugin/DBGateway-test/Project/DBGateway.4DProject` with
`--startup-method=test_all`; it prints `PASS`. The end-to-end part runs only
when `plugin/DBGateway-test/Resources/integration.json` exists (see
`test_integration.4dm`).

## Unit tests

| Area | Location | Covers |
|---|---|---|
| Frames | `dbgw-protocol/src/frame.rs` | header encode/decode, chunking, MORE flag, every limit, bad magic/version/kind, truncated input |
| Messages | `dbgw-protocol/src/messages.rs` | schema round trips, unknown ops rejected |
| Values | `dbgw-protocol/src/value.rs` | JSON form of every value kind, NaN/Infinity, binary indexes |
| Tag scanner | `dbgw-protocol/src/sqltags.rs` | literals, identifiers, comments, repeated tags, malformed tags, `?` mixing, Unicode SQL |
| Connection strings | `dbgw-protocol/src/connstr.rs` | quoting, `DBGW_` removal, unknown keys, backend rule, redaction |
| Conversions | `dbgw-client/src/convert.rs` | the full matrix of design §7, overflow, rounding |
| Host parsing / TLS mode | `dbgw-client/src/net.rs` | host forms, IPv6, prefixes, loopback detection |
| Configuration | `dbgateway/src/config.rs` | defaults, remote-requires-TLS-and-token, bad hashes |

## Integration tests (`tests/integration`)

| Spec | Test | Status |
|---|---|---|
| §18.1 API compatibility | `legacy_api.rs`: `manual_example_pattern_and_first_next_row`, `empty_result_and_no_current_row`, `field_index_is_zero_based_and_checked`, `many_rows_cross_batches`, `all_getters`, `handles_are_validated`, `close_connection_invalidates_selections`, `interleaved_selections_keep_their_position`, `select_on_non_query_gives_zero_columns` | Pass (SQLite ODBC) |
| §18.1 errors | `backend_errors_are_reported_and_cleared`, `connect_failures`, `process_errors_are_per_process`, `null_policy_error` | Pass |
| §18.2 Unicode | `unicode_pg.rs`: `unicode_values_identifiers_and_errors` (BMP, supplementary plane, combining marks, RTL, in values, identifiers and error text), `long_unicode_text_is_deferred_and_intact`, `unicode_connection_string_attribute` | Pass (psqlODBC Unicode) |
| §18.3 Parameters | `all_parameter_kinds`, `integer_parameter_range`, `tag_rules`, `injection_payload_is_bound_not_executed` | Pass |
| §18.4 Binary | `large_blob_round_trip_deferred` (all 256 byte values, multi-MiB, chunked + deferred), `numeric_temporal_and_binary_types` | Pass |
| §18.6 Network | `network.rs`: `gateway_unavailable`, `client_refuses_plaintext_to_remote_host`, `gateway_restart_invalidates_handles`, `token_authentication`, `tls_server_and_client_verification`, `mutual_tls`, `malformed_and_oversized_frames_are_rejected`, `idle_timeout_releases_session`, `concurrent_clients`, `cancel_running_query`, `graceful_shutdown_is_bounded`, `info_reports_backends` | Pass |
| §5.2, §5.3 OLE DB and ADO | `windows_com.rs` (both backends): `types_round_trip`, `parameters_of_every_kind`, `errors_carry_provider_details`, `several_selections_at_once`, `bad_connection_reports_connect_error`, `command_timeout_applies`, `oledb_cancel_running_query`, `ado_reports_cancellation_unsupported`. Needs `DBGW_TEST_COM`. | CI: `windows-com-tests` (MSDASQL + psqlODBC) |
| §15 Logs | `logging.rs`: `passwords_and_tokens_are_not_logged` | Pass |
| §7 Plugin marshaling | `tests/plugin-harness` (every command through `PluginMain` with 4D parameter slots; Unicode mode with psqlODBC) | Pass (mock runtime) |
| §7 Plugin in 4D | `plugin/DBGateway-test` (`test_offline`; `test_integration` only with `Resources/integration.json`) | CI: *Build and Test* workflow, tool4d on macOS and Windows |
| §18.6 Windows service | `windows-service` job in `gateway.yml`: relative and missing configuration refused, absent service refused by `query`, install, listen, stop, start, install over the existing service (update path), log file written, uninstall | CI: `windows-service` (windows-latest) |
| §18.6 Package contract | `scripts/tests/test_gateway_windows.py`: evidence binding (run, attempt, commit, caller workflow, digests, signature block), the recorded real signer output from run 50761797035, reproducible ZIP, manifest self-check, rehearsal archives that `verify-package` refuses | CI: `pipeline-drift` |
| §18.6 Installer | `Windows gateway installer`: silent install with `/TASKS=service`, service listening, installed binary identical to the packaged one, silent uninstall, service gone. Without the signer, the same workflow compiles the installer and checks the file layout with the service task off | CI: `Windows gateway installer` (windows-latest) |

## Pending coverage

| Item | Needs |
|---|---|
| §18.5 backend matrix: SQL Server, Oracle, MySQL/MariaDB, Access, Excel/text via ODBC | Drivers and servers on Windows/macOS CI or lab machines |
| OLE DB and ADO with other providers (SQL Server MSOLEDBSQL, ACE, Oracle) | Providers and servers on Windows lab machines |
| §18.6 launchd restart behaviour on macOS | A macOS runner with `launchctl` privileges |
| §18.7 platform matrix: Windows x64, macOS arm64 and x86-64 (Rosetta), 4D 21 | CI runners with tool4d |
| Long-running soak (memory, handle leaks over hours) | Dedicated job |
| Open items O-1 … O-5 of the ambiguity register | tool4d |

## Known environment limitation

The Debian/Ubuntu SQLite ODBC driver (`libsqliteodbc`) exports only ANSI entry
points. unixODBC then converts the gateway's UTF-16 to the process code page,
which corrupts non-ASCII text before SQLite sees it. This is a driver
limitation, not a gateway defect; Unicode tests therefore use psqlODBC's
"PostgreSQL Unicode" driver. See the [compatibility matrix](compatibility-matrix.md).
