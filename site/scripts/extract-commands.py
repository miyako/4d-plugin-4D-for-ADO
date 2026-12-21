#!/usr/bin/env python3
"""Extract the 27-command reference from the 2004 *4D for ADO* guide.

Run once (the PDF itself is not committed):

    pdftotext -layout references/4D_for_ADO_2004.pdf /tmp/ado-guide.txt
    python3 site/scripts/extract-commands.py /tmp/ado-guide.txt

Writes site/reference/commands.json — parameter names, types, directions and
descriptions in the same shape the ADO site's gen-reference.py uses.
"""

import json
import re
import sys
from pathlib import Path

site = Path(__file__).resolve().parent.parent
text = Path(sys.argv[1]).read_text()

TYPES = ("String", "Text", "Integer", "Longint", "Real", "Date", "Time",
         "Blob", "Picture", "Array", "Boolean")
TYPE_RE = "|".join(TYPES)

# Page furniture to drop: running heads, rules, page numbers.
NOISE = re.compile(
    r"^(?:\s*4D For ADO\s*\d*\s*$|\s*version 2004\s*$|\s*_{10,}\s*$|\s*\d+\s*$)")

# Command header, e.g. "DBGateway_Connect (host; connStr) → Longint"
# or "DBGateway_Close (connID)" with no result arrow.
HEADER = re.compile(
    r"^DBGateway_([A-Za-z]+)\s*"
    r"\(([^)]*)\)\s*(?:→\s*(\w+))?\s*$")
ROW = re.compile(
    rf"^(\w+)\s+({TYPE_RE})\s+([→←])\s+(.*?)\s*$")
RESULT = re.compile(rf"^Function result\s+({TYPE_RE})\s+([→←])\s+(.*?)\s*$")

lines = [NOISE.sub("", l).rstrip() for l in text.split("\n")]

# Locate headers. Running heads also start with "DBGateway_..." followed by
# lots of spaces and "4D For ADO"; the signature line always has "(args)".
heads = [(i, m) for i, l in enumerate(lines) if (m := HEADER.match(l))]
assert len(heads) == 27, f"expected 27 command headers, found {len(heads)}"

commands = []
for idx, (i, m) in enumerate(heads):
    end = heads[idx + 1][0] if idx + 1 < len(heads) else len(lines)
    block = lines[i:end]
    name = "DBGateway_" + m.group(1)
    signature = block[0].strip()
    ret = m.group(3)

    params, result = [], None
    in_params = False
    desc_start = None
    for j, l in enumerate(block[1:], start=1):
        s = l.strip()
        if s.startswith("Parameter"):
            in_params = True
            continue
        if in_params:
            rm = RESULT.match(s)
            if rm:
                result = {"type": rm.group(1), "dir": rm.group(2),
                          "desc": rm.group(3)}
                in_params = False
                continue
            pm = ROW.match(s)
            if pm:
                params.append({"name": pm.group(1), "type": pm.group(2),
                               "dir": pm.group(3), "desc": pm.group(4)})
                continue
            if s == "":
                continue
            if s == "Description":
                in_params = False
                desc_start = j + 1
                break
            # Wrapped description continuation (e.g. "DBGateway_Connect" on
            # its own line): append to the previous parameter's description.
            if params:
                params[-1]["desc"] += " " + s
                continue
            in_params = False
        if s == "Description":
            desc_start = j + 1
            break

    # Description text: join wrapped lines until "Example" / "Note:" / next command.
    description = ""
    if desc_start is not None:
        buf = []
        for l in block[desc_start:]:
            s = l.strip()
            if not s:
                if buf:
                    break
                continue
            if s.startswith(("Example", "Note:", "Syntax", "DBGateway_")):
                break
            buf.append(s)
        description = " ".join(buf)

    commands.append({
        "name": name,
        "signature": signature,
        "return": ret,
        "params": params,
        "result": result,
        "description": description,
    })

out = site / "reference/commands.json"
out.parent.mkdir(exist_ok=True)
out.write_text(json.dumps(commands, indent=1, ensure_ascii=False) + "\n")
for c in commands:
    print(f"{c['name']}: {len(c['params'])} params, ret={c['return']}, "
          f"desc={len(c['description'])} chars")
