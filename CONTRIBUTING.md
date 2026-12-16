# Contributing to Emerald Core

Thanks for helping. Bug reports, fixes and translations are all welcome. Open an issue before a large
change so we can agree on the approach first.

## Layout

| Path | What lives there |
| --- | --- |
| `src/` | The Rust engine: scanners, safety checks, every file operation, the UniFFI boundary (`src/ffi`) |
| `tests/`, `benches/` | Rust integration tests and benchmarks |
| `emerald-gui/EmeraldCore/` | The SwiftUI app; strings for 7 languages in `Resources/*.lproj` |
| `emerald-gui/EmeraldCoreTests/`, `EmeraldCoreUITests/` | Swift unit tests and UI tests |
| `emerald-gui/Packages/EmeraldRustFFI/`, `bindings/` | Generated Swift bindings (made by `build_rust.sh` and formatted by SwiftFormat 0.64.8; commit them with the Rust change) |
| `verification/` | Feature and scope manifests that tests compare with the code |

## Build and test

See [Build from source](README.md#build-from-source). Before you open a pull request:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --lib --no-default-features --features app-store --locked
cargo test --workspace --locked
emerald-gui/Scripts/build_rust.sh --debug --arm64 --app-store
xcodebuild test -project emerald-gui/EmeraldCore.xcodeproj -scheme EmeraldCore -destination 'platform=macOS,arch=arm64'
```

UI tests (`emerald-gui/Scripts/run_ui_tests.sh quick <derived-data> <result.xcresult>`) need macOS
Automation Mode and a U.S. keyboard layout; build them into derived data outside `~/Documents`.

## Rules every change keeps

These protect people's files. A pull request that weakens one of them will not be merged.

- **Nothing is selected by default**, and nothing is deleted without the user's confirmation.
- **The Rust engine decides.** Swift shows results and passes opaque candidate IDs; the engine
  re-checks scope and identity (without following links) right before any change, and writes the
  record. Never pass a path from a UI label to a file operation.
- **Personal files go to the Trash.** Deleting at once is only for items that rebuild themselves
  (caches, logs, developer build products).
- **Keep the App Sandbox and Hardened Runtime.** No new entitlements, private APIs, privileged helpers
  or automatic deletion.
- **Never count bytes moved to the Trash as freed space.**
- **Tests never touch the real system.** Tests that would use the real Trash, quarantine or folder
  panel skip unless `EMERALD_ALLOW_REAL_TRASH_TESTS=1` or `EMERALD_ALLOW_REAL_PANEL_TESTS=1` is set
  for one deliberate run. Never put those variables in a scheme, script or CI job.
- **Every user-visible string exists in all seven languages** (en, ko, ja, zh-Hans, fr, de, es).

## Xcode project

`emerald-gui/EmeraldCore.xcodeproj` is maintained by hand, and `emerald-gui/project.yml` mirrors it.
Do not regenerate the project with XcodeGen: add new files to `project.pbxproj` directly and keep
`project.yml` in step.

## Commits and pull requests

Keep each pull request to one change with its tests. Describe what changed and how you checked it.
By contributing you agree that your work is released under the [MIT License](LICENSE).
