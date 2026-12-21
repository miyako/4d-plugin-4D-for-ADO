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
| Signed releases | macOS: Developer ID signing and notarization; Windows: the `DBGateway.4DX` is signed by the central Windows signer before packaging and re-verified before publication — see [Signing](#signing) |
| Service integration, installers | macOS launchd job in `packaging/macos`; Windows Service Control Manager (`dbgateway service install`\|`start`\|`stop`\|`query`\|`uninstall`), a signed `dbgateway-<version>-windows-x64.zip` with `install-service.ps1`, and a signed Inno Setup installer — see the [administrator guide](docs/administrator-guide.md) |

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
| `packaging/` | Example configuration, macOS launchd job, Windows service scripts and Inno Setup script |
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
| Bump version / Build | `bump-version.yml`, `release.yml` (generated) | Manual only, dispatched on `main` from the `release-signing` environment: tests, prepares the unsigned Windows binary, signs it centrally, then Developer ID signs and notarizes the macOS payload, verifies both and publishes |
| Windows signing canary | `.github/workflows/windows-signing-canary.yml` | Consumer-owned and non-publishing: builds and signs the Windows `.4DX`, then stops, so the central signing path can be checked without a release |
| Windows gateway package | `.github/workflows/gateway-windows.yml` | Consumer-owned, manual: builds `dbgateway.exe`, has it signed centrally, checks the signature and the service commands, and publishes `dbgateway-<version>-windows-x64.zip` to the existing release. Signing is gated on the repository variable `GATEWAY_SIGNING_WORKFLOW_SHA`; `sign = false` rehearses the build only |
| Windows gateway installer | `.github/workflows/gateway-windows-setup.yml` | Consumer-owned, manual, run after the package: builds the Inno Setup installer from the published ZIP, tests a silent install/uninstall, signs the setup and publishes it. `sign = false` compiles and smoke-tests it without the signer; signing is gated on `GATEWAY_SETUP_SIGNING_WORKFLOW_SHA` |

## Signing

Releases are signed on both platforms; neither signature is produced by this
repository's own credentials.

* **Windows** — `prepare-windows` (windows-latest) uploads the *unsigned*
  `DBGateway.4DX` with its artifact id and digest. `sign-windows` delegates to
  [`miyako/4d-windows-signing`](https://github.com/miyako/4d-windows-signing)
  at a pinned commit, which authorizes the caller by OIDC subject and signs the
  file with 4D Japan's Azure Trusted Signing profile (RFC 3161 timestamp) and
  returns `evidence.json`. Its policy entry lists exactly `DBGateway.4DX` and
  admits only `release.yml` and the canary workflow, both dispatched on `main`.
* **macOS** — `sign-package` refuses to run unless the central output is bound
  to this run, this commit and the uploaded digest, and unless the signed
  `.4DX` differs from the tested input only in its Authenticode fields
  (`scripts/package.py`). It then Developer ID signs and notarizes the bundle.
* **Gateway** — the gateway is a separate executable, so the managed release
  cannot sign it: "Windows gateway package" uploads exactly `dbgateway.exe`,
  signs it through the same central signer and publishes the ZIP, and "Windows
  gateway installer" signs the setup that embeds that signed executable. Both
  callers have their own policy file sets and are inert until the owner adds the
  repository-specific flexible credential and sets
  `GATEWAY_SIGNING_WORKFLOW_SHA` and `GATEWAY_SETUP_SIGNING_WORKFLOW_SHA` to the
  pinned signer revision ([activation](docs/signing/activation.md)).
* **Both** — `verify-windows` re-checks the packaged `.4DX` with
  `scripts/verify-windows-signature.ps1` against the signing profile's EKU, the
  gateway workflows check the signing evidence against this run, commit and
  caller (`scripts/gateway_windows.py`), and `publish` is the only job with
  `contents: write`. A signing failure publishes nothing.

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
