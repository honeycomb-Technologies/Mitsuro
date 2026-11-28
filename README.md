<p align="center">
  <img src="assets/branding/mitsuro/mitsuro-lockup-horizontal.svg" alt="Mitsuro" width="340">
</p>

<p align="center">
  Local-first AI coding workspace across native desktop, terminal, web, mobile, and ACP editors.
</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="#platforms">Platforms</a> ·
  <a href="docs/README.md">Docs</a> ·
  <a href="https://github.com/honeycomb-Technologies/Mitsuro/releases">Releases</a> ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/desktop-rune-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="assets/screenshots/desktop-rune-light.png">
    <img src="assets/screenshots/desktop-rune-dark.png" alt="Mitsuro Rune Desktop workspace" width="100%">
  </picture>
</p>

Mitsuro runs one local-first Rust server (`mitsuro serve`) that owns sessions, tool approvals, Git/file access, provider credentials, and recurring background schedules. Every client attaches to the same live state.

## Platforms

| Surface | Entry point | Notes |
| --- | --- | --- |
| **Desktop (Rune)** | `mitsuro-desktop` ([`apps/desktop/rune/`](apps/desktop/rune/)) | Native GPU workspace with Git diff inspector, embedded `libghostty-vt` terminal, artifacts, and settings |
| **Terminal & CLI** | `mitsuro` ([`crates/mitsuro-cli/`](crates/mitsuro-cli/)) | Ratatui TUI, one-shot prompt mode (`-p` / `--json`), plugin dock, and `schedules` / `projects` / `threads` / `skills` subcommands |
| **Web & Mobile** | [`apps/mobile/`](apps/mobile/) | Shared Expo (React Native + Web) client for iOS, Android, and desktop/mobile browsers |
| **Editor (ACP)** | `mitsuro acp` | Agent Client Protocol server for compatible editors |

### Terminal (TUI)

<p align="center">
  <img src="assets/screenshots/terminal-tui.png" alt="Mitsuro Terminal UI" width="100%">
</p>

### Web & Mobile

<table>
  <tr>
    <td width="72%" valign="top">
      <img src="assets/screenshots/web-workspace.png" alt="Mitsuro Web workspace" width="100%">
    </td>
    <td width="28%" valign="top">
      <img src="assets/screenshots/mobile-app.png" alt="Mitsuro Mobile app" width="100%">
    </td>
  </tr>
</table>

## Install

Install the latest release binary (verifies published SHA-256 checksums):

```bash
curl -fsSLO https://raw.githubusercontent.com/honeycomb-Technologies/Mitsuro/main/install.sh
sh install.sh
```

Or via Homebrew:

```bash
brew install BurgessTG/tap/mitsuro
```

Prebuilt CLI archives (Linux, macOS, Windows) and the Linux Rune desktop bundle are attached to each [GitHub Release](https://github.com/honeycomb-Technologies/Mitsuro/releases).

## Quick start

```bash
mitsuro                    # Open the interactive TUI (krusty alias also supported)
mitsuro "explain src/main.rs" -p   # Run a one-shot prompt
mitsuro serve              # Start the API server and background scheduler
mitsuro acp                # Run the ACP editor server
mitsuro update --apply     # Update to the latest release (or Ctrl+U in the TUI)
```

## Build from source

Requires Rust (stable) and Bun for the Expo client.

```bash
git clone https://github.com/honeycomb-Technologies/Mitsuro.git
cd Mitsuro

# CLI / server and Rune desktop
cargo build --release --workspace
cargo run -p mitsuro-desktop

# Expo web & mobile client
cd apps/mobile
bun install --frozen-lockfile
npx expo start
```

## Workspace layout

| Path | Contents |
| --- | --- |
| [`crates/mitsuro-core`](crates/mitsuro-core/) | Shared agent loop, providers, tools, storage, MCP, skills, extensions, and ACP |
| [`crates/mitsuro-server`](crates/mitsuro-server/) | Axum HTTP/SSE/WebSocket API server and in-process scheduler |
| [`crates/mitsuro-cli`](crates/mitsuro-cli/) | `mitsuro` CLI, TUI, and server control commands |
| [`crates/mitsuro-protocol`](crates/mitsuro-protocol/) | Shared client/server wire contracts |
| [`crates/mitsuro-ui`](crates/mitsuro-ui/) | Shared Rune GPU UI components |
| [`apps/desktop/rune`](apps/desktop/rune/) | `mitsuro-desktop` native Rune desktop app |
| [`apps/mobile`](apps/mobile/) | Expo mobile and web client |
| [`packages/`](packages/) | Shared TypeScript API, state, and theme packages |

## Contributing & checks

```bash
cargo test --workspace --locked
cargo clippy --workspace -- -D warnings
cargo fmt --all -- --check
```

See [CONTRIBUTING.md](CONTRIBUTING.md), [AGENTS.md](AGENTS.md), and [docs/operations/release.md](docs/operations/release.md).

## License

[MIT](LICENSE)
