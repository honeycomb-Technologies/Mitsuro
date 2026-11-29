---
cargo/mitsuro: patch (Fixed)
cargo/mitsuro-desktop: patch (Fixed)
cargo/mitsuro-server: patch (Fixed)
---

Isolate delegated subagent child sessions from top-level sidebar lists and `/ws/sync` broadcasts (preserving `/pinch` continuations, cascade-deleting subagent children with their parent, and exposing parent-scoped `GET /api/sessions/:id/children`), suppress `[BACKGROUND AGENT COMPLETE]` wakes as user bubbles across Mobile and Desktop while settling `spawn_agent` state and retaining `child_session_id` in persisted history summaries, condense mobile tool streams and add a stacked clickable bottom `SessionAgentsDock` card with live spinners and counters, narrow `glob` directory walks to literal path prefixes, and resolve the `SafetyHook` `/tmp` scratch redirect catch-22.
