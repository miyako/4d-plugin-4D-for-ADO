"""What the central signer requires of a caller, checked before the owner runs it.

The signer refuses an artifact whose name, contents or pinning it does not
expect, and every one of those refusals arrives only on a live dispatch -- after
the credential exists and an owner has waited for a runner. These checks read the
two Windows workflows as text and report the mistakes that would otherwise be
discovered there.

Deliberately text-based: no YAML parser is available offline, and every property
below is visible as a line.
"""

import re
from pathlib import Path
import unittest


ROOT = Path(__file__).resolve().parents[2]
WORKFLOWS = ROOT / ".github" / "workflows"
SIGNER = "miyako/4d-windows-signing/.github/workflows/sign-windows.yml"
UNSIGNED_ARTIFACT = "windows-unsigned-${{ github.run_id }}-${{ github.run_attempt }}"

# workflow file -> (policy-approved file name, repository variable naming the pin)
CALLERS = {
    "gateway-windows.yml": ("dbgateway.exe", "GATEWAY_SIGNING_WORKFLOW_SHA"),
    "gateway-windows-setup.yml": (
        "DBGateway-setup.exe",
        "GATEWAY_SETUP_SIGNING_WORKFLOW_SHA",
    ),
}


def steps(text):
    """Each `- uses:`/`- name:` block of a workflow as a list of lines."""
    blocks, current = [], None
    for line in text.splitlines():
        if re.match(r"^\s{6}- ", line):
            if current is not None:
                blocks.append(current)
            current = [line]
        elif current is not None:
            current.append(line)
    if current is not None:
        blocks.append(current)
    return blocks


def upload_steps(text):
    return [b for b in steps(text) if any("actions/upload-artifact@" in l for l in b)]


def field(block, key):
    for line in block:
        match = re.match(r"^\s+" + key + r":\s*(\S.*?)\s*$", line)
        if match:
            return match.group(1)
    return None


def triggers(text):
    """The keys under `on:` at their own indentation."""
    lines = text.splitlines()
    try:
        start = next(i for i, line in enumerate(lines) if line.strip() == "on:")
    except StopIteration:
        return []
    found = []
    for line in lines[start + 1:]:
        if line and not line.startswith(" "):
            break
        if re.match(r"^  [a-z_]+:", line):
            found.append(line.strip().split(":")[0])
    return found


def evidence_names(text):
    """Every `--name` of a `verify-evidence` call, which must match the policy.

    `--name` also names the service in the install steps; only the evidence
    check is about the file the signer signed.
    """
    names = []
    for block in steps(text):
        if not any("verify-evidence" in line for line in block):
            continue
        joined = " ".join(line.strip() for line in block)
        names.extend(re.findall(r"--name\s+(\S+)", joined))
    return names


def problems(text, approved, variable):
    """Everything that would make the signer refuse this caller."""
    found = []

    # The signer requires event workflow_dispatch and ref refs/heads/main, so any
    # other trigger could only ever fail.
    if triggers(text) != ["workflow_dispatch"]:
        found.append("triggers other than workflow_dispatch cannot pass the signer gate")

    # A branch here would be whatever main holds later, not the revision the
    # credential is bound to.
    pins = re.findall(re.escape(SIGNER) + r"@(\S+)", text)
    if len(pins) != 1:
        found.append(f"expected one call to the signer, found {len(pins)}")
    else:
        pin = pins[0]
        if not re.fullmatch(r"[0-9a-f]{40}", pin):
            found.append(f"the signer is not pinned to a full commit: {pin}")
        elif f"set {variable}={pin}" not in text:
            found.append(
                f"the activation error does not tell the owner to set {variable}={pin}"
            )

    if not re.search(r"id-token:\s*write", text):
        found.append("the signing job cannot request an OIDC token")

    unsigned = [b for b in upload_steps(text) if field(b, "name") == UNSIGNED_ARTIFACT]
    if len(unsigned) != 1:
        found.append(
            f"expected one upload of {UNSIGNED_ARTIFACT}, found {len(unsigned)}"
        )
    else:
        path = field(unsigned[0], "path")
        if path != f"unsigned/{approved}":
            found.append(
                f"the unsigned artifact must hold exactly unsigned/{approved}, not {path}"
            )

    # The signer refuses a file policy does not list, and refuses an artifact
    # holding anything else, so both names have to agree with the policy.
    if f"unsigned/{approved}" not in text:
        found.append(f"the workflow never stages unsigned/{approved}")
    for name in evidence_names(text):
        if name != approved:
            found.append(f"verification names {name}, but the policy approves {approved}")

    return found


class SigningCallerTests(unittest.TestCase):
    def test_the_windows_callers_meet_the_signer_requirements(self):
        for name, (approved, variable) in CALLERS.items():
            with self.subTest(workflow=name):
                text = (WORKFLOWS / name).read_text(encoding="utf-8")
                self.assertEqual(problems(text, approved, variable), [])

    def test_a_renamed_staged_file_is_caught(self):
        # The check can only be trusted if it fails on the mistake it exists for.
        text = (WORKFLOWS / "gateway-windows.yml").read_text(encoding="utf-8")
        broken = text.replace("unsigned/dbgateway.exe", "unsigned/gateway.exe")
        found = problems(broken, "dbgateway.exe", "GATEWAY_SIGNING_WORKFLOW_SHA")
        self.assertTrue(any("dbgateway.exe" in message for message in found), found)

    def test_a_branch_pin_is_caught(self):
        text = (WORKFLOWS / "gateway-windows.yml").read_text(encoding="utf-8")
        pin = re.search(re.escape(SIGNER) + r"@(\S+)", text).group(1)
        broken = text.replace(pin, "refs/heads/main")
        found = problems(broken, "dbgateway.exe", "GATEWAY_SIGNING_WORKFLOW_SHA")
        self.assertTrue(any("full commit" in message for message in found), found)

    def test_a_drifted_activation_value_is_caught(self):
        text = (WORKFLOWS / "gateway-windows.yml").read_text(encoding="utf-8")
        broken = text.replace("GATEWAY_SIGNING_WORKFLOW_SHA=3475", "GATEWAY_SIGNING_WORKFLOW_SHA=1111")
        found = problems(broken, "dbgateway.exe", "GATEWAY_SIGNING_WORKFLOW_SHA")
        self.assertTrue(any("tell the owner" in message for message in found), found)

    def test_a_pull_request_trigger_is_caught(self):
        text = (WORKFLOWS / "gateway-windows.yml").read_text(encoding="utf-8")
        broken = text.replace("on:\n  workflow_dispatch:", "on:\n  pull_request:\n  workflow_dispatch:")
        found = problems(broken, "dbgateway.exe", "GATEWAY_SIGNING_WORKFLOW_SHA")
        self.assertTrue(any("workflow_dispatch" in message for message in found), found)


if __name__ == "__main__":
    unittest.main()
