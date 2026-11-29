---
"cargo/mitsuro": patch
"cargo/mitsuro-core": patch
"cargo/mitsuro-server": patch
---

### Changed
- Persisted delegated child agent prompts and active streaming state immediately on launch in `mitsuro-core`, exposed `recent_activity` on `/api/sessions/:id/children`, and added bounded LRU caching, dock/row prefetching, non-blocking hydration, and live-partial streaming to Mobile's `AgentConversationScreen` so agent sidechats open instantaneously.
- Redesigned Mobile's tool usage stream into Amp-style borderless collapsible work-phase accordions (`WorkPhaseAccordion`) with cross-message assistant work coalescing, single-line vertical-rail tool rows, and two-level step drill-down (diffs, bash logs, read previews, reasoning notes, and direct child agent jumps).

### Fixed
- Filtered internal `pending_user:...` wake messages (such as `[BACKGROUND PROCESS COMPLETE]`) in `@mitsuro/state` so they no longer leak into chat transcripts as assistant bubbles.
