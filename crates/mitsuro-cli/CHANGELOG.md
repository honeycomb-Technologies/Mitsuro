# mitsuro

## 0.11.5 — 2026-11-29

### Patch changes

- [09a2b93b](https://github.com/honeycomb-Technologies/Mitsuro/commit/09a2b93bf28dbd89917344df11e413e301fc7f12) ### Changed
  - Persisted delegated child agent prompts and active streaming state immediately on launch in `mitsuro-core`, exposed `recent_activity` on `/api/sessions/:id/children`, and added bounded LRU caching, dock/row prefetching, non-blocking hydration, and live-partial streaming to Mobile's `AgentConversationScreen` so agent sidechats open instantaneously.
  - Redesigned Mobile's tool usage stream into Amp-style borderless collapsible work-phase accordions (`WorkPhaseAccordion`) with cross-message assistant work coalescing, single-line vertical-rail tool rows, and two-level step drill-down (diffs, bash logs, read previews, reasoning notes, and direct child agent jumps).
  
  ### Fixed
  - Filtered internal `pending_user:...` wake messages (such as `[BACKGROUND PROCESS COMPLETE]`) in `@mitsuro/state` so they no longer leak into chat transcripts as assistant bubbles. — Thanks @BurgessTG!
- Updated dependencies: mitsuro-core@0.11.5, mitsuro-protocol@0.11.5, mitsuro-server@0.11.5

## 0.11.4 — 2026-11-29

### Fixed

- [df1b589c](https://github.com/honeycomb-Technologies/Mitsuro/commit/df1b589c573c7c5324beb363be12b6c618f9d3dc) Isolate delegated subagent child sessions from top-level sidebar lists and `/ws/sync` broadcasts (preserving `/pinch` continuations, cascade-deleting subagent children with their parent, and exposing parent-scoped `GET /api/sessions/:id/children`), suppress `[BACKGROUND AGENT COMPLETE]` wakes as user bubbles across Mobile and Desktop while settling `spawn_agent` state and retaining `child_session_id` in persisted history summaries, condense mobile tool streams and add a stacked clickable bottom `SessionAgentsDock` card with live spinners and counters, narrow `glob` directory walks to literal path prefixes, and resolve the `SafetyHook` `/tmp` scratch redirect catch-22. — Thanks @BurgessTG!

### Patch changes

- Updated dependencies: mitsuro-core@0.11.4, mitsuro-protocol@0.11.4, mitsuro-server@0.11.4

## 0.11.3 — 2026-11-29

### Fixed

- [ae0ee1eb](https://github.com/honeycomb-Technologies/Mitsuro/commit/ae0ee1eb620397e97d5b1d7bc71b8929d0a3b68e) Allow background child-agent completion wakes (`promote_pending_child_wake`) to promote when the parent session creates or selects a subdirectory beneath its launch workspace (while still rejecting sibling or unrelated directories), prevent background `ChildWake` deliveries from mid-batch preempting active tool calls with `skipped_due_to_steering`, filter `tool_search` discovery/describe/execute by `execution_tool_allowlist` and omit `set_workspace_context` prompt guidance in delegated child runs, and surface Android push token acquisition errors honestly in Mobile Notifications settings. — Thanks @BurgessTG!

### Patch changes

- Updated dependencies: mitsuro-core@0.11.3, mitsuro-protocol@0.11.3, mitsuro-server@0.11.3

## 0.11.2 — 2026-11-29

### Added

- [62d70fd0](https://github.com/honeycomb-Technologies/Mitsuro/commit/62d70fd006c1836e1ba383ca460b8041058248e8) Add confirmed QR code and short confirmation-code device pairing across Mitsuro Server, Rune Desktop (`Settings → Connection → Show QR Code`), Mitsuro TUI (`/pair`), `@mitsuro/api`, and Mitsuro Mobile: one-use 2-minute `mitsuro://pair#...` QR invitations, per-device revocable credentials (`mitsuro_device_...`) with 30-second one-use path-bound stream tickets across `/ws/sync`, `/ws/terminal`, and browser/terminal streams, live approval/denial in Desktop and TUI, and camera QR scanning in mobile onboarding and Connection settings. — Thanks @BurgessTG!

### Patch changes

- Updated dependencies: mitsuro-core@0.11.2, mitsuro-protocol@0.11.2, mitsuro-server@0.11.2

## 0.11.1 — 2026-11-29

### Fixed

- [ad5cd2a7](https://github.com/honeycomb-Technologies/Mitsuro/commit/ad5cd2a7925161a77bb51e69dc8f276b733c8fe4) Accept and stage the optional compatibility CLI alias binary in managed Unix release updates (`mitsuro update --apply`) instead of rejecting it as an unexpected archive member. — Thanks @BurgessTG!
- [2de34a59](https://github.com/honeycomb-Technologies/Mitsuro/commit/2de34a593b5d18e297de9ef35c78fe63752970a4) Verify live Tailscale Serve status and allow `https://*.ts.net` CORS origins with a public `/` status page, add Desktop Connection Settings for Remote Access, Tailscale pairing links (`mitsuro://connect?...`), and safe local server restarts, verify bearer tokens in `@mitsuro/api` `bootstrapAuth()`, gracefully upgrade idle local servers on app updates and interface launch, and add `scripts/install-persistent-server.sh` for systemd user-service setup. — Thanks @BurgessTG!

### Patch changes

- Updated dependencies: mitsuro-core@0.11.1, mitsuro-protocol@0.11.1, mitsuro-server@0.11.1

## 0.11.0 — 2026-11-28

### Changed

- [1e14d2f6](https://github.com/honeycomb-Technologies/Mitsuro/commit/1e14d2f629f41ffe3f3204d0d493faa2e8577213) Remove retired desktop implementations and unreachable runtime code, reduce
  unused terminal dependencies, and retain legacy session recovery through the
  shared child executor. Stop advertising an unavailable built-in terminal plugin.
  Serialize the schedule schema update so simultaneous server and Hive startup
  cannot race to add the same column. — Thanks @BurgessTG!
- [1e14d2f6](https://github.com/honeycomb-Technologies/Mitsuro/commit/1e14d2f629f41ffe3f3204d0d493faa2e8577213) Consolidate Mitsuro onto the Rune native desktop workspace (`mitsuro-desktop`),
  in-process server scheduling (`/api/schedules`), unified projects/threads/tasks
  storage with FTS5 search and durable follow-up queuing, live multi-surface sync
  (`/ws/sync` drafts, presence, and streams), local AI provider discovery, and
  TUI/CLI ergonomics upgrades. — Thanks @BurgessTG!
- [1e14d2f6](https://github.com/honeycomb-Technologies/Mitsuro/commit/1e14d2f629f41ffe3f3204d0d493faa2e8577213) Retire the earlier GPUI application and Tauri/Expo desktop shell from active
  development and packaging in favor of the native Rune desktop workspace.
  Keep Expo for mobile and web and the CLI/TUI for terminal use. Preserve
  installed applications, existing user data, and published release artifacts
  during transition. — Thanks @BurgessTG!

### Fixed

- [1e14d2f6](https://github.com/honeycomb-Technologies/Mitsuro/commit/1e14d2f629f41ffe3f3204d0d493faa2e8577213) Keep Code sessions usable when clients and servers upgrade separately. New
  clients recognize the preceding server's absent control route and SPA fallback;
  old clients share a bounded compatibility controller until a modern client
  takes control. Preserve active-controller fencing and session ownership checks. — Thanks @BurgessTG!
- [1e14d2f6](https://github.com/honeycomb-Technologies/Mitsuro/commit/1e14d2f629f41ffe3f3204d0d493faa2e8577213) Reduce repeated inspection with shared evidence-reuse feedback and ground agreed-decision recaps in user instructions. — Thanks @BurgessTG!
- [1e14d2f6](https://github.com/honeycomb-Technologies/Mitsuro/commit/1e14d2f629f41ffe3f3204d0d493faa2e8577213) Keep repeated verification bounded, reserve a final response within finite interactive Code budgets, and distinguish Agent proposals from user decisions across conversation summaries. — Thanks @BurgessTG!
- [1e14d2f6](https://github.com/honeycomb-Technologies/Mitsuro/commit/1e14d2f629f41ffe3f3204d0d493faa2e8577213) Keep Mitsuro account and control credentials out of local preview upstreams.
  Retire the unused Rust client-state experiment and document the active modules.
  Include all root client tests in CI and preserve the required desktop check name
  after the Canvas transition. Increment Android preview builds for APK updates. — Thanks @BurgessTG!
- [1e14d2f6](https://github.com/honeycomb-Technologies/Mitsuro/commit/1e14d2f629f41ffe3f3204d0d493faa2e8577213) Restore shared server dependencies on Windows, including HTTP, WebSocket, and
  push notification clients. Update async-trait to 0.1.92 so generated trait
  methods pass strict Clippy checks on the current stable Rust toolchain.
  Make Canvas supervisor test fixtures portable to multicall utilities and safe
  against concurrent executable-copy races. — Thanks @BurgessTG!
- [1e14d2f6](https://github.com/honeycomb-Technologies/Mitsuro/commit/1e14d2f629f41ffe3f3204d0d493faa2e8577213) Keep queued prompts and scheduled work tied to their original session and
  workspace. Prevent a local one-shot from taking over a running server's
  recovery, and stop a turn if its tool result cannot be saved. Restore the
  deprecated terminal command bridge and speed up rebuilding thread search on
  upgrades without changing canonical message history. — Thanks @BurgessTG!
- [1e14d2f6](https://github.com/honeycomb-Technologies/Mitsuro/commit/1e14d2f629f41ffe3f3204d0d493faa2e8577213) Improve Agent Goal continuation, cancellation recovery, source references, and
  streaming responsiveness. Preserve owned results and usage across interrupted
  work, and keep conversation text consistent through display, copy, and reload. — Thanks @BurgessTG!

### Patch changes

- Updated dependencies: mitsuro-core@0.11.0, mitsuro-protocol@0.11.0, mitsuro-server@0.11.0

## 0.10.1 — 2026-08-30

### Fixed

- [0038dd4c](https://github.com/honeycomb-Technologies/Mitsuro/commit/0038dd4cd4b2fe397999d96c2df66822f49784f2) Restores Windows release packaging by keeping Unix-only Hive socket identity discovery behind its platform boundary. — Thanks @BurgessTG!

### Patch changes

- Updated dependencies: mitsuro-core@0.10.1, mitsuro-server@0.10.1

## 0.10.0 — 2026-08-29

### Added

- [bb513109](https://github.com/honeycomb-Technologies/Mitsuro/commit/bb51310970cdd409e4ec6c789dfeea3834ddeabd) Adds governed Hive Worker Introductions and Workflow Goals, and strengthens DM, Workbench, and Roundtable collaboration through Honey's versioned Hive daemon protocol and mobile controls. — Thanks @BurgessTG!
- [bb513109](https://github.com/honeycomb-Technologies/Mitsuro/commit/bb51310970cdd409e4ec6c789dfeea3834ddeabd) Adds continuously moving native Liquid Glass Agent controls on iOS, aligns the gooey FAB, attachment, provider, and model-selection motion across mobile and web, hides developer diagnostics controls from production mobile settings, and frames user message bubbles. — Thanks @BurgessTG!

### Fixed

- [bb513109](https://github.com/honeycomb-Technologies/Mitsuro/commit/bb51310970cdd409e4ec6c789dfeea3834ddeabd) Honey finds the Atlas `agent-browser` sidecar shipped in the linux archive after install, safely adopts exact predecessor user-systemd units into managed release links, verifies downloaded repair archives before activation, and rejects malformed release tags before constructing download or dispatch targets. — Thanks @BurgessTG!

### Patch changes

- Updated dependencies: mitsuro-core@0.10.0, mitsuro-server@0.10.0

## 0.9.23 — 2026-08-17

### Added

- [1697834b](https://github.com/honeycomb-Technologies/Mitsuro/commit/1697834bbd47f84ba14494c26ce0082fde88b4f3) Hive is now a third mode: persistent named Workers with private DMs, Groups with workbench/roundtable/direct turns, isolated Worker memory, Calendar schedules that target a Worker or a Group, and always-on heartbeat wakes. Chat and Code are unchanged. — Thanks @BurgessTG!

### Changed

- [1697834b](https://github.com/honeycomb-Technologies/Mitsuro/commit/1697834bbd47f84ba14494c26ce0082fde88b4f3) Releases now use Sampo changesets for version bumps, changelogs, and `v{version}` tags. The existing binary pipeline still builds CLI, Hive, and desktop artifacts on that tag. — Thanks @BurgessTG!

### Patch changes

- Updated dependencies: mitsuro-core@0.9.23, mitsuro-server@0.9.23
