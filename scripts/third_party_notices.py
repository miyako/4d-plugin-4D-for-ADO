#!/usr/bin/env python3
"""Generate THIRD-PARTY-NOTICES/dbgw-client.txt for the plugin.

The plugin statically links the Rust client library (crates/dbgw-client). Its
crate closure is declared as one component in .github/plugin-pipeline.json
(template pitfall 30). This script lists the crates actually linked into the
plugin on macOS (arm64, x86-64) and Windows x64: normal dependencies only,
without build scripts' and procedural macros' dependencies, which are not
linked. For each crate it copies the license and notice files from the crate
source, and checks every license against the component's declared licenses.

    python3 scripts/third_party_notices.py          # write the notice file
    python3 scripts/third_party_notices.py --check  # fail if it is out of date

Run with the same Cargo.lock that the plugin build uses (--locked).
"""
import json
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
ROOT_CRATE = "dbgw-client"
COMPONENT = "dbgw-client"
TARGETS = ["aarch64-apple-darwin", "x86_64-apple-darwin", "x86_64-pc-windows-msvc"]
LICENSE_FILE = re.compile(r"(LICEN[CS]E|COPYING|NOTICE|COPYRIGHT|UNLICENSE)([-._].*)?$", re.I)
# For crates offering a choice ("MIT OR Apache-2.0"), the plugin distributes
# under the first license in this order that the crate offers.
PREFERENCE = ["MIT", "Apache-2.0", "ISC", "BSD-3-Clause"]


def metadata(target):
    out = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target],
        cwd=ROOT, check=True, capture_output=True, text=True).stdout
    return json.loads(out)


def linked_packages(meta):
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    members = set(meta["workspace_members"])
    start = next(i for i in members if packages[i]["name"] == ROOT_CRATE)
    seen, stack = set(), [start]
    while stack:
        pid = stack.pop()
        if pid in seen:
            continue
        seen.add(pid)
        for dep in nodes[pid]["deps"]:
            if not any(k["kind"] is None for k in dep["dep_kinds"]):
                continue  # dev- or build-dependency only
            pkg = packages[dep["pkg"]]
            if any("proc-macro" in t["kind"] for t in pkg["targets"]):
                continue  # runs in the compiler, not linked
            stack.append(dep["pkg"])
    return [packages[i] for i in seen if i not in members]


def chosen_licenses(expression, allowed):
    """Licenses under which the crate is redistributed (choice resolved)."""
    alternatives = [a.strip().strip("()") for a in re.split(r"\bOR\b", expression)]
    if len(alternatives) > 1 and not re.search(r"\bAND\b", expression):
        for pref in PREFERENCE:
            if pref in alternatives and pref in allowed:
                return [pref]
        raise SystemExit(f"no allowed choice in {expression!r}")
    if re.search(r"\bOR\b", expression):
        raise SystemExit(f"unsupported license expression {expression!r}; extend this script")
    return [p.strip().strip("()") for p in re.split(r"\bAND\b", expression)]


def render():
    config = json.loads((ROOT / ".github/plugin-pipeline.json").read_text())
    deps = config["dependencies"]
    component = deps["components"][COMPONENT]
    declared = set(re.findall(r"[A-Za-z0-9.+-]+", component["license"])) - {"AND", "OR", "WITH"}
    crates = {}
    for target in TARGETS:
        for pkg in linked_packages(metadata(target)):
            crates.setdefault((pkg["name"], pkg["version"]), (pkg, set()))[1].add(target)
    used = set()
    sections = []
    for (name, version), (pkg, targets) in sorted(crates.items()):
        expression = pkg.get("license")
        if not expression:
            raise SystemExit(f"{name} {version} has no SPDX license expression")
        licenses = chosen_licenses(expression, deps["allowed_licenses"])
        used.update(licenses)
        source = pathlib.Path(pkg["manifest_path"]).parent
        files = sorted(p for p in source.iterdir() if p.is_file() and LICENSE_FILE.match(p.name))
        if not files:
            raise SystemExit(f"{name} {version}: no license file in {source}")
        header = [
            "=" * 78,
            f"{name} {version}",
            f"License: {expression} (distributed under: {' AND '.join(licenses)})",
            f"Source: {pkg.get('repository') or 'https://crates.io/crates/' + name}",
            f"Platforms: {', '.join(sorted(targets))}",
            "=" * 78,
        ]
        body = []
        for f in files:
            text = f.read_text(encoding="utf-8", errors="strict").replace("\r\n", "\n").rstrip()
            body += [f"--- {f.name} ---", "", text, ""]
        sections.append("\n".join(header + [""] + body))
    if used != declared:
        raise SystemExit(f"component {COMPONENT} declares {sorted(declared)} but the crates use {sorted(used)}; "
                         "update .github/plugin-pipeline.json")
    intro = (
        "Third-party software statically linked into the DBGateway plugin through the\n"
        "dbgw-client Rust library. Generated by scripts/third_party_notices.py from\n"
        "Cargo.lock; do not edit by hand.\n\n")
    return intro + "\n".join(sections).rstrip() + "\n"


def main():
    path = ROOT / json.loads((ROOT / ".github/plugin-pipeline.json").read_text())[
        "dependencies"]["notices_dir"] / "dbgw-client.txt"
    text = render()
    if "--check" in sys.argv[1:]:
        if not path.exists() or path.read_text(encoding="utf-8") != text:
            raise SystemExit(f"{path.relative_to(ROOT)} is out of date; run scripts/third_party_notices.py")
        print("notices up to date")
        return
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8", newline="\n")
    print(f"wrote {path.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
