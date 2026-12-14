# Security policy

## Reporting a vulnerability

Please report security problems privately through GitHub:
**[Report a vulnerability](https://github.com/AbletonPilot/emerald-core/security/advisories/new)**
(the *Security* tab of this repository). Do not open a public issue for them.

Helpful details: the app version (shown in *About Emerald Core*), your macOS version and Mac type, the
steps to reproduce, and what an attacker could do. Remove your user name and personal paths from logs
and screenshots.

We will acknowledge a report within a week and keep you updated until it is fixed. Emerald Core is a
small beta project, so please allow reasonable time before disclosing.

## What counts

Especially important to us:

- removing, moving or changing files the user did not select, or files outside the folders they chose;
- getting around the confirmation, the zero default selection, or the engine's re-check before a change;
- leaking file contents, paths or secrets found by Project Security, or sending anything over the
  network beyond what the [README](README.md#privacy) describes;
- weakening the App Sandbox or Hardened Runtime, or code that runs from downloaded data.

## Supported versions

Only the latest release receives security fixes.
