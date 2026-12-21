#!/usr/bin/env python3
"""Generate the command reference pages under src/content/docs/reference/.

Inputs:
  plugin/manifest.json          command order, themes and 4D type tokens — via
                                the repo checkout
  site/reference/commands.json  parameter names, directions and descriptions
                                extracted once from the 2004 *4D for ADO*
                                reference guide (references/4D_for_ADO_2004.pdf,
                                not committed; regenerate it with
                                scripts/extract-commands.py)

Output: site/src/content/docs/reference/<group>.mdx — committed documentation,
regenerate after manifest.json changes:

    python3 site/scripts/gen-reference.py
    ADO_REPO=/path/to/checkout python3 site/scripts/gen-reference.py
"""

import json
import os
import re
import sys
from pathlib import Path

site = Path(__file__).resolve().parent.parent
repo = Path(os.environ.get("ADO_REPO") or site.parent)

# Manifest tokens (&T etc.) -> 4D v21 types shown on the site.
MANIFEST_TYPES = {"T": "Text", "L": "Longint", "8": "Real", "I": "Integer",
                  "D": "Date", "H": "Time", "P": "Picture", "O": "Blob"}
# PDF types -> 4D v21 types.
PDF_TYPES = {"String": "Text", "Text": "Text", "Integer": "Integer",
             "Longint": "Longint", "Real": "Real", "Date": "Date",
             "Time": "Time", "Blob": "Blob", "Picture": "Picture",
             "Array": "Array", "Boolean": "Boolean"}

GROUPS = [
    ("connection", "Connection", "connect, inspect and close gateway sessions"),
    ("query", "Queries", "run statements and iterate results"),
    ("fields", "Field values", "read fields as 4D types, including Picture and BLOB"),
    ("parameters", "Bound parameters", "register %n tag values for Select and Execute"),
]

SLUG = {"DBGateway Connection": "connection", "DBGateway Query": "query",
        "DBGateway Fields": "fields", "DBGateway Parameters": "parameters"}

GROUP_NOTES = {
    "connection": """
## Connecting through the gateway

Commands never talk to the database directly: `DBGateway_Connect(host;
connStr)` opens a session on a **DBGateway service**, which owns the ODBC,
OLE DB or ADO driver. `host` is `""` for the gateway on this machine
(127.0.0.1:19790), `"name"`, `"name:port"`, `"[v6]:port"`, or a `tls://` /
`tcp://` scheme — non-loopback addresses always use TLS.

`connStr` is your driver's connection string passed through unchanged, plus
optional `DBGW_` attributes (`DBGW_Backend`, `DBGW_CommandTimeout`,
`DBGW_GatewayToken`, …) that are stripped before it reaches the driver — see
[the user guide](../../docs/user-guide/). It returns a connection ID, or 0 on
failure; read `DBGateway_ErrorCode(0)` / `DBGateway_ErrorString(0)` for
connection-less errors.
""",
    "query": """
## Results and errors

`DBGateway_Select` returns a selection ID (0 on failure); rows are fetched in
pages (`DBGW_FetchRows`, default 100) so memory stays bounded. `DBGateway_Execute`
runs a statement without a result. `DBGateway_CloseSelect` releases a
selection; `DBGateway_Close` closes the connection and every selection it owns.

Errors are reported through `DBGateway_ErrorCode` / `DBGateway_ErrorString` on
the connection — there are no per-command status returns. Codes are the
`DBGW_ERR_*` constants (1001–1026); database errors carry the driver's own
message and SQLSTATE in the error string.
""",
    "fields": """
## Reading values

All getters take `(sel; index; outputs…)` with **zero-based** field indexes and
write into the trailing parameter(s) — there is no function result.
`DBGateway_GetDateField` and `DBGateway_GetTimeField` return a single 4D Date /
Time (the 2004 guide split them into separate components).

NULL gives the empty value of the variable's type unless
`DBGW_NullPolicy=error` (error 1014). Numbers are range-checked: a value that
does not fit gives error 1013. Binary columns must be read with
`GetBlobField` / `GetPictureField`. When a getter fails the variable is left
unchanged and the error is recorded on the connection.
""",
    "parameters": """
## Parameters and tags

Use `%1`, `%2`, … in the SQL and add a value for each tag with
`DBGateway_Add…Parameter(conn; tag; value)` before `Select` or `Execute`.
Values are bound by the driver, never pasted into the SQL.

* `%n` inside string literals, quoted identifiers and comments is not a tag.
* A tag can appear more than once; adding the same tag twice keeps the last
  value.
* Parameters are cleared after a successful `Select`/`Execute` and kept after
  a failure.
* An empty date (`!00-00-00!`) is sent as NULL. Don't mix tags with `?`
  markers in one statement.
""",
}

# ---------------------------------------------------------------------------
# plugin/manifest.json: name -> (theme slug, type tokens, return token)

manifest = json.loads((repo / "plugin/manifest.json").read_text())
commands = []
for c in manifest["commands"]:
    m = re.match(r"(DBGateway_\w+)\(([^)]*)\)(?::([A-Za-z0-9]+))?", c["syntax"])
    name, args, ret = m.group(1), m.group(2), m.group(3)
    tokens = [MANIFEST_TYPES.get(t.lstrip("&"), t) for t in args.split(";")]
    commands.append({"name": name, "theme": SLUG.get(c.get("theme"), "query"),
                     "types": tokens, "ret": MANIFEST_TYPES.get(ret, ret or "")})

order = [c["name"] for c in commands]
by_name = {c["name"]: c for c in commands}

# PDF extract: name -> params (name, dir, desc), description, return
pdf = {e["name"]: e for e in
       json.loads((site / "reference/commands.json").read_text())}


# The 2004 guide splits date/time results into day/month/year (and
# hour/minutes/seconds) output parameters; this implementation returns a single
# 4D Date / Time instead (see docs/ambiguity-register.md). Render those two
# commands from the manifest signature with the guide's first two parameter
# names.
DATE_TIME_OVERRIDES = {
    "DBGateway_GetDateField": ("value", "Date",
        "Receives the field value as a 4D Date (the 2004 guide used separate "
        "day, month and year outputs)."),
    "DBGateway_GetTimeField": ("value", "Time",
        "Receives the field value as a 4D Time, whole seconds "
        "(the 2004 guide used separate hour, minutes and seconds outputs; "
        "fractions are truncated — use GetTextField to keep them)."),
}


def esc(s):
    return s.replace("|", "\\|")


def render_command(name):
    e = pdf[name]
    info = by_name[name]
    types = info["types"]
    pdf_params = e["params"]
    override = DATE_TIME_OVERRIDES.get(name)
    if override and len(types) != len(pdf_params):
        value_name, value_type, value_desc = override
        pdf_params = [pdf_params[0], pdf_params[1],
                      {"name": value_name, "type": value_type, "dir": "←",
                       "desc": value_desc}]
    if len(types) != len(pdf_params):
        print(f"warning: {name}: {len(types)} manifest types vs "
              f"{len(pdf_params)} pdf params", file=sys.stderr)

    parts = []
    for i, p in enumerate(pdf_params):
        typ = types[i] if i < len(types) else PDF_TYPES.get(p["type"], p["type"])
        direction = p["dir"] or ""
        suffix = {"→": "", "←": "←", "↔": "↔"}.get(direction, "")
        parts.append(f"{p['name']}: {typ}{suffix}")
    sig_params = "; ".join(parts) if parts else ""
    ret = info["ret"] or PDF_TYPES.get(e["return"] or "", e["return"] or "")
    signature = f"`{name}({sig_params})" + (f" : {ret}" if ret else "") + "`"

    lines = [f"### `{name}`", "", signature, ""]
    if pdf_params:
        lines += ["| Parameter | Type | Description |", "|---|---|---|"]
        for i, p in enumerate(pdf_params):
            typ = types[i] if i < len(types) else PDF_TYPES.get(p["type"], p["type"])
            arrow = {"→": "→", "←": "←", "↔": "↔"}.get(p["dir"], "")
            desc = esc(p["desc"])
            if arrow:
                desc = f"{arrow} {desc}"
            lines.append(f"| `{p['name']}` | {typ} | {desc} |")
        lines.append("")
    if e["result"] and e["result"].get("desc"):
        lines.append(f"**Returns:** {esc(e['result']['desc'])}")
        lines.append("")
    if e["description"]:
        lines.append(esc(e["description"]))
        lines.append("")
    return "\n".join(lines)


outdir = site / "src/content/docs/reference"
outdir.mkdir(parents=True, exist_ok=True)

for group, title, blurb in GROUPS:
    names = [c["name"] for c in commands if c["theme"] == group]
    fm = (
        "---\n"
        f'title: "Command reference: {title}"\n'
        f'description: "{blurb} — signatures, parameters and behavior of the DBGateway_* commands in this group."\n'
        "sidebar:\n"
        f"  order: {GROUPS.index((group, title, blurb)) + 1}\n"
        "editUrl: false\n"
        "---\n\n"
    )
    body = (
        f"The {len(names)} command{'s' if len(names) != 1 else ''} of the *{title}* group, in manifest order. "
        "Parameter descriptions come from the 2004 reference guide; signatures reflect this "
        "implementation. Commands talk to a DBGateway service, not to the database directly — see "
        "[the user guide](../../docs/user-guide/) for connection strings, `DBGW_` attributes and "
        "the error codes.\n\n"
    )
    body += "\n".join(render_command(n) for n in names)
    body += GROUP_NOTES.get(group, "")
    (outdir / f"{group}.mdx").write_text(fm + body)
    print(f"reference/{group}.mdx: {len(names)} commands")
