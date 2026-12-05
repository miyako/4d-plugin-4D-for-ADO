# User guide (4D developers)

The DBGateway plugin provides the 27 `DBGateway_*` commands of 4D for ADO,
with the same names and parameters, on Windows x64 and macOS. Commands talk
to a DBGateway service, which talks to the database.

## Quick start

```4d
var $conn; $sel : Integer
var $name : Text
var $id : Integer

// "" = gateway on this machine (127.0.0.1:19790)
$conn:=DBGateway_Connect(""; "Driver={PostgreSQL Unicode};Server=db;Database=sales;Uid=app;Pwd=...")
If ($conn=0)
	ALERT(DBGateway_ErrorString(0))
	return
End if

DBGateway_AddTextParameter($conn; 1; "Smith")
$sel:=DBGateway_Select($conn; "SELECT id, name FROM customers WHERE name = %1")
While (DBGateway_NextRow($sel)=1)  // the first call moves to the first row
	DBGateway_GetLongIntField($sel; 0; $id)   // field indexes start at 0
	DBGateway_GetTextField($sel; 1; $name)
End while
DBGateway_CloseSelect($sel)
DBGateway_Close($conn)
```

## Commands

| Command | Syntax |
|---|---|
| Connect | `$conn:=DBGateway_Connect(host; connectionString)` — 0 on failure |
| Close | `DBGateway_Close(conn)` — also closes its selections |
| ErrorCode | `$code:=DBGateway_ErrorCode(conn)` — 0 = no error; `conn` 0 for connection-less errors |
| ErrorString | `$text:=DBGateway_ErrorString(conn)` |
| Select | `$sel:=DBGateway_Select(conn; sql)` — 0 on failure |
| Execute | `DBGateway_Execute(conn; sql)` |
| FieldCount | `$n:=DBGateway_FieldCount(sel)` |
| FieldName | `DBGateway_FieldName(sel; index; $name)` |
| NextRow | `$more:=DBGateway_NextRow(sel)` — 1 on a row, 0 at the end |
| CloseSelect | `DBGateway_CloseSelect(sel)` |
| Get…Field | `DBGateway_GetStringField`, `GetTextField`, `GetIntegerField`, `GetLongIntField`, `GetRealField`, `GetDateField`, `GetTimeField`, `GetBlobField`, `GetPictureField` `(sel; index; $var)` |
| Add…Parameter | `DBGateway_AddStringParameter`, `AddTextParameter`, `AddIntegerParameter`, `AddLongIntParameter`, `AddRealParameter`, `AddDateParameter`, `AddPictureParameter`, `AddBlobParameter` `(conn; tag; value)` |

## The host argument

* `""` — the gateway on this machine, port 19790.
* `"server.example.com"`, `"server.example.com:20000"`, `"[2001:db8::1]:19790"`.
* `"tls://name"` forces TLS; `"tcp://127.0.0.1"` forces plaintext (loopback only).
* Non-loopback addresses always use TLS.

## Connection strings

Your driver's or provider's connection string is passed through unchanged.
Add `DBGW_` attributes to control the plugin and gateway; they are removed
before the string reaches the driver:

| Attribute | Example | Meaning |
|---|---|---|
| `DBGW_Backend` | `odbc` | `odbc`, `oledb`, `ado`. Default: `ado` if the string has `Provider=`, else `odbc` |
| `DBGW_LoginTimeout` | `15` | Database login timeout (s) |
| `DBGW_CommandTimeout` | `60` | Statement timeout (s) |
| `DBGW_AppName` | `Invoices` | Name in gateway logs |
| `DBGW_NullPolicy` | `error` | Report NULL values as error 1014 instead of returning empty values |
| `DBGW_FetchRows` | `500` | Rows per round trip (1–10000, default 100) |
| `DBGW_GatewayToken` | `...` | Gateway token (or set env `DBGATEWAY_TOKEN`) |
| `DBGW_GatewayTLS` | `require` | `auto`, `require`, `disable` |
| `DBGW_GatewayCA` | `/path/ca.pem` | Private CA for the gateway certificate |
| `DBGW_GatewayServerName` | `gw.internal` | Name expected in the certificate |
| `DBGW_ClientCert`, `DBGW_ClientKey` | paths | Client certificate (mutual TLS) |
| `DBGW_ConnectTimeout` | `5` | Time to reach the gateway (s, default 10) |
| `DBGW_NetworkTimeout` | `300` | Time to wait for a gateway reply (s) |

Misspelled `DBGW_` attributes are rejected with error 1009.

**Backends:** strings with `Provider=` (OLE DB/ADO style) select the ADO
backend; add `DBGW_Backend=oledb` to use the same string through OLE DB
directly (which supports cancellation), or `DBGW_Backend=odbc` for an ODBC
string. ADO and OLE DB exist only on a Windows gateway. Example:

```4d
$conn:=DBGateway_Connect(""; "Provider=MSOLEDBSQL;Server=db1;Database=sales;Integrated Security=SSPI;DBGW_Backend=oledb")
```

## Parameters

Use `%1`, `%2`, … in SQL and add a value for each tag before `Select` or
`Execute`. Values are bound by the driver, never pasted into the SQL, so
quotes and other characters in values are safe.

* `%n` inside string literals, quoted identifiers and comments is not a tag.
* A tag can appear more than once.
* Parameters are cleared after a successful `Select`/`Execute` and kept after
  a failure.
* Adding the same tag twice keeps the last value.
* An empty date (`!00-00-00!`) is sent as NULL.
* Don't mix tags with `?` markers in one statement.

## Values

* NULL gives the empty value of the variable's type (`""`, 0, empty date,
  empty BLOB) unless `DBGW_NullPolicy=error`.
* Numbers are range-checked: a value that does not fit gives error 1013, e.g.
  70000 into `GetIntegerField` (16-bit).
* Decimal values convert to Real; read them with `GetTextField` to keep
  every digit.
* Binary columns can only be read with `GetBlobField` / `GetPictureField`.
* When a getter fails, the variable is left unchanged and the error is
  recorded on the connection.

## Errors

After each command, `DBGateway_ErrorCode(conn)` is 0 or an error code;
`DBGateway_ErrorString(conn)` describes it, including the database's own
message and SQLSTATE when there is one. Errors without a usable connection
(failed `Connect`, invalid handles) are read with handle 0, separately for
each 4D process.

### Error codes

Constants `DBGW_ERR_*` are available in the *DBGateway Errors* theme.

| Code | Constant | Meaning |
|---|---|---|
| 1001 | `DBGW_ERR_INVALID_CONNECTION` | Unknown or closed connection |
| 1002 | `DBGW_ERR_INVALID_SELECTION` | Unknown or closed selection |
| 1003 | `DBGW_ERR_GATEWAY_UNREACHABLE` | No gateway at that address |
| 1004 | `DBGW_ERR_CONNECTION_LOST` | Gateway connection lost; reconnect |
| 1005 | `DBGW_ERR_PROTOCOL` | Protocol error |
| 1006 | `DBGW_ERR_TIMEOUT` | Timeout |
| 1007 | `DBGW_ERR_TLS` | TLS or certificate problem |
| 1008 | `DBGW_ERR_AUTH_FAILED` | Wrong or missing gateway token |
| 1009 | `DBGW_ERR_INVALID_ARGUMENT` | Invalid argument |
| 1010 | `DBGW_ERR_NO_CURRENT_ROW` | No current row (call `NextRow` first) |
| 1011 | `DBGW_ERR_FIELD_INDEX` | Field index out of range |
| 1012 | `DBGW_ERR_CONVERSION` | Value cannot be converted |
| 1013 | `DBGW_ERR_OVERFLOW` | Value out of range |
| 1014 | `DBGW_ERR_NULL_VALUE` | NULL value (with `DBGW_NullPolicy=error`) |
| 1015 | `DBGW_ERR_MISSING_PARAMETER` | A `%n` tag has no parameter |
| 1016 | `DBGW_ERR_TAG_SYNTAX` | Malformed tag or unterminated literal |
| 1017 | `DBGW_ERR_LIMIT_EXCEEDED` | Gateway limit exceeded |
| 1018 | `DBGW_ERR_UNSUPPORTED` | Not supported by this driver |
| 1019 | `DBGW_ERR_BACKEND` | Database error (see ErrorString) |
| 1020 | `DBGW_ERR_BACKEND_CONNECT` | Database login failed |
| 1021 | `DBGW_ERR_CANCELLED` | Cancelled |
| 1022 | `DBGW_ERR_INTERNAL` | Internal error |
| 1023 | `DBGW_ERR_VERSION_MISMATCH` | Plugin and gateway versions incompatible |
| 1024 | `DBGW_ERR_CONFIG` | Invalid option value |
| 1025 | `DBGW_ERR_BACKEND_UNAVAILABLE` | Backend not available on this gateway |
| 1026 | `DBGW_ERR_BUSY` | Gateway busy (too many clients) |

## Differences from 4D for ADO 2004

* Error codes and the format of error strings are new (see above).
* The gateway is a new program with a new protocol; old `DBGateway.exe`
  servers cannot be used with this plugin and vice versa.
* The gateway also runs on macOS, and uses ODBC there.
* Commands run in cooperative processes only, as before. A long query no
  longer freezes other 4D processes.

Open questions about the original behaviour are tracked in the
[ambiguity register](ambiguity-register.md).
