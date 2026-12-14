# ADR 0002 — Local Release candidate and paid-download V1

- Status: Accepted by the product owner, 2026-10-22. Decision 1 (paid download) superseded on
  2026-12-13: Emerald Core ships free under the MIT License from GitHub, built from the
  LocalRelease profile below and signed with a Developer ID.
- Applies to `emerald-core` Mac App Store V1 only; ADR0001 identity is unchanged.

## Decisions

1. Mac App Store V1 uses **paid download, no IAP or subscription**. Do not add
   fake purchased entitlements, proprietary activation, or a StoreKit product gate.
   App Store Connect price/contracts and distribution receipt behavior belong to
   the later real-distribution gates; this is not evidence of an actual purchase.
2. Separate an explicitly named **LocalRelease** optimized acceptance profile from
   Debug and from final shipping Release. The owner expressly chose this separation
   after the existing shipping rule's clean-account/signing prerequisites were explained.
3. LocalRelease may expose only the curated, evidence-linked routes in
   `verification/app_store_v1_scope.json.local_release_candidate`. It compiles **no
   DEBUG fixtures**, uses the real App Store Rust/UniFFI services, the same Sandbox
   identity/authority/confirmation/receipt contracts, and an explicit ad-hoc signature.
4. Normal Release remains verified-only and fail closed. No blocked/deferred
   capability is promoted. LocalRelease has a compile-time profile and immutable
   Info.plist marker; launch arguments/preferences cannot enable it in Release.
5. The ordinary artifact verifier must reject LocalRelease for shipping. Local
   validation requires its explicit `--local-release-candidate` option and an ad-hoc
   signature. The local scheme's Archive action selects ordinary Release, not LocalRelease.

## Bounded scope

Current update: [bounded optimized crash acceptance](../verification/2026-10-22-check3-release-crash-resolution.md)
repairs both runtime defects without security exceptions and restores the original
**six-area/thirteen-tool local scope**. All shipping states remain blocked/deferred;
existing dependency-audit failures keep #3 OPEN. This does not change the accepted
profile/sales decisions above. The containment history below is retained.

Initial six-area/thirteen-tool proposal was reduced after an actual native crash:
**four areas / ten tools**. Smart Care and Protection are withheld because their
YARA-X/Wasmtime path was killed by macOS Hardened Runtime. This is a real unresolved
Release compatibility blocker, not an accessibility regression or a reason to disable
hardening. Restoring those two routes requires a compatible implementation and new
native evidence. Large & Old Files is additionally withheld after two native
segmented-mode-change AppKit layout crashes; reproduction is confirmed but its exact
cause is not yet established. The Debug six-area/sixteen-tool registrations are unchanged. Broken
Preferences is read-only. Installers/Screenshots are omitted pending their separate
actual Trash/receipt acceptance; actual user Trash is omitted pending U2 support.
Updates are official handoff only, online malware feed is not enabled, Menu Bar is
opt-in/read-only, and all nineteen deferred capabilities remain deferred.

Local Release wiring acceptance, final shipping verification, Apple Distribution,
Archive, real supported devices, TestFlight and App Review are separate claims.
This decision does not authorize new grants, real file mutations, Archive/upload,
or automatic execution of the remaining release checks.
