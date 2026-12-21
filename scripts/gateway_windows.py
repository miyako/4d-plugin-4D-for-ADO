#!/usr/bin/env python3
"""Windows gateway package: signing evidence checks and a reproducible ZIP.

The gateway executable is signed by the central Windows signer, which returns an
evidence file binding the signed output to this repository, workflow run and
attempt. This script verifies that binding and assembles the downloadable
package deterministically, so two builds of one source commit and one signed
executable produce byte-identical archives.

  gateway_windows.py verify-evidence --evidence evidence.json --unsigned dbgateway.exe ...
  gateway_windows.py package --exe dbgateway.exe --version 0.1.2 ... --output ...
"""

import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import re
import sys
import zipfile

ROOT = Path(__file__).resolve().parents[1]
SCHEMA = 1
VERSION = re.compile(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)")
COMMIT = re.compile(r"[0-9a-f]{40}")
SHA256 = re.compile(r"[0-9a-f]{64}")
# The gateway must run on a stock Windows install: the static CRT is a build
# flag, and a reintroduced dynamic runtime shows up as these imports.
DYNAMIC_CRT = re.compile(
    r"^(vcruntime\d*|msvcp\d*|msvcr\d*|ucrtbase|concrt\d*|api-ms-win-crt-)",
    re.IGNORECASE)
EXECUTABLE = "dbgateway.exe"
# 1980-01-01 stores as the ZIP epoch: fixed, so archives are reproducible.
ZIP_EPOCH = (1980, 1, 1, 0, 0, 0)


class PackageError(ValueError):
    """A failed package contract."""


def require(condition, message):
    if not condition:
        raise PackageError(message)


def sha256_bytes(data):
    return hashlib.sha256(data).hexdigest()


def sha256_file(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for block in iter(lambda: handle.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def require_pe(path):
    """Accept only a PE image: the signer signs PE and MSIX, never anything else."""
    require(path.is_file(), f"missing file: {path}")
    with open(path, "rb") as handle:
        header = handle.read(0x40)
    require(header[:2] == b"MZ", f"not a DOS/PE image: {path}")
    offset = int.from_bytes(header[0x3C:0x40], "little")
    with open(path, "rb") as handle:
        handle.seek(offset)
        require(handle.read(4) == b"PE\0\0", f"missing PE signature: {path}")


def pe_imports(path):
    """DLL names in the import directory of a PE32/PE32+ image."""
    import struct

    data = Path(path).read_bytes()
    require(data[:2] == b"MZ", f"not a DOS/PE image: {path}")
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    require(data[pe:pe + 4] == b"PE\0\0", f"missing PE signature: {path}")
    sections_count = struct.unpack_from("<H", data, pe + 6)[0]
    optional_size = struct.unpack_from("<H", data, pe + 20)[0]
    optional = pe + 24
    magic = struct.unpack_from("<H", data, optional)[0]
    require(magic in (0x10B, 0x20B), f"unknown optional header: {path}")
    directories = optional + (112 if magic == 0x20B else 96)
    import_rva, import_size = struct.unpack_from("<II", data, directories + 8)
    if import_rva == 0:
        return []
    sections = []
    table = optional + optional_size
    for index in range(sections_count):
        entry = table + index * 40
        virtual_size, virtual_address, raw_size, raw_offset = struct.unpack_from(
            "<IIII", data, entry + 8)
        sections.append((virtual_address, max(virtual_size, raw_size), raw_offset))

    def offset(rva):
        for virtual_address, size, raw_offset in sections:
            if virtual_address <= rva < virtual_address + size:
                return raw_offset + (rva - virtual_address)
        raise PackageError(f"import data outside the image sections: {path}")

    names = []
    cursor = offset(import_rva)
    while True:
        descriptor = struct.unpack_from("<IIIII", data, cursor)
        if descriptor[3] == 0:
            return names
        start = offset(descriptor[3])
        end = data.index(b"\0", start)
        names.append(data[start:end].decode("ascii", "replace"))
        cursor += 20


def require_portable_runtime(path):
    """Refuses a binary that needs a redistributable C runtime."""
    imports = pe_imports(path)
    dynamic = [name for name in imports if DYNAMIC_CRT.match(name)]
    require(not dynamic,
            f"the executable needs a redistributable runtime: {', '.join(dynamic)}")
    return imports


def load_evidence(path):
    try:
        evidence = json.loads(Path(path).read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as error:
        raise PackageError(f"cannot read signing evidence: {error}") from error
    require(evidence.get("schema_version") == SCHEMA, "unsupported evidence schema")
    require(isinstance(evidence.get("source"), dict), "evidence has no source")
    require(isinstance(evidence.get("files"), list), "evidence has no file list")
    return evidence


def verify_evidence(evidence, *, unsigned, repository, run_id, run_attempt,
                    commit, workflow_ref, name=EXECUTABLE):
    """Checks that this signed file came from this run; returns the file entry."""
    require(evidence.get("schema_version") == SCHEMA, "unsupported evidence schema")
    source = evidence["source"]
    require(source.get("repository") == repository,
            f"evidence is for {source.get('repository')}, not {repository}")
    require(str(source.get("run_id")) == str(run_id), "evidence is from another run")
    require(str(source.get("run_attempt")) == str(run_attempt),
            "evidence is from another run attempt")
    require(source.get("commit") == commit, "evidence is from another commit")
    require(source.get("workflow_ref") == workflow_ref,
            "evidence is from another caller workflow")
    require(isinstance(source.get("artifact_sha256"), str)
            and SHA256.fullmatch(source["artifact_sha256"]),
            "evidence has no artifact digest")
    files = evidence["files"]
    require(len(files) == 1, "evidence covers more than one file")
    entry = files[0]
    require(entry.get("path") == name, f"evidence covers {entry.get('path')!r}, not {name}")
    require(sha256_file(unsigned) == entry.get("original_sha256"),
            "the unsigned file does not match the signed evidence")
    signed = entry.get("signed_sha256")
    require(isinstance(signed, str) and SHA256.fullmatch(signed),
            "evidence has no signed digest")
    require(signed != entry.get("original_sha256"), "signing did not change the file")
    signature = entry.get("signature")
    require(isinstance(signature, dict), "evidence has no signature block")
    require(signature.get("valid") is True, "signature is not valid")
    require(signature.get("timestamped") is True, "signature is not timestamped")
    require(bool(signature.get("subject")), "signature has no subject")
    return entry


def package_manifest(*, version, commit, files, evidence_source, signature):
    require(VERSION.fullmatch(version), f"not a semantic version: {version!r}")
    require(COMMIT.fullmatch(commit), f"not a commit id: {commit!r}")
    return {
        "schema_version": SCHEMA,
        "product": "DBGateway",
        "version": version,
        "tag": f"v{version}",
        "source_commit": commit,
        "platform": "windows-x64",
        "files": files,
        "signing": {
            "repository": evidence_source["repository"],
            "workflow_ref": evidence_source["workflow_ref"],
            "run_id": str(evidence_source["run_id"]),
            "run_attempt": str(evidence_source["run_attempt"]),
            "policy_ref": evidence_source.get("policy_ref"),
            "policy_sha": evidence_source.get("policy_sha"),
            "subject": signature["subject"],
            "timestamped": True,
        },
    }


def add_file(archive, name, data):
    info = zipfile.ZipInfo(name, date_time=ZIP_EPOCH)
    info.compress_type = zipfile.ZIP_DEFLATED
    info.external_attr = 0o644 << 16
    archive.writestr(info, data)


def package_files(exe, config, scripts, license_path):
    """The exact payload the package and the installer both carry."""
    require(Path(license_path).is_file(), f"missing {license_path}")
    payload = {EXECUTABLE: Path(exe).read_bytes()}
    payload["dbgateway.toml.example"] = Path(config).read_bytes()
    for name in ("install-service.ps1", "uninstall-service.ps1", "README.txt"):
        payload[name] = (Path(scripts) / name).read_bytes()
    payload["LICENSE.txt"] = Path(license_path).read_bytes()
    return payload


def write_package(payload, manifest, output):
    payload = dict(payload)
    payload["PACKAGE.json"] = (
        json.dumps(manifest, indent=2, sort_keys=True, ensure_ascii=False) + "\n").encode()
    sums = "".join(f"{sha256_bytes(data)}  {name}\n" for name, data in sorted(payload.items()))
    payload["SHA256SUMS"] = sums.encode()
    output = Path(output)
    output.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(output, "w") as archive:
        for name, data in sorted(payload.items()):
            add_file(archive, name, data)
    require(output.is_file() and output.stat().st_size > 0, "empty package")
    return output


def build_package(*, exe, version, commit, config, scripts, license_path, evidence,
                  unsigned, output, repository=None, run_id=None, run_attempt=None,
                  workflow_ref=None):
    """Writes the release ZIP; returns the archive path."""
    exe, output = Path(exe), Path(output)
    require_pe(exe)
    require_pe(unsigned)
    source = evidence["source"]
    entry = verify_evidence(
        evidence,
        unsigned=unsigned,
        repository=repository or source["repository"],
        run_id=run_id or source["run_id"],
        run_attempt=run_attempt or source["run_attempt"],
        commit=commit,
        workflow_ref=workflow_ref or source["workflow_ref"],
    )
    require(sha256_file(exe) == entry["signed_sha256"],
            "the signed executable does not match the signing evidence")
    payload = package_files(exe, config, scripts, license_path)
    files = {name: sha256_bytes(data) for name, data in sorted(payload.items())}
    manifest = package_manifest(
        version=version,
        commit=commit,
        files=files,
        evidence_source=evidence["source"],
        signature=entry["signature"],
    )
    return write_package(payload, manifest, output)


def build_rehearsal_package(*, exe, version, commit, config, scripts, license_path,
                            output):
    """Writes a ZIP with no signing claim, for a workflow rehearsal only.

    `verify-package` rejects these archives, so a rehearsal package can never
    stand in for a signed release: it exists to compile and exercise the
    installer before the central signer is activated for this repository.
    """
    exe = Path(exe)
    require_pe(exe)
    payload = package_files(exe, config, scripts, license_path)
    files = {name: sha256_bytes(data) for name, data in sorted(payload.items())}
    manifest = {
        "schema_version": SCHEMA,
        "product": "DBGateway",
        "version": version,
        "tag": f"v{version}",
        "source_commit": commit,
        "platform": "windows-x64",
        "files": files,
        "signing": None,
        "verification": "unsigned-rehearsal",
    }
    require(VERSION.fullmatch(version), f"not a semantic version: {version!r}")
    require(COMMIT.fullmatch(commit), f"not a commit id: {commit!r}")
    return write_package(payload, manifest, output)


def verify_package(path, *, version, commit):
    """Checks a package against its own manifest and checksum list."""
    with zipfile.ZipFile(path) as archive:
        names = set(archive.namelist())
        require("SHA256SUMS" in names and "PACKAGE.json" in names,
                "package has no manifest")
        for name in names:
            require(len(PurePosixPath(name).parts) == 1, f"nested archive member: {name}")
        manifest = json.loads(archive.read("PACKAGE.json"))
        require(manifest.get("schema_version") == SCHEMA, "unsupported manifest schema")
        require(isinstance(manifest.get("signing"), dict),
                "package carries no signing record (unsigned rehearsal)")
        require(manifest.get("version") == version, "manifest version differs")
        require(manifest.get("source_commit") == commit, "manifest commit differs")
        require(manifest["files"] == {
            name: sha256_bytes(archive.read(name)) for name in names
            if name not in ("SHA256SUMS", "PACKAGE.json")}, "manifest file digests differ")
        for line in archive.read("SHA256SUMS").decode().splitlines():
            digest, _, name = line.partition("  ")
            require(name in names, f"checksum for missing file: {name}")
            require(sha256_bytes(archive.read(name)) == digest, f"checksum mismatch: {name}")
        require(archive.read(EXECUTABLE)[:2] == b"MZ", "packaged executable is not a PE image")
    return manifest


def use_utf8(stream):
    """Let a stream carry the signer's subject, which is written in Japanese.

    A Windows console defaults to a legacy code page, so printing the subject of
    a real signature raised UnicodeEncodeError *after* the evidence had been
    verified -- a failure that looked like a verification failure.
    """
    reconfigure = getattr(stream, "reconfigure", None)
    if reconfigure is None:
        return False
    try:
        reconfigure(encoding="utf-8", errors="backslashreplace")
    except (ValueError, OSError):
        return False
    return True


def main(argv=None):
    for stream in (sys.stdout, sys.stderr):
        use_utf8(stream)
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    subparsers = parser.add_subparsers(dest="command", required=True)

    verify = subparsers.add_parser("verify-evidence",
                                   help="Check that a signed file belongs to this run")
    verify.add_argument("--evidence", type=Path, required=True)
    verify.add_argument("--unsigned", type=Path, required=True)
    verify.add_argument("--repository", required=True)
    verify.add_argument("--run-id", required=True)
    verify.add_argument("--run-attempt", required=True)
    verify.add_argument("--commit", required=True)
    verify.add_argument("--workflow-ref", required=True)
    verify.add_argument("--name", default=EXECUTABLE)

    package = subparsers.add_parser("package", help="Assemble the release ZIP")
    package.add_argument("--exe", type=Path, required=True)
    package.add_argument("--unsigned", type=Path, required=True)
    package.add_argument("--evidence", type=Path, required=True)
    package.add_argument("--version", required=True)
    package.add_argument("--commit", required=True)
    package.add_argument("--config", type=Path,
                         default=ROOT / "packaging" / "config" / "dbgateway.toml")
    package.add_argument("--scripts", type=Path, default=ROOT / "packaging" / "windows")
    package.add_argument("--license", type=Path, default=ROOT / "LICENSE")
    package.add_argument("--output", type=Path, required=True)
    package.add_argument("--repository")
    package.add_argument("--run-id")
    package.add_argument("--run-attempt")
    package.add_argument("--workflow-ref")

    rehearsal = subparsers.add_parser(
        "package-rehearsal",
        help="Assemble a ZIP with no signing record, for a workflow rehearsal")
    rehearsal.add_argument("--exe", type=Path, required=True)
    rehearsal.add_argument("--version", required=True)
    rehearsal.add_argument("--commit", required=True)
    rehearsal.add_argument("--config", type=Path,
                           default=ROOT / "packaging" / "config" / "dbgateway.toml")
    rehearsal.add_argument("--scripts", type=Path, default=ROOT / "packaging" / "windows")
    rehearsal.add_argument("--license", type=Path, default=ROOT / "LICENSE")
    rehearsal.add_argument("--output", type=Path, required=True)

    check = subparsers.add_parser("verify-package", help="Check an assembled ZIP")
    check.add_argument("--archive", type=Path, required=True)
    check.add_argument("--version", required=True)
    check.add_argument("--commit", required=True)

    imports = subparsers.add_parser("imports",
                                    help="Reject a redistributable-runtime dependency")
    imports.add_argument("--exe", type=Path, required=True)

    args = parser.parse_args(argv)
    try:
        if args.command == "verify-evidence":
            entry = verify_evidence(
                load_evidence(args.evidence),
                unsigned=args.unsigned,
                repository=args.repository,
                run_id=args.run_id,
                run_attempt=args.run_attempt,
                commit=args.commit,
                workflow_ref=args.workflow_ref,
                name=args.name,
            )
            print(f"{args.name} signed sha256={entry['signed_sha256']} "
                  f"subject={entry['signature']['subject']}")
        elif args.command == "package":
            output = build_package(
                exe=args.exe,
                version=args.version,
                commit=args.commit,
                config=args.config,
                scripts=args.scripts,
                license_path=args.license,
                evidence=load_evidence(args.evidence),
                unsigned=args.unsigned,
                output=args.output,
                repository=args.repository,
                run_id=args.run_id,
                run_attempt=args.run_attempt,
                workflow_ref=args.workflow_ref,
            )
            print(f"wrote {output} sha256={sha256_file(output)}")
        elif args.command == "package-rehearsal":
            output = build_rehearsal_package(
                exe=args.exe,
                version=args.version,
                commit=args.commit,
                config=args.config,
                scripts=args.scripts,
                license_path=args.license,
                output=args.output,
            )
            print(f"wrote rehearsal {output} sha256={sha256_file(output)}")
        elif args.command == "imports":
            names = require_portable_runtime(args.exe)
            print(f"{args.exe} imports {', '.join(sorted(names, key=str.lower))}")
        else:
            manifest = verify_package(args.archive, version=args.version, commit=args.commit)
            print(f"verified {args.archive} ({manifest['version']}, {manifest['source_commit']})")
    except PackageError as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
