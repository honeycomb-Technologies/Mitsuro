---
cargo/mitsuro: patch (Added)
cargo/mitsuro-desktop: patch (Added)
cargo/mitsuro-server: patch (Added)
---

Add confirmed QR code and short confirmation-code device pairing across Mitsuro Server, Rune Desktop (`Settings → Connection → Show QR Code`), Mitsuro TUI (`/pair`), `@mitsuro/api`, and Mitsuro Mobile: one-use 2-minute `mitsuro://pair#...` QR invitations, per-device revocable credentials (`mitsuro_device_...`) with 30-second one-use path-bound stream tickets across `/ws/sync`, `/ws/terminal`, and browser/terminal streams, live approval/denial in Desktop and TUI, and camera QR scanning in mobile onboarding and Connection settings.
