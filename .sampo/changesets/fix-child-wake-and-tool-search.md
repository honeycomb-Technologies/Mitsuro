---
cargo/mitsuro: patch (Fixed)
cargo/mitsuro-desktop: patch (Fixed)
cargo/mitsuro-server: patch (Fixed)
---

Allow background child-agent completion wakes (`promote_pending_child_wake`) to promote when the parent session creates or selects a subdirectory beneath its launch workspace (while still rejecting sibling or unrelated directories), prevent background `ChildWake` deliveries from mid-batch preempting active tool calls with `skipped_due_to_steering`, filter `tool_search` discovery/describe/execute by `execution_tool_allowlist` and omit `set_workspace_context` prompt guidance in delegated child runs, and surface Android push token acquisition errors honestly in Mobile Notifications settings.
