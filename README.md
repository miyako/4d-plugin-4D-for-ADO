# DBGateway — a modern replacement for 4D for ADO

A 4D plugin that keeps the 27 `DBGateway_*` commands of *4D for ADO*
(same names, parameters, zero-based field indexes, `%n` parameter tags), and a
new DBGateway service that connects to databases through ODBC on Windows and
macOS.

```
4D + DBGateway plugin  ──(DBGateway protocol v1, TLS when remote)──►  dbgateway  ──►  ODBC driver  ──►  database
```

## Status

| Part | State |
|---|---|
| Protocol v1 (framing, schema, test vectors) | Done — [specification](protocol/specification.md) |
| Gateway: sessions, limits, timeouts, cancel, TLS, token auth, mutual TLS, pooling, redacted logs, diagnostics CLI | Done, tested on Linux |
| ODBC backend | Done; tested with psqlODBC (Unicode) and SQLite ODBC (ASCII) — see [compatibility matrix](docs/compatibility-matrix.md) |
| Client library (C ABI) | Done, tested |
| 4D plugin (27 commands, constants, CMake on the pinned template) | Written; tested against a mock 4D runtime. **Not yet built or run in 4D** on macOS/Windows |
| OLE DB and ADO backends (Windows) | Implemented (C++ COM bridge); tested in CI through the OLE DB provider for ODBC (MSDASQL) with psqlODBC only — see [compatibility matrix](docs/compatibility-matrix.md) |
| Windows service integration, installers, signing | Not implemented; macOS launchd job provided |

## Repository

| Path | Contents |
|---|---|
| `crates/dbgw-protocol` | Frame codec, messages, values, `%n` scanner, connection-string parser |
| `crates/dbgateway` | The gateway service and `dbgateway` CLI |
| `crates/dbgw-client` | Client library linked into the plugin (static library, C ABI) |
| `plugin/` | 4D plugin sources, `manifest.json`, `constants.xlf`, CMake, test project `DBGateway-test` |
| `protocol/` | Protocol specification and test vectors |
| `tests/integration` | End-to-end tests with a real gateway and ODBC drivers |
| `tests/plugin-harness` | Plugin C++ layer against a mock 4D runtime |
| `packaging/` | Example configuration, macOS launchd job |
| `docs/` | Design, ambiguity register, test plan, guides |
| `4D-Plugin-SDK`, `4d-plugin-template` | Pinned submodules |

## Build

Gateway and tests (Rust 1.80+):

```bash
cargo build --release -p dbgateway
```

```bash
cargo test --workspace
```

Plugin (macOS universal or Windows x64; needs CMake and Rust):

```bash
cmake -S plugin -B build -DCMAKE_BUILD_TYPE=Release
```

```bash
cmake --build build --config Release
```

The plugin is written to `plugin/DBGateway-test/Plugins`. For a universal
macOS build add `-DCMAKE_OSX_ARCHITECTURES="arm64;x86_64"` to the first
command (default: the host architecture); the Rust library is built per
architecture and joined with `lipo`.

## Continuous integration

| Workflow | File | Runs |
|---|---|---|
| Build and Test | `.github/workflows/test.yml` (generated from the pinned template) | Builds the plugin for macOS universal and Windows x64, runs the tool4d test project (`test_all` must print `PASS`), stages and checks the combined package layout |
| Gateway and protocol | `.github/workflows/gateway.yml` | Rust tests with PostgreSQL and SQLite ODBC drivers on Linux, the plugin mock-runtime harness, protocol vector reproducibility, gateway builds for macOS universal and Windows x64, pipeline drift and notice checks |
| Bump version / Build | `bump-version.yml`, `release.yml` (generated) | Manual only. Release signing needs the repository's signing secrets and environment, which are not configured by this repository |

## Documentation

* [User guide](docs/user-guide.md) — commands, connection strings, parameters, error codes
* [Administrator guide](docs/administrator-guide.md) — install, configure, secure and run the gateway
* [Troubleshooting](docs/troubleshooting.md)
* [Design](docs/design.md) and [ambiguity register](docs/ambiguity-register.md)
* [Test plan](docs/test-plan.md) and [compatibility matrix](docs/compatibility-matrix.md)
* [Protocol specification](protocol/specification.md)

The 2004 *4D For ADO Reference Guide* was not available while this was
written; behaviour derived only from the developer specification is marked as
such in the ambiguity register and must be checked against the guide.

## License

MIT — see [LICENSE](LICENSE). Database drivers are not included.
