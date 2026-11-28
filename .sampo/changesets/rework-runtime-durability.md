---
cargo/mitsuro: patch (Fixed)
---

Keep queued prompts and scheduled work tied to their original session and
workspace. Prevent a local one-shot from taking over a running server's
recovery, and stop a turn if its tool result cannot be saved. Restore the
deprecated terminal command bridge and speed up rebuilding thread search on
upgrades without changing canonical message history.