# Emerald Core

**A free, open-source Mac cleaner for people who build software.** Emerald Core finds what is
taking your disk — caches, build folders, old AI coding sessions, duplicates, large files — explains
each item, and removes only what you pick. It runs sandboxed, and a Rust engine does the scanning.

> **Beta (v0.1.0).** It works on our Macs, but expect rough edges. Please report what you find.

[한국어 README](README.ko.md)

## What makes it different

- **AI Workspace cleanup.** Claude Code, Codex, Cursor, VS Code and Windsurf keep every session on
  disk. Emerald Core lists them by tool, project and session, shows which projects no longer exist
  or have not been used for months, and moves the ones you pick to the Trash. Sessions used in the
  last hour and workspaces of an editor that is running can't be picked, and login or settings files
  are never touched.
- **Project Security check.** Point it at a project folder and it looks for leaked secrets (with
  Gitleaks' rules), risky code patterns, and dependencies with known vulnerabilities. Values it finds
  are masked. The vulnerability lookup asks you first (see [Privacy](#privacy)).
- **A Rust scanning engine.** Scanning, safety checks and every deletion run in Rust behind a typed
  boundary; the SwiftUI app only shows results and asks for your decisions.

Emerald Core is built on **[Purge](https://github.com/jithin-sabu/purge-app) by Jithin Sabu (MIT)**
and adds developer-focused tools on top of it. Thank you, Jithin. The full list of reused code and
third-party licenses is in
[ThirdPartyNotices.txt](emerald-gui/EmeraldCore/Resources/ThirdPartyNotices.txt).

## Screenshots

| Light | Dark |
| --- | --- |
| ![Overview](docs/screenshots/overview-light.png) | ![Overview, dark](docs/screenshots/overview-dark.png) |
| ![Developer Junk](docs/screenshots/devjunk-light.png) | ![AI Workspace, dark](docs/screenshots/aiworkspace-dark.png) |
| ![Duplicates](docs/screenshots/duplicates-light.png) | ![Project Security, dark](docs/screenshots/projectsecurity-dark.png) |

The screenshots use made-up demo data.

## What it can do

- **Overview** — disk usage at a glance, each byte counted once, and one button that cleans only the
  items marked *Safe to clean*.
- **Cleanup** — System Junk (caches and logs, also grouped by app), Developer Junk (Xcode, package
  manager caches and project build folders), AI Workspace, Broken Preferences.
- **Review** — Large & Old Files, Duplicates, Similar Images, Downloads, Applications (with the files
  an app leaves behind).
- **Protection** — on-demand Malware Removal for folders you choose (YARA-X rules, quarantine you can
  undo) and Project Security.
- **Tools** — Storage (where the space goes, folder by folder) and Performance.

## How it keeps your files safe

- **Nothing is selected for you.** Every list starts with zero items chosen.
- **You see the whole plan first.** The confirmation lists what goes where, and Return never confirms
  a cleanup.
- **Personal files go to the Trash.** Only items that rebuild themselves — caches, logs, developer
  build products — are deleted at once, and the confirmation says which mode applies.
- **Checked again right before acting.** The engine re-checks each item's identity and location just
  before it moves it; anything that changed since the scan is skipped.
- **A record of every cleanup.** Cleanup History shows what was removed, where it went and how much
  space it freed.

## Privacy

- No accounts, tracking or analytics.
- The network is used for two things only, each when you ask:
  - **Check for Updates** asks GitHub for the latest release when you click it (app menu, About
    window or Settings › About). It sends the app's name and version and nothing about you or your
    Mac. There is no automatic or background check.
  - Project Security's vulnerability lookup on [OSV.dev](https://osv.dev), after you agree. It sends
    each dependency's ecosystem, name and version (and an advisory ID when you open its details) —
    never file paths, project names or file contents.
- Everything else stays on your Mac.

## Install

**With Homebrew**

```sh
brew install --cask AbletonPilot/tap/emerald-core
```

**By hand**

1. Download `EmeraldCore-0.1.0.dmg` from [Releases](https://github.com/AbletonPilot/emerald-core/releases).
   To check the download, put `EmeraldCore-0.1.0.dmg.sha256` beside it and run
   `shasum -a 256 -c EmeraldCore-0.1.0.dmg.sha256`.
2. Open the DMG and drag **Emerald Core** to **Applications**.

Requires **macOS 14 Sonoma or later**, on Apple silicon or Intel.

### First launch: Open Anyway

Emerald Core is free and is not notarized by Apple, so macOS stops its first launch and says it
could not verify the app. Open it once like this:

1. Open **Emerald Core** from Applications. When macOS stops it, click **Done**. Move to Trash is the
   highlighted button, so don't press Return.
2. Open **System Settings › Privacy & Security** and scroll down to **Security**. Next to the line
   about Emerald Core, click **Open Anyway**. The button is there for about an hour after step 1.
3. Enter your login password, then click **Open** when macOS asks once more.

On macOS 14 Sonoma you can instead Control-click the app in Applications, choose **Open**, then
click **Open**. macOS may ask again after an update; the steps are the same.

### Updating

- In the app: **Emerald Core › Check for Updates…** (also in the About window and Settings › About)
  compares your version with the latest release and opens the Releases page when there is a newer one.
- With Homebrew: `brew upgrade --cask emerald-core`.
- By hand: download the new DMG and replace the app in Applications.

Your settings, saved folders and cleanup history stay. Every release is signed with the same
certificate, so macOS keeps the folder permissions you gave the app.

**Why it asks for folders on first launch:** Emerald Core runs in the macOS App Sandbox, so it can
only see folders you choose. It asks once for your home folder (or the folders you want scanned) and
remembers that choice. It doesn't need Full Disk Access.

## Build from source

You need macOS 14 or later, **Xcode 26** (tested with 26.5), **Rust** through
[rustup](https://rustup.rs) (the pinned stable toolchain from `rust-toolchain.toml` installs itself)
and **[SwiftFormat 0.64.8](https://github.com/nicklockwood/SwiftFormat/releases/tag/0.64.8)**, which
formats the generated Swift bindings: put that version first on `PATH` or set `SWIFTFORMAT` to it.

```sh
git clone https://github.com/AbletonPilot/emerald-core.git
cd emerald-core

# Rust engine and its Swift bindings (Apple silicon, debug)
emerald-gui/Scripts/build_rust.sh --debug --arm64 --app-store

# The app
xcodebuild -project emerald-gui/EmeraldCore.xcodeproj -scheme EmeraldCore \
  -configuration Debug -destination 'platform=macOS,arch=arm64' build
```

On an Intel Mac use `--x86_64` and `arch=x86_64`. A Debug build also shows tools that are still in
development.

Tests:

```sh
cargo test --lib --no-default-features --features app-store --locked   # engine, as shipped
cargo test --workspace --locked                                         # engine, all features
xcodebuild test -project emerald-gui/EmeraldCore.xcodeproj -scheme EmeraldCore \
  -destination 'platform=macOS,arch=arm64'                              # Swift unit tests
```

The release build (universal, Hardened Runtime) is what `scripts/release.sh` makes: a DMG and its
SHA-256, signed with the project's own self-signed certificate (not notarized). To make a build of
your own, create a self-signed code signing certificate in Keychain Access and set `SIGNING_IDENTITY`
and `SIGNING_CERT_SHA1`. See [CONTRIBUTING.md](CONTRIBUTING.md) for the project layout and the rules
every change follows.

## Reporting problems

Open an issue with the [bug report form](https://github.com/AbletonPilot/emerald-core/issues/new/choose).
Please remove your user name and personal folder names from paths and screenshots. Security issues:
see [SECURITY.md](SECURITY.md).

## License

[MIT](LICENSE) © 2026 Blueberry Bee. Third-party code and data keep their own licenses, listed in
[ThirdPartyNotices.txt](emerald-gui/EmeraldCore/Resources/ThirdPartyNotices.txt).

This software is provided "as is", without warranty of any kind. It deletes files you select; keep
backups of anything you can't afford to lose.
