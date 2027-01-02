# Windows release signing

SignPath is pending approval. [Release](../../.github/workflows/release.yml) keeps its existing entry points and builds the tag on GitHub-hosted Windows runners. The same selection applies to both architectures.

| Actions variable `SIGNPATH_ENABLED` | Result |
| --- | --- |
| Unset or `false` | Use the existing `WINDOWS_SIGN_PFX_BASE64` secret and its `WINDOWS_SIGN_PASSWORD` if configured. Without a PFX, publish unsigned Windows downloads with a SmartScreen warning. No SignPath account, token or request is needed. |
| `true` | Require the approved SignPath configuration below, even if a PFX exists. Fail on missing settings, rejected requests, timeouts, missing files or failed verification. |
| Anything else | Stop before creating a tag. |

Only verified production signatures on **both** architectures qualify for the signed release note. Local signing with test certificates remains possible outside Release. The release workflow has no test policy selector.

## Activation after approval

1. Confirm the [Foundation terms](https://signpath.org/terms), [code signing policy](../../CODE_SIGNING_POLICY.md), team roles and MFA with the maintainers. Confirm that signing the project-specific Inno installer and uninstaller is covered. Update the policy's pending status and attribution only when the service is active.
2. In the approved [SignPath project](https://docs.signpath.io/projects), confirm the repository URL `https://github.com/RafaelGoulartB/Heronite`, the [GitHub.com trusted build system](https://docs.signpath.io/trusted-build-systems/github), origin verification and manual approvals on the **release** policy `release-signing`. Review allowed refs and workflow rules for all three entry points. For merged PRs and manual bumps the run starts before the tag exists. Check the originating run, main commit, generated tag, version and architecture before approving. For a tag push check the tagged commit. Never substitute an upload from a workstation for a verified build.
3. Confirm these [artifact configurations](https://docs.signpath.io/artifact-configuration/syntax) with SignPath. Use the exact slugs and XML below. Each request uses the ZIP wrapper created by `actions/upload-artifact`. A root `pe-file` would describe a different upload format.

   | Slug | Files in the root of the Actions ZIP | Required parameters |
   | --- | --- | --- |
   | [`windows-payload`](signpath/windows-payload.xml) | `heronite-rs.exe`, `heronite-epic-login.exe`, `heronite-ext-host.exe`, `heronite-uninstaller.exe` | `version`, `innoProduct`, `innoVersion` |
   | [`windows-setup`](signpath/windows-setup.xml) | `Heronite-Setup-<arch>.exe` | `arch`, `innoProduct`, `innoVersion` |

   The programs use `Heronite` and the Cargo version `X.Y.Z`. The uninstaller's [include restrictions](https://docs.signpath.io/artifact-configuration/reference#file-metadata-restrictions) override those defaults. For SignPath only, the uninstaller and Setup use `Heronite - Windows application installer and removal utility` and `X.Y.Z+git.<revision>` in their file properties. The revision is the leading portion of the checked-out commit that brings the text to 50 characters. The numeric product version stays `X.Y.Z`.

   These strings fill Inno 6.7.1's 60 and 50 character fields so the [resource writer](https://github.com/jrsoftware/issrc/blob/is-6_7_1/Projects/Src/Compiler.ExeUpdateFunc.pas#L581-L589) leaves no trailing spaces. Both passes require a Git checkout and check raw PE strings against the exact `innoProduct` and `innoVersion` sent as JSON. Confirm the active XML, both resolved restrictions and both signed returns before activation. SignPath's handling of padded fields is unconfirmed.

4. Review the following GitHub Actions settings with the release owner. Keep credentials in Actions secrets. Never paste them into a workflow, log, issue or PR.

   | Kind | Name | Source |
   | --- | --- | --- |
   | Variable | `SIGNPATH_ORGANIZATION_ID` | Organization ID from SignPath |
   | Variable | `SIGNPATH_PROJECT_SLUG` | Project slug from SignPath |
   | Variable | `SIGNPATH_CERTIFICATE_SHA256` | SHA-256 of the approved production leaf certificate in DER form, 64 hex digits without separators. Confirm again on certificate rotation. |
   | Secret | `SIGNPATH_API_TOKEN` | SignPath CI submitter for the approved project and policy |
   | Variable | `SIGNPATH_ENABLED` | Set to `true` last, after approval and verification |

   The [SignPath action](https://github.com/SignPath/github-action-submit-signing-request/blob/v3.3/action.yml) reads job metadata and downloads the artifact using the Windows job's [ephemeral GitHub token](https://docs.github.com/en/actions/concepts/security/github_token) with `actions: read` and `contents: read`. No GitHub PAT is needed. The connector documentation lists the SignPath GitHub App for audit-log evaluation. Resolve any required policy prerequisites with the owner before activation.

## What the approver sees

Each of `x86_64` and `aarch64` makes two sequential requests, four in total. The [local action](../../.github/actions/signpath/action.yml) submits the Actions artifact ID, waits up to one hour per request and extracts the response in a separate directory under `RUNNER_TEMP/signpath`. Only enabled releases invoke this action.

1. [package.ps1](../../scripts/windows/package.ps1) checks the three native PE machine types. With [`SignedUninstaller=yes`](https://jrsoftware.org/inno-setup/documentation/topic_setup_signeduninstaller.htm) and no SignTool, the first ISCC pass stops to request an external signature. Only this expected failure and a single new uninstaller are accepted. Its copy travels as `heronite-uninstaller.exe` with the three programs.
2. The script checks the returned programs' architecture and verifies all four signatures and the release certificate. The second pass restores the uninstaller's generated name in [`SignedUninstallerDir`](https://jrsoftware.org/inno-setup/documentation/topic_setup_signeduninstallerdir.htm). Inno checks it against the original. Both packages use the returned programs without rebuilding. The ZIP renames the launcher to `Heronite/heronite.exe` and puts the helpers under `Heronite/helpers/`.
3. The second request signs the complete Setup executable. Only the returned installer goes to `dist`. [smoke.ps1](../../scripts/windows/smoke.ps1) verifies the installer and extracted programs before running them, then the installed copies and `unins000.exe` before upgrade and uninstall. Signed releases require [valid embedded Authenticode signatures](https://learn.microsoft.com/powershell/module/microsoft.powershell.security/get-authenticodesignature). SignPath also requires the pinned certificate.
4. Publish downloads only the two final Windows artifact names and the Linux artifact. The updater's existing minisign step signs `SHA256SUMS` over the final downloads, including the ZIP. Intermediate signing inputs stay in Actions for one day.

The ARM package requires Windows 11 on ARM. Its three Rust programs are native ARM64. Inno Setup 6.7.1 uses an x86 loader and uninstaller under emulation. Verify both architectures on their native runners, including acceptance of ARM64 PEs by the service.

## Proposed isolated end-to-end test

After review, use a disposable branch in the trusted repository **only if** an approved `test-signing` policy, existing test submission access, public test certificate and origin rules already cover that branch. Otherwise leave the test pending. Keep production settings unchanged.

1. On that branch only, adapt the existing [Windows packages](../../.github/workflows/windows-packages.yml) manual workflow. Require both `workflow_dispatch` and the exact test branch ref. Use its branch checkout, both native runners and the release profile. Run **Windows packages** against that ref. Never dispatch **Release** for testing. A new dispatch workflow present only on a branch would [lack the default-branch trigger](https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows#workflow_dispatch).
2. Reuse the two packaging passes and a branch-only copy of the signing action fixed to `test-signing`. Use the ephemeral read-only GitHub token and existing test submitter access. Keep origin checks and approvals. Omit tagging, writes to main, minisign, publication and downstream jobs. Use short-lived artifacts labeled `test-only`.
3. Confirm the production verifier rejects the test return. In the isolated copy only, verify every test signature against the approved public test chain and test leaf fingerprint, including when Windows does not trust that chain. For example, use [osslsigncode verify](https://github.com/mtrojnar/osslsigncode) with `-CAfile` and `-require-leaf-hash` scoped to the test. Never accept an untrusted status alone or add the test root to the system trust store.
4. Check both request IDs per architecture and match the returned files to the ZIP, installed programs and uninstaller. Run the install, update and uninstall checks. Withhold one returned helper and confirm packaging fails. Leave all branch-only test changes out of the release PR.
