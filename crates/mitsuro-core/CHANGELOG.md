# mitsuro-core

## 0.11.5 — 2026-11-29

### Patch changes

- [09a2b93b](https://github.com/honeycomb-Technologies/Mitsuro/commit/09a2b93bf28dbd89917344df11e413e301fc7f12) ### Changed
  - Persisted delegated child agent prompts and active streaming state immediately on launch in `mitsuro-core`, exposed `recent_activity` on `/api/sessions/:id/children`, and added bounded LRU caching, dock/row prefetching, non-blocking hydration, and live-partial streaming to Mobile's `AgentConversationScreen` so agent sidechats open instantaneously.
  - Redesigned Mobile's tool usage stream into Amp-style borderless collapsible work-phase accordions (`WorkPhaseAccordion`) with cross-message assistant work coalescing, single-line vertical-rail tool rows, and two-level step drill-down (diffs, bash logs, read previews, reasoning notes, and direct child agent jumps).
  
  ### Fixed
  - Filtered internal `pending_user:...` wake messages (such as `[BACKGROUND PROCESS COMPLETE]`) in `@mitsuro/state` so they no longer leak into chat transcripts as assistant bubbles. — Thanks @BurgessTG!

## 0.11.4 — 2026-11-29

### Patch changes

- Bumped due to fixed dependency group policy

## 0.11.3 — 2026-11-29

### Patch changes

- Bumped due to fixed dependency group policy

## 0.11.2 — 2026-11-29

### Patch changes

- Bumped due to fixed dependency group policy

## 0.11.1 — 2026-11-29

### Patch changes

- Bumped due to fixed dependency group policy

## 0.11.0 — 2026-11-28

### Minor changes

- Bumped due to fixed dependency group policy

## 0.10.1 — 2026-08-30

### Patch changes

- Bumped due to fixed dependency group policy

## 0.10.0 — 2026-08-29

### Minor changes

- Bumped due to fixed dependency group policy

## 0.9.23 — 2026-08-17

### Patch changes

- Bumped due to fixed dependency group policy
