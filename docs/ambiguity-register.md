# Ambiguity register

§23.6 of the specification asks for a register that separates behaviour
defined by the 2004 manual from decisions taken for this implementation.

## Source availability

**The *4D For ADO Reference Guide* (2004 PDF) was not available while this
implementation was written.** Only the developer specification was supplied.
Every statement below marked *Specification* comes from that specification's
summary of the manual (its §6, §11, §12 and Appendix A); nothing here was read
from the manual itself. Before release, each *Specification* row and each
*Decision* row must be checked against the PDF, and this file updated.
Rows that the PDF contradicts must be changed in code and tests, not only here.

Legend:

* **Specification** — required by the developer specification (which cites the manual).
* **Decision** — chosen here because the source is silent or unavailable;
  may change after the PDF review. Each has a test.

| ID | Topic | Source | Behaviour | Tested in |
|---|---|---|---|---|
| A-01 | Command names and count | Specification (App. A) | 27 commands, names `DBGateway_*` exactly as listed. | `plugin/manifest.json`; harness |
| A-02 | Parameter types | Specification (§6) | Text, Longint handles; getters for String, Text, Integer, LongInt, Real, Date, Time, Blob, Picture; Add*Parameter for String, Text, Integer, LongInt, Real, Date, Picture, Blob. | harness, `legacy_api.rs` |
| A-03 | Return type of `ErrorCode`, `FieldCount`, `NextRow` | Decision | Longint (`:L`). The legacy type is not stated in the specification; Longint holds every value and is assignment-compatible with Integer variables. | manifest |
| A-04 | Field index base | Specification (§6.3, §19.4) | Zero-based. Out of range → 1011. | `legacy_api.rs` |
| A-05 | First `NextRow` | Specification (§12.1, §19.3) | The first call positions on the first row and returns 1; returns 0 after the last row and on every later call. Getters before the first `NextRow` or after the end → 1010. | `legacy_api.rs`, harness |
| A-06 | Integer getter width | Decision | `DBGateway_GetIntegerField` returns a 16-bit Integer (`&I`); values outside −32768..32767 → 1013 and the variable is unchanged. Must be verified with 4D's modern `Integer` (32-bit) variables; see open item O-1. | `convert.rs` tests, harness |
| A-07 | NULL | Decision (§10.3 leaves it open) | Default: getters return the empty value of the target type with no error. `DBGW_NullPolicy=error` records 1014 instead. | `legacy_api.rs` |
| A-08 | Failed getter output | Decision | The destination variable is left unchanged; the error is recorded on the connection. | harness |
| A-09 | Error state scope | Decision | Per connection, plus one connection-less error per 4D process read with handle 0. A successful command clears the connection's error; a successful `Connect` clears the process error. | `legacy_api.rs` |
| A-10 | Error codes | Decision | The manual's codes are not known; this implementation uses 1001–1026 (constants `DBGW_ERR_*`). If the PDF lists codes, a mapping must be added. | protocol tests |
| A-11 | `ErrorString` format | Decision | `[backend] [SQLSTATE] [native N] message`. | `legacy_api.rs` |
| A-12 | Parameter tags | Specification (§11.1) | `%n` tags. | `sqltags.rs` |
| A-13 | Tag scanning | Decision | SQL-aware (literals, quoted identifiers, comments skipped). `%0`, `%01`, `%32768`+ → 1016. `% ` is literal text. | `sqltags.rs` |
| A-14 | Tag binding | Specification (§11.2) | Native binding; never string concatenation. | `legacy_api.rs` (injection test) |
| A-15 | Native `?` mixed with tags | Decision | Rejected with 1016. SQL without tags may still use `?` only if no parameters were added. | `sqltags.rs` |
| A-16 | Parameter lifetime | Decision (§11.3 leaves details open) | Parameters belong to the connection. Adding a tag twice keeps the last value. The list is cleared after a successful `Select`/`Execute` and kept after a failure (so a retry works). Parameters not referenced by the SQL are ignored. | `legacy_api.rs` |
| A-17 | Missing parameter | Decision | A tag in the SQL without a parameter → 1015; nothing is sent to the database. | `legacy_api.rs` |
| A-18 | Empty date parameter | Decision | `!00-00-00!` binds SQL NULL. | `legacy_api.rs` |
| A-19 | Boolean to text | Decision | `True` / `False` (English, independent of 4D language). | `convert.rs` |
| A-20 | Number rounding to Integer/LongInt | Decision | Round half away from zero, then range check. | `convert.rs` |
| A-21 | Text to Blob | Decision | UTF-8 bytes, no BOM, no length prefix. | `convert.rs` |
| A-22 | Binary to Text | Decision | Conversion error 1012 (no implicit encoding guess). | `convert.rs` |
| A-23 | Picture parameter | Decision | The bytes of the picture's first stored representation. Verify with 4D (O-3). | harness (mock) |
| A-24 | Picture getter | Decision | Bytes are given to `PA_CreatePicture`; bytes 4D cannot decode → 1012, variable unchanged. | harness (mock) |
| A-25 | `Select` on a statement without a result set | Decision | Returns a selection with 0 columns; `NextRow` returns 0. | `legacy_api.rs` |
| A-26 | Several open selections on one connection | Specification (§12.2) | Allowed. Drivers limited to one active statement get the others materialized (bounded by `limits.max_buffered_bytes`, else 1017). | `legacy_api.rs` |
| A-27 | Handle values | Decision | Global, never reused, random start; valid from any 4D process. | `legacy_api.rs` |
| A-28 | Closing after the gateway disappeared | Decision | `Close` / `CloseSelect` release local state silently; other commands → 1004. | `network.rs` |
| A-29 | Default backend | Decision based on the legacy product being ADO-based | `Provider=` in the string → `ado`; otherwise `odbc`; `DBGW_Backend` overrides. | `connstr.rs` |
| A-30 | `host` argument format | Decision | `""` = local gateway on 127.0.0.1:19790; `host[:port]`, `[v6]:port`, `tls://`, `tcp://`. The legacy host syntax is not known. | `net.rs` tests |
| A-31 | Transactions | Decision | No dedicated commands (none in the inventory); `Execute("BEGIN TRANSACTION")` etc. are passed through and behave as the driver defines (ODBC autocommit is on). | — |
| A-32 | Time getter fractions | Decision | Truncated to whole seconds (4D Time has second resolution); `GetTextField` keeps fractions. | `convert.rs` |
| A-33 | Thread safety | Decision | Commands are not thread-safe (cooperative processes only), as in the legacy product. | manifest |
| A-34 | ADO cancellation | Decision | ADO runs statements synchronously; `cancellation` is false and a cancel request returns "not cancelled". Use `DBGW_Backend=oledb` for cancellable OLE DB access. | `windows_com.rs` |
| A-35 | COM time precision | Decision | OLE DB TIME columns lose fractional seconds; ADO date/time values keep milliseconds only. 4D Time getters are second-resolution, so only `GetTextField` is affected. | — |
| A-36 | ADO decimal precision | Decision (ADO behaviour kept) | ADO's `VT_DECIMAL` holds at most 28–29 significant digits; wider NUMERIC values lose trailing digits through ADO. OLE DB keeps every digit. | `windows_com.rs` |

## Open verification items

The CI job `tool4d-end-to-end` (`.github/workflows/gateway.yml`) runs the test
project in tool4d 21.1 on macOS and Windows against a gateway and PostgreSQL.
Status after that job first passed:

* **O-1** — *Partly verified*: the overflow path of `GetIntegerField` behaves
  as designed in tool4d. Still open: reading and adding in-range values with
  `&I` output parameters with variables declared `var $i : Integer`
  (32-bit in current 4D). Confirm 4D converts correctly in both directions, or
  change the manifest to `&L` for the Integer getter and parameter.
* **O-2** — *Verified on macOS and Windows*: `FieldName`, `GetStringField`
  and `GetTextField` return their values to the caller (character-code
  comparison, including supplementary-plane text). Original concern: writing `&T` output parameters with `PA_SetUnistring` on the
  `PA_GetStringParameter` slot (the legacy plugin pattern). The template
  documents `&Z` pointers as the supported way to return extra strings; if
  `&T` output does not reach the caller, switch `FieldName`, `GetStringField`
  and `GetTextField` to pointer parameters — which would change the
  documented call syntax and therefore needs approval.
* **O-3** — `PA_GetPictureData(picture, 1, handle)` returns the first stored
  representation, and an empty Picture variable is reported as 0 bytes.
* **O-4** — `PA_SetPictureParameter` with an empty picture clears the
  variable.
* **O-5** — A 4D process waiting in `PA_PutProcessToSleep` while a long
  query runs keeps other processes responsive and survives the user aborting
  the method.
