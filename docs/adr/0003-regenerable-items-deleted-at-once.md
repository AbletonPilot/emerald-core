# ADR 0003 — Regenerable items are deleted at once; personal files go to the Trash

- Status: Accepted by the product owner, 2026-11-19 (instruction "마지막 제품 변경", decision 5).
- Applies to `emerald-core` Mac App Store V1 only; ADR 0001 and ADR 0002 are unchanged.

## Context

Moving an item to the Trash frees no disk space, and an App Store app cannot empty the Trash.
Caches, logs and developer build products are made again by the apps and tools that own them.

## Decisions

1. Items in a "Safe to clean" group that apps or tools make again — System Junk caches and
   logs, Dev Junk global caches and build products — are **deleted at once** through the existing
   Rust central path: scope, identity, no-follow, exclusions and the folder's tree digest are
   revalidated before each removal; one item is at most 100,000 entries / 16 GiB (larger folders
   are split into parts that fit); a receipt is kept; there is no recovery.
2. Personal files (Large & Old, Duplicates, Downloads, Similar Images, Storage), every
   "Check first" item (an unknown or running app's cache, a "Check first" developer category),
   app related data and Dev Junk › Projects go to the **Trash**. The completion screen says the
   Trash must be emptied to gain the space.
3. The default destructive selection stays **zero**. Quick Clean's one "Clean All Safe Items"
   button is the explicit selection; it holds only "Safe to clean" regenerable items and leaves
   out the caches of apps that are running.
4. One confirmation. Its words match the mode: "deleted at once, cannot be undone" or "moved to
   the Trash". Cancel owns Escape; Return never confirms.
5. Engine policy: System Junk deletes at once by default and allows the Trash for "Check first"
   items; Dev Junk caches the same; Large & Old and Storage allow the Trash only.

## Consequences

- A cache folder is cleaned whole and the folder itself stays; sizes count the whole folder.
- What must stay (app state, locks and journals, links, hard-linked files, recovery folders) is
  kept and counted on screen.
- Unit tests never reach the real Trash: `SafeDeleter::move_to_trash` refuses under `cfg(test)`.

## Amendment — 2026-11-27 (stage42)

Accepted by the product owner on 2026-11-27 (instruction "AI 작업 공간 정리 기능 + 정리 방식 결함
수정 + 문구 마감", and the answers to two questions the same day).

1. **Dev Junk › Projects follows decision 1.** A "Safe to clean" build folder admitted by the
   46 Purge artifact rules is deleted at once through the same central path. A "Check first"
   folder, and a folder over the bound of deleting at once (100,000 entries / 16 GiB), goes to the
   Trash instead; the review shows which way each folder goes before the final confirmation. This
   replaces "and Dev Junk › Projects" in decision 2.
2. **AI Workspace session records are personal files: the Trash only.** Claude Code and Codex
   sessions and the editors' (VS Code, Cursor, Windsurf) workspace folders the scan lists can be
   chosen by tool, project or session and moved to the Trash after one confirmation. The engine
   admits only a tool's session record shape inside its store and refuses login and settings
   files, links, excluded places and records written in the last hour; an editor's workspaces
   cannot be chosen while that editor runs. Engine policy: `CleanupFeature::AiWorkspace` allows
   the Trash only.
3. Quick Clean's button in decision 3 is now named "Clean Safe Items", the Overview button's
   wording (one wording for both).
