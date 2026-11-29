# mitsuro-desktop

## 0.11.2 — 2026-11-29

### Added

- [62d70fd0](https://github.com/honeycomb-Technologies/Mitsuro/commit/62d70fd006c1836e1ba383ca460b8041058248e8) Add confirmed QR code and short confirmation-code device pairing across Mitsuro Server, Rune Desktop (`Settings → Connection → Show QR Code`), Mitsuro TUI (`/pair`), `@mitsuro/api`, and Mitsuro Mobile: one-use 2-minute `mitsuro://pair#...` QR invitations, per-device revocable credentials (`mitsuro_device_...`) with 30-second one-use path-bound stream tickets across `/ws/sync`, `/ws/terminal`, and browser/terminal streams, live approval/denial in Desktop and TUI, and camera QR scanning in mobile onboarding and Connection settings. — Thanks @BurgessTG!

### Patch changes

- Updated dependencies: mitsuro-protocol@0.11.2, mitsuro-ui@0.11.2

## 0.11.1 — 2026-11-29

### Fixed

- [2de34a59](https://github.com/honeycomb-Technologies/Mitsuro/commit/2de34a593b5d18e297de9ef35c78fe63752970a4) Verify live Tailscale Serve status and allow `https://*.ts.net` CORS origins with a public `/` status page, add Desktop Connection Settings for Remote Access, Tailscale pairing links (`mitsuro://connect?...`), and safe local server restarts, verify bearer tokens in `@mitsuro/api` `bootstrapAuth()`, gracefully upgrade idle local servers on app updates and interface launch, and add `scripts/install-persistent-server.sh` for systemd user-service setup. — Thanks @BurgessTG!

### Patch changes

- Updated dependencies: mitsuro-protocol@0.11.1, mitsuro-ui@0.11.1

## 0.11.0 — 2026-11-28

### Minor changes

- Bumped due to fixed dependency group policy

### Patch changes

- Updated dependencies: mitsuro-protocol@0.11.0, mitsuro-ui@0.11.0

