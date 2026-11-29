# mitsuro-server

## 0.11.5 — 2026-11-29

### Patch changes

- [09a2b93b](https://github.com/honeycomb-Technologies/Mitsuro/commit/09a2b93bf28dbd89917344df11e413e301fc7f12) ### Changed
  - Persisted delegated child agent prompts and active streaming state immediately on launch in `mitsuro-core`, exposed `recent_activity` on `/api/sessions/:id/children`, and added bounded LRU caching, dock/row prefetching, non-blocking hydration, and live-partial streaming to Mobile's `AgentConversationScreen` so agent sidechats open instantaneously.
  - Redesigned Mobile's tool usage stream into Amp-style borderless collapsible work-phase accordions (`WorkPhaseAccordion`) with cross-message assistant work coalescing, single-line vertical-rail tool rows, and two-level step drill-down (diffs, bash logs, read previews, reasoning notes, and direct child agent jumps).
  
  ### Fixed
  - Filtered internal `pending_user:...` wake messages (such as `[BACKGROUND PROCESS COMPLETE]`) in `@mitsuro/state` so they no longer leak into chat transcripts as assistant bubbles. — Thanks @BurgessTG!
- Updated dependencies: mitsuro-core@0.11.5, mitsuro-protocol@0.11.5

## 0.11.4 — 2026-11-29

### Fixed

- [df1b589c](https://github.com/honeycomb-Technologies/Mitsuro/commit/df1b589c573c7c5324beb363be12b6c618f9d3dc) Isolate delegated subagent child sessions from top-level sidebar lists and `/ws/sync` broadcasts (preserving `/pinch` continuations, cascade-deleting subagent children with their parent, and exposing parent-scoped `GET /api/sessions/:id/children`), suppress `[BACKGROUND AGENT COMPLETE]` wakes as user bubbles across Mobile and Desktop while settling `spawn_agent` state and retaining `child_session_id` in persisted history summaries, condense mobile tool streams and add a stacked clickable bottom `SessionAgentsDock` card with live spinners and counters, narrow `glob` directory walks to literal path prefixes, and resolve the `SafetyHook` `/tmp` scratch redirect catch-22. — Thanks @BurgessTG!

### Patch changes

- Updated dependencies: mitsuro-core@0.11.4, mitsuro-protocol@0.11.4

## 0.11.3 — 2026-11-29

### Fixed

- [ae0ee1eb](https://github.com/honeycomb-Technologies/Mitsuro/commit/ae0ee1eb620397e97d5b1d7bc71b8929d0a3b68e) Allow background child-agent completion wakes (`promote_pending_child_wake`) to promote when the parent session creates or selects a subdirectory beneath its launch workspace (while still rejecting sibling or unrelated directories), prevent background `ChildWake` deliveries from mid-batch preempting active tool calls with `skipped_due_to_steering`, filter `tool_search` discovery/describe/execute by `execution_tool_allowlist` and omit `set_workspace_context` prompt guidance in delegated child runs, and surface Android push token acquisition errors honestly in Mobile Notifications settings. — Thanks @BurgessTG!

### Patch changes

- Updated dependencies: mitsuro-core@0.11.3, mitsuro-protocol@0.11.3

## 0.11.2 — 2026-11-29

### Added

- [62d70fd0](https://github.com/honeycomb-Technologies/Mitsuro/commit/62d70fd006c1836e1ba383ca460b8041058248e8) Add confirmed QR code and short confirmation-code device pairing across Mitsuro Server, Rune Desktop (`Settings → Connection → Show QR Code`), Mitsuro TUI (`/pair`), `@mitsuro/api`, and Mitsuro Mobile: one-use 2-minute `mitsuro://pair#...` QR invitations, per-device revocable credentials (`mitsuro_device_...`) with 30-second one-use path-bound stream tickets across `/ws/sync`, `/ws/terminal`, and browser/terminal streams, live approval/denial in Desktop and TUI, and camera QR scanning in mobile onboarding and Connection settings. — Thanks @BurgessTG!

### Patch changes

- Updated dependencies: mitsuro-core@0.11.2, mitsuro-protocol@0.11.2

## 0.11.1 — 2026-11-29

### Fixed

- [2de34a59](https://github.com/honeycomb-Technologies/Mitsuro/commit/2de34a593b5d18e297de9ef35c78fe63752970a4) Verify live Tailscale Serve status and allow `https://*.ts.net` CORS origins with a public `/` status page, add Desktop Connection Settings for Remote Access, Tailscale pairing links (`mitsuro://connect?...`), and safe local server restarts, verify bearer tokens in `@mitsuro/api` `bootstrapAuth()`, gracefully upgrade idle local servers on app updates and interface launch, and add `scripts/install-persistent-server.sh` for systemd user-service setup. — Thanks @BurgessTG!

### Patch changes

- Updated dependencies: mitsuro-core@0.11.1, mitsuro-protocol@0.11.1

## 0.11.0 — 2026-11-28

### Minor changes

- Bumped due to fixed dependency group policy

### Patch changes

- Updated dependencies: mitsuro-core@0.11.0, mitsuro-protocol@0.11.0

## 0.10.1 — 2026-08-30

### Patch changes

- Bumped due to fixed dependency group policy
- Updated dependencies: mitsuro-core@0.10.1, mitsuro-hive-protocol@0.2.1

## 0.10.0 — 2026-08-29

### Minor changes

- Bumped due to fixed dependency group policy

### Patch changes

- Updated dependencies: mitsuro-core@0.10.0, mitsuro-hive-protocol@0.2.0

## 0.9.23 — 2026-08-17

### Patch changes

- Bumped due to fixed dependency group policy
- Updated dependencies: mitsuro-core@0.9.23, mitsuro-hive-protocol@0.1.1
