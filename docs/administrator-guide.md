# Administrator guide

The DBGateway service (`dbgateway`) runs on the machine that has the database
drivers. The 4D plugin connects to it over TCP. It can run on the same machine
as 4D (local mode, loopback only) or on another machine (remote mode, TLS and
token required).

## 1. Install

1. Copy `dbgateway` (`dbgateway.exe` on Windows) to a directory of its own.
2. Install the ODBC drivers for your databases. On macOS install a driver
   manager too: unixODBC (`brew install unixodbc`) is searched first, then
   iODBC. The driver must match the gateway's architecture.
3. Write a configuration file, starting from
   [`packaging/config/dbgateway.toml`](../packaging/config/dbgateway.toml),
   and validate it:

   ```bash
   dbgateway check-config --config dbgateway.toml
   ```

4. Check the drivers and a connection from the gateway machine itself,
   without 4D:

   ```bash
   dbgateway drivers
   ```

   ```bash
   dbgateway test-connection --config dbgateway.toml -
   ```

   (type the connection string on standard input so the password stays out of
   the shell history), and

   ```bash
   dbgateway query --config dbgateway.toml - "SELECT 1"
   ```

5. Run it: `dbgateway serve --config dbgateway.toml`.

## 2. Running as a service

### macOS (launchd)

Use [`packaging/macos/com.4d.dbgateway.plist`](../packaging/macos/com.4d.dbgateway.plist).
Edit the paths and the `UserName` (create a dedicated account with no login
shell), then:

```bash
sudo cp com.4d.dbgateway.plist /Library/LaunchDaemons/
```

```bash
sudo launchctl bootstrap system /Library/LaunchDaemons/com.4d.dbgateway.plist
```

Stop with `sudo launchctl bootout system/com.4d.dbgateway`. The gateway
handles SIGTERM with a graceful shutdown bounded by
`server.shutdown_grace_secs`.

### Windows (Service Control Manager)

The gateway is its own service installer; nothing else has to be installed.
`dbgateway.exe service` registers it with the Service Control Manager (SCM),
which starts it at boot and restarts it with the machine:

```
dbgateway.exe service install --config C:\ProgramData\DBGateway\dbgateway.toml
dbgateway.exe service query
dbgateway.exe service stop
dbgateway.exe service start
dbgateway.exe service uninstall
```

Run these from an elevated prompt. `install` requires an **absolute**
configuration path and validates it before registering anything: the SCM starts
a service in a system working directory, so a relative path would silently fall
back to defaults at boot. The path is stored in the service command line along
with `service run`, the entry point the SCM starts:

```
dbgateway.exe service run --config C:\ProgramData\DBGateway\dbgateway.toml
```

Options: `--name` (service name, default `dbgateway`), `--display-name`,
`--description`, `--account` with `--password` (default `LocalSystem`;
`--account "NT AUTHORITY\LocalService"` needs no password), `--manual` for a
manual start type, `--no-start` to install without starting.

When a service does not reach running, `service start` adds the last lines of the
configured log file to its error, because a service has no console to explain
itself. `service run` reports start, running and stop transitions to the SCM and shuts
down gracefully on a stop or shutdown control, bounded by
`server.shutdown_grace_secs`. `service install` also arms SCM recovery, which is
off by default on Windows: an unexpected stop — a crash or an error exit — is
restarted after 5 s, then 30 s, and then every 5 minutes, while a day without a
failure resets the count. An operator-requested `service stop` is not a failure
and is never restarted. Because a service has no console, set
`[log] file` in the configuration:

```toml
[log]
level = "info"
file = "C:\\ProgramData\\DBGateway\\dbgateway.log"
max_bytes = 16777216
```

#### From the release package

The release assets include `dbgateway-<version>-windows-x64.zip`, whose
`install-service.ps1` runs the steps above from an elevated PowerShell prompt in
the extracted folder:

```powershell
.\install-service.ps1
```

The script verifies the Authenticode signature of `dbgateway.exe`, generates
`%ProgramData%\DBGateway\dbgateway.toml` with a random client token on first
install (or copies the configuration next to the script if there is one),
registers the service, starts it and prints the token. Pass `-Config`, `-Name`,
`-Account`, `-Password`, `-Manual` or `-NoStart` to override the defaults;
remove it with `.\uninstall-service.ps1` (add `-RemoveData` to delete the
configuration and logs as well). If PowerShell refuses the downloaded script
with "not digitally signed", clear the download mark first with
`Get-ChildItem | Unblock-File`.

The same release carries `DBGateway-<version>-windows-x64-setup.exe`, an Inno
Setup installer that installs those files under `Program Files\DBGateway` and
can register the service during setup (`/TASKS=service` when silent). Both
artifacts are Authenticode-signed by the central signer, and the ZIP records the
signing run, policy revision and signature subject in `PACKAGE.json`.

The executable is linked against the static C runtime and imports only Windows
system libraries, so neither artifact needs the Visual C++ redistributable. The
build refuses to publish a gateway that imports `VCRUNTIME140`, `MSVCP140`,
`ucrtbase` or `api-ms-win-crt-*`.

Uninstalling through the setup removes the program files and the service and
leaves `%ProgramData%\DBGateway` alone, so a later reinstall keeps the token
and the existing logs; delete that folder by hand once nothing needs it.

Check the download before running an elevated installer:

    Get-AuthenticodeSignature .\DBGateway-<version>-windows-x64-setup.exe |
        Format-List Status, SignerCertificate

`Status` must be `Valid` and the certificate subject must be
`CN=株式会社フォーディー・ジャパン, O=株式会社フォーディー・ジャパン, L=渋谷区, S=Tokyo-to, C=JP`.
The ZIP carries `SHA256SUMS` and a `PACKAGE.json` that records the signing run,
the policy revision and the digest of the executable that was signed, so a
re-download can be compared against the published `.sha256`.

The Windows gateway package is built and signed by consumer-owned workflows that
are not part of the managed release pipeline: "Windows gateway package" produces
the ZIP from `dbgateway.exe`, and "Windows gateway installer" builds, tests and
signs the setup from that published ZIP. Signing stays off until the repository
owner adds the repository-specific flexible federated credential and sets
`GATEWAY_SIGNING_WORKFLOW_SHA` and `GATEWAY_SETUP_SIGNING_WORKFLOW_SHA` to the
pinned signer revision; both workflows refuse to sign until then.
[docs/signing/activation.md](signing/activation.md) holds the exact credential
body, the owner procedure and the dispatch order.

Two details matter when activating a repository. The signer reads
`policy/signing-policy.json` from its own default branch on every run, so this
repository has to appear there (with a `caller_file_sets` entry per additional
caller workflow) before any signature can succeed, while the calling workflows
pin only the reusable workflow revision. A caller workflow that the policy does
not name is refused before any Azure call, so a missing policy entry shows up as
a fast, explicit failure rather than a wrong signature.

Both workflows can be dispatched with `sign = false` to rehearse on a branch
without the signer. The package run then stops after its build and uploads an
unsigned `dbgateway.exe`; the installer run takes that newest executable,
assembles a ZIP whose `PACKAGE.json` carries no signing record, compiles the
real installer from it and checks the installed file layout with the service
task off. A rehearsal package is refused by `verify-package` and is never
published, so it cannot be mistaken for a release.

Upgrading: `service uninstall`, replace `dbgateway.exe`, then `service install`
with the same configuration file. The configuration and logs in
`%ProgramData%\DBGateway` are left alone, and a stop waits for in-flight
requests, so a restart does not cut a running query.

The setup program upgrades in place: it stops a running service before it
replaces `dbgateway.exe`, and the service task registers it again afterwards.
`service install` on a name that already exists updates that service instead of
failing, and `install-service.ps1` keeps an installed
`%ProgramData%\DBGateway\dbgateway.toml` rather than printing a new token, so
clients keep working across an upgrade.

## 3. Local and remote mode

**Local** (default): `listen = ["127.0.0.1:19790"]`, `auth.mode = "none"`.
Only processes on the same machine can connect. In 4D, pass `""` as the host.

**Remote**: listen on a reachable address with TLS and tokens.

```toml
[server]
listen = ["0.0.0.0:19790"]

[tls]
cert = "/usr/local/dbgateway/etc/server.crt"
key  = "/usr/local/dbgateway/etc/server.key"

[auth]
mode = "token"
token_sha256 = ["9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"]
```

The gateway refuses to start if a non-loopback listener lacks TLS or token
authentication. Clients refuse to send plaintext to non-loopback addresses.

### Tokens

Generate a random token of at least 16 characters, give it to the 4D
application, and store only its hash in the configuration:

```bash
openssl rand -base64 32 | tr -d '\n' | dbgateway hash-token
```

Several hashes can be listed, which allows rotating tokens without downtime:
add the new hash, update the clients, remove the old hash, restart.

The 4D side passes the token with `DBGW_GatewayToken=...` in the connection
string or, better, in the environment variable `DBGATEWAY_TOKEN` of the 4D
process, so it does not appear in 4D code.

### Certificates

* `tls.cert` is a PEM chain (server certificate first), `tls.key` a PEM key
  (PKCS#8, PKCS#1 or SEC1).
* Clients verify the certificate against the system roots, or against
  `DBGW_GatewayCA` (a PEM file that **replaces** the system roots) for a
  private CA. The certificate must name the host the client connects to, or
  the name given in `DBGW_GatewayServerName`.
* Mutual TLS: set `tls.client_ca`; clients then present
  `DBGW_ClientCert` / `DBGW_ClientKey`.
* `tls.min_version` is `1.2` (default) or `1.3`.

## 4. Configuration reference

See the commented [example](../packaging/config/dbgateway.toml). Unknown keys
are errors. Summary:

| Section | Key | Default | Meaning |
|---|---|---|---|
| server | `listen` | `["127.0.0.1:19790"]` | Addresses to listen on |
| server | `max_clients` | 64 | Concurrent sessions (4D connections to the gateway); more get 1026 |
| server | `max_connections_per_session` | 16 | Database connections per session |
| server | `max_cursors_per_connection` | 32 | Open selections per database connection |
| server | `idle_timeout_secs` | 1800 | Close sessions idle this long |
| server | `handshake_timeout_secs` | 10 | Time allowed for `hello`/`auth` |
| server | `shutdown_grace_secs` | 10 | Time running requests get at shutdown |
| tls | `cert`, `key`, `client_ca`, `min_version` | — | See above |
| auth | `mode` | `none` | `none` or `token` |
| auth | `token_sha256` | — | Accepted token hashes |
| auth | `failure_delay_ms` | 500 | Delay after a failed attempt; three failures close the session |
| limits | `max_json_bytes` | 16 MiB | Largest control message |
| limits | `max_blob_bytes` | 256 MiB | Largest binary parameter |
| limits | `max_cell_bytes` | 256 MiB | Largest single value read from the database |
| limits | `max_fetch_bytes` / `max_fetch_rows` | 8 MiB / 1000 | Per fetch round trip |
| limits | `max_buffered_bytes` | 256 MiB | Memory for materialized cursors (drivers with one active statement) |
| limits | `default_inline_max` | 1 MiB | Larger values are fetched separately |
| limits | `query_timeout_secs` | 0 | Default statement timeout (0 = driver default) |
| limits | `login_timeout_secs` | 30 | Default database login timeout |
| odbc | `enabled` | true | |
| odbc | `driver_manager` | platform search | Path of the ODBC driver manager library |
| pool | `enabled` | false | Reuse database connections |
| pool | `max_idle_per_key`, `idle_secs` | 4, 300 | |
| log | `level` | info | error, warn, info, debug |
| log | `file` | stderr | |
| log | `log_sql` | false | Log SQL text (never parameter values) |
| log | `max_bytes` | 16777216 | Rotate `file` at this size, keeping `<file>.1`; 0 disables rotation |

### Pooling

Off by default. When on, a database connection is returned to the pool when
4D closes it, only if all its selections were closed and the driver reset
succeeded; it is reused only for exactly the same backend and connection string
(credentials included). Session state that a reset cannot undo (temporary
tables, `SET` options, open transactions on drivers without reset support)
could leak between users of the same connection string; enable pooling only
when the application does not rely on such state.

## 5. Logs

JSON lines, one event per line, to standard error or `log.file`. Each line has
`ts`, `level`, `msg` and fields such as `session`, `peer`, `conn`, `op`,
`ms`, `code`. Passwords, tokens and keys in connection strings are replaced by
`***`; parameter values are never logged; SQL text only with `log_sql = true`.

A file log rotates at `log.max_bytes` (16 MiB by default) and keeps one previous
generation next to it: `dbgateway.log` becomes `dbgateway.log.1` and a fresh
`dbgateway.log` starts. A gateway left running for months therefore uses at most
about twice that size instead of filling the disk. Set `max_bytes = 0` to keep a
single, unbounded file, for example when another tool collects and truncates it.

## 6. Security checklist

* Keep the default loopback listener unless remote access is needed.
* For remote access: TLS with a certificate from a CA the clients trust,
  token authentication, a firewall rule limited to the 4D servers, and
  consider mutual TLS.
* Run the gateway under a dedicated account without administrator rights; give
  that account only the database permissions the application needs.
* Store tokens as hashes only (the configuration never holds a token).
* Protect the configuration file and the TLS key (readable by the gateway
  account only).
* Prefer integrated authentication or DSNs with stored credentials over
  passwords in 4D code where the driver supports it.
* Review limits (`max_clients`, sizes) for your workload; they bound the memory
  a client can make the gateway use.
* Keep `log_sql` off in production if SQL text can contain personal data.

## 7. Diagnostics

| Command | Use |
|---|---|
| `dbgateway info --config F` | Version, listeners, TLS/auth summary, backend availability |
| `dbgateway check-config --config F` | Validate a configuration |
| `dbgateway drivers` | Installed ODBC drivers and DSNs as the gateway sees them |
| `dbgateway test-connection --config F -` | Open/close a database connection locally |
| `dbgateway query --config F - SQL` | Run a query locally, print up to 20 rows |
| `dbgateway version` | Version and protocol version |

See also [troubleshooting](troubleshooting.md).
