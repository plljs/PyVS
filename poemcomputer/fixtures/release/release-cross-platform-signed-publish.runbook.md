# Release Cross-Platform Signed Publish Runbook

Scenario: `release_cross_platform_signed_publish`

This package is an external execution contract. It does not claim that a
three-platform release has happened. It tells the external runner exactly how
to produce evidence that the strict verifier will accept, or how to leave a
blocked report that the migration audit can reject safely.

A single platform report does not prove cross-platform release readiness, and a
single-platform report cannot be reused as final
`release_cross_platform_signed_publish` evidence.

## Required Assets

- Platform report template: `fixtures/release/release-platform-report.template.json`
- Platform report contract: `fixtures/release/release-platform-runner-contract.json`
- Final gate env wiring: `fixtures/release/release-signed-publish-final-gate.env.ps1`
- Final gate preflight: `fixtures/release/release-signed-publish-final-gate.preflight.ps1`
- Final evidence template: `fixtures/release/release-cross-platform-signed-publish.template.json`

## Per-Platform Runner

Run this once on each real release platform:

```powershell
cargo run -p xtask -- release-platform-report-from-env <platform-report.json>
```

Required env for each platform:

- `POEM_RELEASE_PLATFORM_TARGET`: one of `windows`, `macos`, `linux`
- `POEM_RELEASE_PLATFORM_ARTIFACT_PATH`: real signed artifact path
- `POEM_RELEASE_PLATFORM_SIGNATURE`: real signature digest, bundle, or notary ticket
- `POEM_RELEASE_PLATFORM_SIGNATURE_VERIFIER`: real verifier command name or command summary
- `POEM_RELEASE_PLATFORM_MANIFEST_SHA256`: 64-character platform manifest SHA256
- `POEM_RELEASE_PLATFORM_DOWNLOAD_URL`: post-publish download URL or install source
- `POEM_RELEASE_PLATFORM_INSTALL_SMOKE`: install smoke command summary
- `POEM_RELEASE_PLATFORM_SIGNATURE_VERIFY_COMMAND`: command that verifies the real signature
- `POEM_RELEASE_PLATFORM_MANIFEST_VERIFY_COMMAND`: command that verifies manifest integrity
- `POEM_RELEASE_PLATFORM_CHECKSUM_VERIFY_COMMAND`: command that verifies artifact checksum
- `POEM_RELEASE_PLATFORM_UPLOAD_VERIFY_COMMAND`: command that verifies upload completion
- `POEM_RELEASE_PLATFORM_PUBLISH_VERIFY_COMMAND`: command that verifies published availability
- `POEM_RELEASE_PLATFORM_INSTALL_SMOKE_COMMAND`: command that downloads/installs and smokes the artifact

Expected ok output:

```text
publish_platform_report=ok
report_json=<platform-report.json>
```

Blocked output is intentional when a required env, file, or verifier command is
missing or fails:

```text
publish=blocked
blocked_report=<platform-report.json>
```

## Final Gate

After collecting exactly one strict report per platform, set:

- `POEM_RELEASE_WINDOWS_REPORT_JSON`
- `POEM_RELEASE_MACOS_REPORT_JSON`
- `POEM_RELEASE_LINUX_REPORT_JSON`
- `POEM_RELEASE_RUN_ID`
- `POEM_RELEASE_EVIDENCE_RUNNER`
- `POEM_RELEASE_EVIDENCE_RUNNER_VERSION`
- `POEM_RELEASE_VERSION`
- `POEM_RELEASE_COMMIT_SHA`
- `POEM_RELEASE_ARTIFACT_MANIFEST_SHA256`
- `POEM_RELEASE_ARTIFACT_MANIFEST_PATH`
- `POEM_RELEASE_PUBLISH_CHANNEL`
- `POEM_RELEASE_PUBLISH_DESTINATION`
- `POEM_RELEASE_ROLLBACK_METADATA_VERIFIED=true`
- `POEM_RELEASE_CHANGELOG_VERIFIED=true`

Wire the audit command:

```powershell
. fixtures/release/release-signed-publish-final-gate.env.ps1
```

Preflight must report ok before the external migration audit is run:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File fixtures/release/release-signed-publish-final-gate.preflight.ps1
```

Expected preflight ok output:

```text
release_final_gate_preflight=ok report=target\release-signed-publish-final-gate.preflight.json
```

Expected preflight blocked output:

```text
release_final_gate_preflight=blocked report=target\release-signed-publish-final-gate.preflight.json
```

The preflight mirrors the strict Rust verifier for common contract drift:
platform reports are rejected before aggregation when they use repeated-character
SHA-256 placeholders, local/example download URLs, or a signature verifier that
does not match the target platform (`windows=signtool`, `macos=codesign`,
`linux=gpg`). The final manifest path and publish destination must also be real
external release locations, not `example.invalid`, `localhost`, `127.0.0.1`, or
`file://`.

Then run the final evidence aggregator through the configured env command:

```powershell
& $env:POEM_E2E_RELEASE_CROSS_PLATFORM_SIGNED_PUBLISH
```

Equivalent direct command:

```powershell
cargo run -p xtask -- release-signed-publish-evidence-from-reports <evidence.json>
```

Expected final ok output:

```text
publish=ok
evidence_json=<evidence.json>
```

Verify the final evidence:

```powershell
cargo run -p xtask -- external-migration-verify-evidence release_cross_platform_signed_publish <evidence.json>
```

The final migration JSONL actual output must include the scenario marker, the
generic strict verifier marker, and the release-specific summary:

```text
publish=ok
evidence_json=ok
release_publish_evidence=ok
```

## Proof Schema

The final evidence must contain `scenario=release_cross_platform_signed_publish`,
`marker=publish=ok`, all Windows/macOS/Linux targets, one artifact for each
target, all signing/manifest/checksum/upload/publish/install gates set to
`true`, rollback metadata verified, changelog verified, and non-empty
diagnostics. Template evidence, local build-only artifacts, unsigned artifacts,
or a single-platform report are blocked evidence, not ok evidence. A generic
`evidence_json=ok` line without `release_publish_evidence=ok` is also rejected
by the full migration audit.
