# Activating Windows signing for the gateway package and installer

**Prepared configuration only: no Azure change and no successful signature is
implied.** The authorised application owner must confirm the credential below is
live before anyone dispatches a gateway workflow with `sign = true`. The `sign =
false` rehearsals, pull requests and every other workflow run neither request an
OIDC token nor call the central signer.

## Why this repository needs its own credential

The gateway is a second Windows executable next to `DBGateway.4DX`, and the
managed release workflow signs exactly one product file. The gateway executable
and the setup that embeds it are therefore signed by two consumer-owned callers,
each with its own exact file set in the central policy:

| Caller | File set the signer signs |
|---|---|
| `.github/workflows/release.yml@refs/heads/main` (managed) | `DBGateway.4DX` |
| `.github/workflows/windows-signing-canary.yml@refs/heads/main` | `DBGateway.4DX` |
| `.github/workflows/gateway-windows.yml@refs/heads/main` | `dbgateway.exe` |
| `.github/workflows/gateway-windows-setup.yml@refs/heads/main` | `DBGateway-setup.exe` |

Both gateway callers pin the signer at
`3475605632b06b03289b1aca3bc07bde658a7c8b`. That revision is the one that
understands `caller_file_sets`; the owner-scoped flexible credential is bound to
the older `64b109de5473650452815bffe045dc2006abfaf4`, which predates them. The
central repository's own tooling records the same split: `scripts/enroll.py`
pins the owner-scoped revision, while `miyako/4d-pdf-printer` solves the same
problem for its offline setup with one repository-specific credential pinned to
`3475605632…`.

One credential admits both gateway callers: the expression constrains the
repository, its immutable ID, the owner and the central workflow revision, and
neither `sub` nor `job_workflow_ref` names the caller. The central policy is what
separates the two callers, by exact workflow ref and file set.

## Exact additive delta

Add **one repository-specific flexible federated identity credential** to the
existing `4d-windows-signing-github` application. Its public client ID is
`baeb21d6-c3d2-4f82-a2bc-7bb81e5ce6f4`; the tenant ID is
`6ca416f0-3212-4a05-90a8-6e37f458bd72`. `gateway-fic.json` in this directory is
the complete new credential body:

```text
claims['sub'] eq 'repo:miyako@1725068/4d-plugin-4D-for-ADO@1484321869:ref:refs/heads/main' and claims['repository_id'] eq '1484321869' and claims['repository_owner_id'] eq '1725068' and claims['job_workflow_ref'] eq 'miyako/4d-windows-signing/.github/workflows/sign-windows.yml@3475605632b06b03289b1aca3bc07bde658a7c8b'
```

Issuer: `https://token.actions.githubusercontent.com`.
Audience: `api://AzureADTokenExchange`. Expression language version: `1`.
No subject wildcard or owner-wide admission is added, and the owner-scoped
credential is left exactly as it is.

## Owner procedure

These are manual owner commands, not commands run by CI or by this change. Use an
interactive Azure login in the tenant above with permission to manage this
application's credentials. Permission or capacity errors require the owner; do
not grant roles, delete credentials or broaden another credential as a
workaround.

1. In the existing app registration, verify the client ID and copy its **Object
   ID** (not the client ID and not the enterprise application's service-principal
   object ID). Inventory the existing credentials and keep the result outside the
   worktree.

   ```powershell
   $applicationObjectId = '<existing app registration Object ID>'
   $uri = "https://graph.microsoft.com/beta/applications/$applicationObjectId/federatedIdentityCredentials"
   $beforePath = Join-Path $env:USERPROFILE "ado-gateway-fic-before-$(Get-Date -Format yyyyMMdd-HHmmss).json"
   az rest --method GET --url $uri --output json > $beforePath
   if ($LASTEXITCODE -ne 0) { throw 'Could not inventory credentials. Stop.' }
   ```

2. Review that inventory against `docs/signing/gateway-fic.json`. If an identical
   credential already exists, verify it instead of creating a duplicate. Stop on a
   conflicting name, an unexpected configuration, pagination not yet inspected, or
   the credential capacity limit. Obtain explicit approval for this exact additive
   change before continuing.

3. Create **only** the reviewed credential with the Graph beta endpoint that
   application flexible credentials require; do not use `az ad app
   federated-credential`.

   ```powershell
   $body = (Resolve-Path -LiteralPath '.\docs\signing\gateway-fic.json').Path
   az rest --method POST --url $uri --headers 'Content-Type=application/json' --body "@$body"
   if ($LASTEXITCODE -ne 0) { throw 'Credential creation failed. Stop; do not retry blindly.' }
   az rest --method GET --url $uri --output json
   if ($LASTEXITCODE -ne 0) { throw 'Credential read-back failed. Stop.' }
   ```

4. Read back the issuer, audience, complete expression and language version;
   compare every original credential with the saved inventory and confirm that
   none changed. Save the new credential ID and the read-back evidence. The owner
   must report that this exact credential is live: creation and read-back are not
   proof of a successful token exchange.

5. **Only after that confirmation**, record the approved pin. Both workflows
   refuse to sign anything until these two variables exist:

   ```powershell
   gh variable set GATEWAY_SIGNING_WORKFLOW_SHA --repo miyako/4d-plugin-4D-for-ADO `
       --body 3475605632b06b03289b1aca3bc07bde658a7c8b
   gh variable set GATEWAY_SETUP_SIGNING_WORKFLOW_SHA --repo miyako/4d-plugin-4D-for-ADO `
       --body 3475605632b06b03289b1aca3bc07bde658a7c8b
   ```

6. Confirm the central policy admits both callers. The signer reads
   `policy/signing-policy.json` from its own default branch on every run, so the
   entry — not the caller pin — decides admission. Without it the run fails in
   preflight with `Repository is not explicitly allowlisted`, before any Azure
   call.

## Dispatch order

1. `Windows gateway package` with `sign = true`: builds `dbgateway.exe`, has it
   signed, verifies the evidence and the Authenticode chain, runs the service
   commands against the signed binary, and publishes
   `dbgateway-0.1.2-windows-x64.zip`.
2. `Windows gateway installer` with `sign = true`: fetches that published ZIP,
   verifies it against this commit, builds the setup, runs a silent install with
   the service task, and publishes
   `DBGateway-0.1.2-windows-x64-setup.exe` with its `.sha256`.

The second workflow refuses to start until the first has published, and neither
replaces an asset that already exists — bump `VERSION` instead.

## Rolling back

Delete the credential created in step 3 and unset both variables. Published
assets stay signed and verifiable; nothing else changes. To change the signer
revision later, add a second credential for the new SHA, repin the callers, and
only then remove the old credential.
