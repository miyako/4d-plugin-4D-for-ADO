"""Hermetic tests for the Windows gateway package: evidence binding and ZIP."""

import hashlib
import io
import json
import re
from pathlib import Path
import sys
import tempfile
import unittest
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import gateway_windows

ROOT = Path(__file__).resolve().parents[2]
DATA = Path(__file__).resolve().parent / "data"
COMMIT = "a" * 40
WORKFLOW_REF = ("miyako/4d-plugin-4D-for-ADO/.github/workflows/"
                "gateway-windows.yml@refs/heads/main")
BINDING = dict(
    repository="miyako/4d-plugin-4D-for-ADO",
    run_id="12345",
    run_attempt="1",
    commit=COMMIT,
    workflow_ref=WORKFLOW_REF,
)


def make_pe(payload=b"gateway"):
    """Minimal DOS/PE header pair: MZ, e_lfanew at 0x3c and a PE signature."""
    data = bytearray(0x100)
    data[0:2] = b"MZ"
    data[0x3C:0x40] = (0x80).to_bytes(4, "little")
    data[0x80:0x84] = b"PE\0\0"
    return bytes(data) + payload


def make_import_pe(*dlls):
    """Minimal PE32+ image whose import directory names the given DLLs."""
    import struct

    section_rva = 0x1000
    names = b""
    name_rvas = []
    for dll in dlls:
        name_rvas.append(section_rva + 20 * (len(dlls) + 1) + len(names))
        names += dll.encode() + b"\0"
    blob = bytearray(20 * (len(dlls) + 1))
    for index, rva in enumerate(name_rvas):
        struct.pack_into("<IIIII", blob, index * 20, 0, 0, 0, rva, 0)
    blob += names
    blob = bytes(blob).ljust((len(blob) + 0x1FF) & ~0x1FF, b"\0")

    dos = bytearray(0x40)
    dos[0:2] = b"MZ"
    struct.pack_into("<I", dos, 0x3C, 0x40)
    coff = struct.pack("<HHIIIHH", 0x8664, 1, 0, 0, 0, 240, 0x22)
    optional = bytearray(240)
    struct.pack_into("<H", optional, 0, 0x20B)
    struct.pack_into("<Q", optional, 24, 0x140000000)
    struct.pack_into("<I", optional, 32, 0x1000)
    struct.pack_into("<I", optional, 36, 0x200)
    struct.pack_into("<I", optional, 56, section_rva + len(blob))
    struct.pack_into("<I", optional, 108, 16)
    struct.pack_into("<II", optional, 112 + 8, section_rva, 20 * (len(dlls) + 1))
    section = struct.pack("<8sIIIIIIHHI", b".rdata", len(blob), section_rva,
                          len(blob), 0x200, 0, 0, 0, 0, 0x40000040)
    head = bytes(dos) + b"PE\0\0" + coff + bytes(optional) + section
    return head.ljust(0x200, b"\0") + blob


def digest(data):
    return hashlib.sha256(data).hexdigest()


def evidence(original, signed, **source_overrides):
    source = {
        "repository": "miyako/4d-plugin-4D-for-ADO",
        "repository_id": 1484321869,
        "owner_id": 1725068,
        "workflow_ref": WORKFLOW_REF,
        "service_workflow_ref": ("miyako/4d-windows-signing/.github/workflows/"
                                 "sign-windows.yml@" + "3" * 40),
        "ref": "refs/heads/main",
        "event": "workflow_dispatch",
        "commit": COMMIT,
        "run_id": 12345,
        "run_attempt": 1,
        "artifact_id": 999,
        "artifact_sha256": "0" * 64,
        "policy_ref": "miyako/4d-windows-signing@main",
        "policy_sha": "1" * 40,
    }
    source.update(source_overrides)
    return {
        "schema_version": 1,
        "source": source,
        "files": [{
            "path": "dbgateway.exe",
            "original_sha256": original,
            "signed_sha256": signed,
            "signature": {
                "valid": True,
                "subject": "CN=Example, O=Example Japan, C=JP",
                "profile_eku": "1.3.6.1.4.1.311.97.463203905.194164305.189419576.777365369",
                "signer_root_sha256": "2" * 64,
                "timestamp_root_sha256": "4" * 64,
                "timestamped": True,
            },
        }],
    }


class RecordedSignerEvidenceTests(unittest.TestCase):
    """The signer's own output, captured from release run 50761797035.

    The fixture keeps every field the central signer emits, including the ones
    the verifier does not read, so a change in what the signer writes shows up
    here instead of in the first signed release run.
    """

    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        recorded = json.loads((DATA / "signer-evidence.json").read_text(encoding="utf-8"))
        self.unsigned = Path(self.directory.name) / "dbgateway.exe"
        self.unsigned.write_bytes(make_pe(b"unsigned"))
        self.signed = Path(self.directory.name) / "signed.exe"
        self.signed.write_bytes(make_pe(b"signed"))
        entry = recorded["files"][0]
        entry["path"] = "dbgateway.exe"
        entry["signature"]["path"] = "dbgateway.exe"
        entry["original_sha256"] = digest(self.unsigned.read_bytes())
        entry["signed_sha256"] = digest(self.signed.read_bytes())
        self.recorded = recorded
        self.evidence = recorded

    def test_verifies_the_signers_own_evidence(self):
        source = self.recorded["source"]
        entry = gateway_windows.verify_evidence(
            self.recorded, unsigned=self.unsigned, repository=source["repository"],
            run_id=source["run_id"], run_attempt=source["run_attempt"],
            commit=source["commit"], workflow_ref=source["workflow_ref"])
        self.assertTrue(entry["signature"]["timestamped"])
        self.assertIn("株式会社", entry["signature"]["subject"])

    def test_the_fixture_keeps_the_whole_signer_contract(self):
        self.assertEqual(set(self.recorded), {"schema_version", "source", "files"})
        self.assertEqual(set(self.recorded["source"]), {
            "repository", "repository_id", "owner_id", "workflow_ref",
            "service_workflow_ref", "ref", "event", "commit", "run_id",
            "run_attempt", "artifact_id", "artifact_sha256", "policy_ref",
            "policy_sha"})
        signature = self.recorded["files"][0]["signature"]
        self.assertEqual(set(signature), {
            "path", "valid", "subject", "profile_eku", "signer_thumbprint",
            "signer_root_sha256", "timestamped", "timestamp_subject",
            "timestamp_root_sha256"})
        self.assertTrue(signature["valid"])
        self.assertTrue(signature["timestamped"])

    def test_refuses_recorded_evidence_from_another_caller(self):
        source = self.recorded["source"]
        with self.assertRaises(gateway_windows.PackageError):
            gateway_windows.verify_evidence(
                self.recorded, unsigned=self.unsigned, repository=source["repository"],
                run_id=source["run_id"], run_attempt=source["run_attempt"],
                commit=source["commit"],
                workflow_ref=source["workflow_ref"].replace(
                    "release.yml", "gateway-windows.yml"))


class EvidenceTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.unsigned = Path(self.directory.name) / "dbgateway.exe"
        self.unsigned.write_bytes(make_pe(b"unsigned"))
        self.signed = Path(self.directory.name) / "signed.exe"
        self.signed.write_bytes(make_pe(b"signed"))
        self.evidence = evidence(digest(self.unsigned.read_bytes()),
                                 digest(self.signed.read_bytes()))

    def verify(self, **overrides):
        binding = dict(BINDING, **overrides)
        return gateway_windows.verify_evidence(self.evidence, unsigned=self.unsigned, **binding)

    def test_accepts_multiple_run_ids_as_strings_or_numbers(self):
        entry = self.verify()
        self.assertEqual(entry["signed_sha256"], digest(self.signed.read_bytes()))
        self.evidence["source"]["run_id"] = "12345"
        self.verify(run_attempt=1)

    def test_rejects_another_run_attempt_commit_or_caller(self):
        for overrides in ({"run_id": "1"}, {"run_attempt": "2"}, {"commit": "b" * 40},
                          {"workflow_ref": WORKFLOW_REF.replace("gateway", "other")},
                          {"repository": "miyako/other"}):
            with self.subTest(overrides=overrides):
                with self.assertRaises(gateway_windows.PackageError):
                    self.verify(**overrides)

    def test_rejects_tampered_unsigned_file(self):
        self.unsigned.write_bytes(make_pe(b"tampered"))
        with self.assertRaisesRegex(gateway_windows.PackageError, "does not match"):
            self.verify()

    def test_rejects_unsigned_signature_blocks(self):
        for field, value, message in (
            ("valid", False, "not valid"),
            ("timestamped", False, "not timestamped"),
            ("subject", "", "no subject"),
        ):
            with self.subTest(field=field):
                evidence = json.loads(json.dumps(self.evidence))
                evidence["files"][0]["signature"][field] = value
                with self.assertRaisesRegex(gateway_windows.PackageError, message):
                    gateway_windows.verify_evidence(evidence, unsigned=self.unsigned, **BINDING)

    def test_rejects_missing_or_unchanged_signed_digest(self):
        self.evidence["files"][0]["signed_sha256"] = self.evidence["files"][0]["original_sha256"]
        with self.assertRaisesRegex(gateway_windows.PackageError, "did not change"):
            self.verify()
        del self.evidence["files"][0]["signed_sha256"]
        with self.assertRaisesRegex(gateway_windows.PackageError, "no signed digest"):
            self.verify()

    def test_rejects_evidence_for_another_file_set(self):
        self.evidence["files"].append(dict(self.evidence["files"][0], path="setup.exe"))
        with self.assertRaisesRegex(gateway_windows.PackageError, "more than one file"):
            self.verify()
        self.evidence["files"] = [dict(self.evidence["files"][0], path="setup.exe")]
        with self.assertRaisesRegex(gateway_windows.PackageError, "evidence covers"):
            self.verify()

    def test_rejects_unsupported_schema(self):
        self.evidence["schema_version"] = 2
        with self.assertRaisesRegex(gateway_windows.PackageError, "schema"):
            gateway_windows.verify_evidence(self.evidence, unsigned=self.unsigned, **BINDING)
        path = Path(self.directory.name) / "evidence.json"
        path.write_text(json.dumps(self.evidence))
        with self.assertRaisesRegex(gateway_windows.PackageError, "schema"):
            gateway_windows.load_evidence(path)


class PackageTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)
        self.unsigned = self.root / "unsigned.exe"
        self.unsigned.write_bytes(make_pe(b"unsigned"))
        self.signed = self.root / "dbgateway.exe"
        self.signed.write_bytes(make_pe(b"signed"))
        self.evidence = evidence(digest(self.unsigned.read_bytes()),
                                 digest(self.signed.read_bytes()))

    def build(self, name="dbgateway-0.1.2-windows-x64.zip", **overrides):
        arguments = dict(
            exe=self.signed,
            unsigned=self.unsigned,
            evidence=self.evidence,
            version="0.1.2",
            commit=COMMIT,
            config=ROOT / "packaging" / "config" / "dbgateway.toml",
            scripts=ROOT / "packaging" / "windows",
            license_path=ROOT / "LICENSE",
            output=self.root / name,
        )
        arguments.update(overrides)
        return gateway_windows.build_package(**arguments)

    def test_archives_the_documented_file_set(self):
        archive = self.build()
        with zipfile.ZipFile(archive) as package:
            self.assertEqual(sorted(package.namelist()), [
                "LICENSE.txt", "PACKAGE.json", "README.txt", "SHA256SUMS",
                "dbgateway.exe", "dbgateway.toml.example",
                "install-service.ps1", "uninstall-service.ps1",
            ])
            manifest = json.loads(package.read("PACKAGE.json"))
            self.assertEqual(manifest["version"], "0.1.2")
            self.assertEqual(manifest["tag"], "v0.1.2")
            self.assertEqual(manifest["source_commit"], COMMIT)
            self.assertEqual(manifest["files"]["dbgateway.exe"],
                             digest(self.signed.read_bytes()))
            self.assertEqual(manifest["signing"]["run_id"], "12345")
            self.assertTrue(manifest["signing"]["timestamped"])
            sums = package.read("SHA256SUMS").decode().splitlines()
            self.assertEqual([line.split("  ")[1] for line in sums],
                             sorted(set(manifest["files"]) | {"PACKAGE.json"}))
            self.assertEqual({line.split("  ")[0] for line in sums},
                             {digest(package.read(name)) for name in package.namelist()
                              if name != "SHA256SUMS"})

    def test_is_reproducible(self):
        first = self.build("first.zip").read_bytes()
        self.signed.touch()
        self.unsigned.touch()
        second = self.build("second.zip").read_bytes()
        self.assertEqual(digest(first), digest(second))

    def test_verifies_its_own_manifest(self):
        archive = self.build()
        manifest = gateway_windows.verify_package(archive, version="0.1.2", commit=COMMIT)
        self.assertEqual(manifest["product"], "DBGateway")

    def test_rejects_a_signed_executable_that_is_not_the_evidenced_one(self):
        self.signed.write_bytes(make_pe(b"other"))
        with self.assertRaisesRegex(gateway_windows.PackageError, "does not match the signing"):
            self.build()

    def test_rejects_evidence_from_this_binding_but_another_commit(self):
        self.evidence["source"]["commit"] = "b" * 40
        with self.assertRaisesRegex(gateway_windows.PackageError, "another commit"):
            self.build()

    def test_rejects_mismatched_explicit_binding(self):
        with self.assertRaisesRegex(gateway_windows.PackageError, "another run"):
            self.build(run_id="1")

    def test_rejects_a_non_pe_executable(self):
        self.signed.write_bytes(b"# not a binary\n")
        self.evidence["files"][0]["signed_sha256"] = digest(self.signed.read_bytes())
        with self.assertRaisesRegex(gateway_windows.PackageError, "not a DOS/PE image"):
            self.build()

    def test_rejects_a_non_semantic_version(self):
        for version in ("0.1", "v0.1.2", "0.1.2-rc1", ""):
            with self.subTest(version=version):
                with self.assertRaises(gateway_windows.PackageError):
                    self.build(version=version)

    def test_verification_detects_an_edited_member(self):
        archive = self.build()
        with zipfile.ZipFile(archive) as package:
            members = {name: package.read(name) for name in package.namelist()}
        members["README.txt"] = b"edited\n"
        with zipfile.ZipFile(archive, "w") as package:
            for name, data in members.items():
                package.writestr(name, data)
        with self.assertRaises(gateway_windows.PackageError):
            gateway_windows.verify_package(archive, version="0.1.2", commit=COMMIT)


class RehearsalTests(unittest.TestCase):
    """A rehearsal package exists to compile the installer, never to ship."""

    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)
        self.exe = self.root / gateway_windows.EXECUTABLE
        self.exe.write_bytes(make_pe())

    def build(self, version="0.1.2"):
        output = self.root / "dbgateway-0.1.2-windows-x64.zip"
        return gateway_windows.build_rehearsal_package(
            exe=self.exe,
            version=version,
            commit=COMMIT,
            config=ROOT / "packaging" / "config" / "dbgateway.toml",
            scripts=ROOT / "packaging" / "windows",
            license_path=ROOT / "LICENSE",
            output=output,
        )

    def test_marks_the_archive_as_unsigned(self):
        with zipfile.ZipFile(self.build()) as package:
            manifest = json.loads(package.read("PACKAGE.json"))
            names = set(package.namelist())
        self.assertIsNone(manifest["signing"])
        self.assertEqual(manifest["verification"], "unsigned-rehearsal")
        self.assertEqual(manifest["source_commit"], COMMIT)
        self.assertIn("install-service.ps1", names)
        self.assertIn("SHA256SUMS", names)

    def test_verification_refuses_a_rehearsal(self):
        with self.assertRaisesRegex(gateway_windows.PackageError, "no signing record"):
            gateway_windows.verify_package(self.build(), version="0.1.2", commit=COMMIT)

    def test_rejects_a_non_pe_executable(self):
        self.exe.write_bytes(b"not a pe image")
        with self.assertRaises(gateway_windows.PackageError):
            self.build()


if __name__ == "__main__":
    unittest.main()


class ConsoleEncodingTests(unittest.TestCase):
    """The signer's subject is Japanese; a Windows console is not UTF-8.

    Run 50918028265 verified the evidence and then died printing the subject, so
    the run looked like a verification failure and nothing was published.
    """

    SUBJECT = "CN=\u682a\u5f0f\u4f1a\u793e\u30d5\u30a9\u30fc\u30c7\u30a3\u30fc\u30fb\u30b8\u30e3\u30d1\u30f3"

    def legacy_stream(self):
        raw = io.BytesIO()
        return io.TextIOWrapper(raw, encoding="cp1252"), raw

    def test_a_legacy_stream_cannot_print_the_subject_on_its_own(self):
        stream, _ = self.legacy_stream()
        with self.assertRaises(UnicodeEncodeError):
            print(self.SUBJECT, file=stream)
            stream.flush()

    def test_the_subject_survives_after_the_fix(self):
        stream, raw = self.legacy_stream()
        self.assertTrue(gateway_windows.use_utf8(stream))
        stream.write(self.SUBJECT + "\n")
        stream.flush()
        self.assertIn("\u682a\u5f0f", raw.getvalue().decode("utf-8"))

    def test_a_stream_without_reconfigure_is_left_alone(self):
        self.assertFalse(gateway_windows.use_utf8(io.StringIO()))

    def test_verify_evidence_finishes_on_a_legacy_console(self):
        # The exact CI shape: evidence whose subject is Japanese, printed to cp1252.
        recorded = json.loads((DATA / "signer-evidence.json").read_text(encoding="utf-8"))
        source = recorded["source"]
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        unsigned = Path(directory.name) / "dbgateway.exe"
        unsigned.write_bytes(make_pe(b"unsigned"))
        recorded["files"][0]["path"] = "dbgateway.exe"
        recorded["files"][0]["original_sha256"] = digest(unsigned.read_bytes())
        evidence = Path(directory.name) / "evidence.json"
        evidence.write_text(json.dumps(recorded), encoding="utf-8")
        stream, raw = self.legacy_stream()
        original = sys.stdout
        sys.stdout = stream
        try:
            code = gateway_windows.main([
                "verify-evidence", "--evidence", str(evidence),
                "--unsigned", str(unsigned),
                "--repository", source["repository"],
                "--run-id", source["run_id"],
                "--run-attempt", source["run_attempt"],
                "--commit", source["commit"],
                "--workflow-ref", source["workflow_ref"],
            ])
        finally:
            stream.flush()
            sys.stdout = original
        self.assertEqual(0, code)
        # The reason this test exists: the subject reached the stream intact.
        self.assertIn("\u682a\u5f0f", raw.getvalue().decode("utf-8"))


class InstallerScriptTests(unittest.TestCase):
    """The configuration install-service.ps1 writes on a customer's machine.

    That file, not the example in the repository, is what the service reads, so
    it is the one that has to validate; a wrong key there means a service that
    installs and then refuses to start.
    """

    def generated(self):
        script = (ROOT / "packaging/windows/install-service.ps1").read_text(encoding="utf-8")
        match = re.search(r'@"\n(.*?)\n"@', script, re.DOTALL)
        self.assertIsNotNone(match, "install-service.ps1 no longer writes a here-string")
        text = match.group(1)
        # The PowerShell variables the script interpolates at run time.
        text = text.replace("$escapedDirectory", "C:\\\\ProgramData\\\\DBGateway")
        return re.sub(r"\$hash\b", "ab" * 32, text)

    def test_it_writes_every_section_the_gateway_requires(self):
        text = self.generated()
        for section in ("[server]", "[auth]", "[log]"):
            self.assertIn(section, text)
        self.assertIn('mode = "token"', text)

    def test_the_token_is_written_as_a_hash(self):
        text = self.generated()
        match = re.search(r'token_sha256 = \["([0-9a-f]+)"\]', text)
        self.assertIsNotNone(match, "the token hash is missing")
        self.assertEqual(len(match.group(1)), 64)

    def test_the_log_is_written_beside_the_configuration(self):
        # $Path is the configuration file. Escaping it directly once produced
        # file = "...\\dbgateway.toml\\dbgateway.log", a directory that cannot
        # exist, so the service installed and then exited with status 1.
        script = (ROOT / "packaging/windows/install-service.ps1").read_text(encoding="utf-8")
        match = re.search(r"^\s*\$escapedDirectory = (.+)$", script, re.MULTILINE)
        self.assertIsNotNone(match, "install-service.ps1 no longer escapes a directory")
        self.assertIn("Split-Path -Parent $Path", match.group(1))
        log_lines = [line for line in self.generated().splitlines() if line.startswith("file =")]
        self.assertEqual(len(log_lines), 1, "the template no longer sets log.file")
        self.assertTrue(log_lines[0].endswith("dbgateway.log\""), log_lines[0])
        self.assertNotIn(".toml", log_lines[0])

    def test_the_log_rotates(self):
        # Without this the service fills the disk of a machine nobody watches.
        text = self.generated()
        match = re.search(r"^max_bytes = (\d+)$", text, re.MULTILINE)
        self.assertIsNotNone(match, "the generated configuration does not bound the log")
        self.assertGreater(int(match.group(1)), 0)

    def test_the_token_comes_from_a_cryptographic_generator(self):
        # Windows PowerShell 5.1 cannot bind an Object[] to ToBase64String, so
        # the pipeline form of this failed on the machine the installer targets
        # and the service was never registered. Get-Random was wrong anyway.
        source = (ROOT / "packaging/windows/install-service.ps1").read_text(encoding="utf-8")
        code = "\n".join(line for line in source.splitlines()
                         if not line.strip().startswith("#"))
        self.assertIn("RandomNumberGenerator", code)
        self.assertNotIn("Get-Random", code)
        self.assertIn("[Convert]::ToBase64String($bytes)", code)

    def test_the_installer_retries_the_service_script(self):
        # 0.1.8 showed that a silent install can fail on the very first cmdlet
        # of a Windows PowerShell 5.1 session and succeed on the next attempt.
        setup = (ROOT / "packaging/windows/dbgateway.iss").read_text(encoding="utf-8")
        self.assertIn("for Attempt := 1 to 2 do", setup)
        self.assertIn("Installed := True", setup)

    def test_the_inherited_module_path_is_dropped_before_errors_are_fatal(self):
        # PowerShell 7's PSModulePath makes Windows PowerShell 5.1 reject its
        # first cmdlet; the probe has to run before $ErrorActionPreference
        # turns that rejection into a failed installation.
        script = (ROOT / "packaging/windows/install-service.ps1").read_text(encoding="utf-8")
        self.assertIn("$env:PSModulePath = ''", script)
        self.assertLess(script.index("$env:PSModulePath = ''"),
                        script.index("$ErrorActionPreference = 'Stop'"))

    def test_the_installer_checks_the_service_script_exit_code(self):
        # [Run] ignores that exit code: the setup would report success and leave
        # the machine without a service, which is what 0.1.4 shipped.
        script = (ROOT / "packaging/windows/dbgateway.iss").read_text(encoding="utf-8")
        run_section = script.split("[Run]", 1)[1].split("[UninstallRun]", 1)[0]
        self.assertNotIn("install-service.ps1", run_section)
        code_section = script.split("[Code]", 1)[1]
        self.assertIn("CurStepChanged", code_section)
        self.assertIn("IsTaskSelected('service')", code_section)
        self.assertIn("ResultCode <> 0", code_section)

    def test_the_generated_file_parses(self):
        try:
            import tomllib
        except ModuleNotFoundError:  # Python 3.10 and older: keys are checked above
            self.skipTest("tomllib needs Python 3.11")
        config = tomllib.loads(self.generated())
        self.assertEqual(config["auth"]["mode"], "token")
        self.assertTrue(config["log"]["file"].lower().endswith("dbgateway.log"))
        self.assertGreater(config["log"]["max_bytes"], 0)


class RuntimeTests(unittest.TestCase):
    """The package runs on a stock Windows install, without a redistributable."""

    def test_static_crt_binary_is_accepted(self):
        with tempfile.TemporaryDirectory() as tmp:
            exe = Path(tmp) / "dbgateway.exe"
            exe.write_bytes(make_import_pe("KERNEL32.dll", "WS2_32.dll"))
            self.assertEqual(["KERNEL32.dll", "WS2_32.dll"],
                             gateway_windows.require_portable_runtime(exe))

    def test_dynamic_runtimes_are_refused(self):
        for dll in ("VCRUNTIME140.dll", "MSVCP140.dll", "ucrtbase.dll",
                    "api-ms-win-crt-runtime-l1-1-0.dll"):
            with self.subTest(dll=dll), tempfile.TemporaryDirectory() as tmp:
                exe = Path(tmp) / "dbgateway.exe"
                exe.write_bytes(make_import_pe("KERNEL32.dll", dll))
                with self.assertRaises(gateway_windows.PackageError) as raised:
                    gateway_windows.require_portable_runtime(exe)
                self.assertIn(dll, str(raised.exception))

    def test_binary_without_imports_is_accepted(self):
        with tempfile.TemporaryDirectory() as tmp:
            exe = Path(tmp) / "dbgateway.exe"
            exe.write_bytes(make_import_pe())
            self.assertEqual([], gateway_windows.require_portable_runtime(exe))

    def test_a_file_that_is_not_a_pe_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            exe = Path(tmp) / "dbgateway.exe"
            exe.write_bytes(b"not an executable")
            with self.assertRaises(gateway_windows.PackageError):
                gateway_windows.pe_imports(exe)

    def test_the_command_reports_the_imports(self):
        with tempfile.TemporaryDirectory() as tmp:
            exe = Path(tmp) / "dbgateway.exe"
            exe.write_bytes(make_import_pe("KERNEL32.dll"))
            self.assertEqual(0, gateway_windows.main(["imports", "--exe", str(exe)]))
            exe.write_bytes(make_import_pe("VCRUNTIME140.dll"))
            self.assertEqual(1, gateway_windows.main(["imports", "--exe", str(exe)]))
