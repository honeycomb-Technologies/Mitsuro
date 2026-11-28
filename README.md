<p align="center">
  <img src="assets/branding/mitsuro/mitsuro-lockup-horizontal.svg" alt="Mitsuro" width="360">
</p>

<p align="center">
  An AI workspace for interactive coding, project research, and long-running agent work.
</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="docs/README.md">Documentation</a> ·
  <a href="https://github.com/honeycomb-Technologies/Mitsuro/releases">Releases</a> ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

## What is Mitsuro?

Mitsuro brings conversations, code sessions, and scheduled autonomous work into
one connected workspace.

- **Agent** is the interactive experience for coding, questions, and project
  work.
- **Schedules** run durable background tasks inside the Mitsuro server with
  workspace-scoped recovery across restarts.
- **Your server** owns sessions, tools, drafts, and project access. Mobile, web,
  desktop, terminal, and editor clients connect to the same source of truth.

Mitsuro works with multiple AI providers and local runtimes while keeping
provider credentials under your control. Tool permissions remain explicit, and
project data is stored by the Mitsuro server rather than split across
client-only copies.

## Ways to use it

| Surface | Best for |
| --- | --- |
| **Desktop (Rune)** | Native GPU desktop workspace (`apps/desktop/rune/`) |
| **Mobile & Web** | Expo companion app and browser workspace (`apps/mobile/`) |
| **Terminal** | Interactive coding via the Mitsuro TUI (`mitsuro` / `krusty` alias) |
| **Editor** | Connecting compatible editors through ACP (`mitsuro acp`) |

## Highlights

- Stream conversations and tool activity as work happens.
- Resume saved sessions and recover interrupted work.
- Switch between supported providers and models without changing clients.
- Review approvals, errors, reports, and background runs from the same
  workspace.
- Extend the agent with skills, plugins, MCP servers, and local extensions.
- Keep the server self-hosted and connect privately from your other devices.

## Install

Download the installer, inspect it if desired, and run it:

```bash
curl -fsSLO https://raw.githubusercontent.com/honeycomb-Technologies/Mitsuro/main/install.sh
sh install.sh
```

The installer verifies the published SHA-256 checksum before installing a
release.

Start the terminal app:

```bash
mitsuro
```

When a newer GitHub release exists, the TUI shows a notice. Press `Ctrl+U`
(or run `/update`) to quit, install the release, and relaunch. `mitsuro update`
checks without applying; `mitsuro update --apply` runs the same installer path
from the shell.

You can also rerun `install.sh` or `brew upgrade BurgessTG/tap/mitsuro`.

Start the server and web workspace:

```bash
mitsuro serve
```

`mitsuro` is the primary command. The deprecated `krusty` command remains a
tested compatibility alias during the announced migration window.

### Build from source

```bash
git clone https://github.com/honeycomb-Technologies/Mitsuro.git
cd Mitsuro
cargo build --release
```

See [Building and deployment](docs/operations/build-and-deploy.md) for platform
requirements and client build instructions.

## Repository guide

| Path | Contents |
| --- | --- |
| [`crates/`](crates/) | Shared Rust engine, command-line app, server, protocol, and UI |
| [`apps/mobile/`](apps/mobile/) | Expo mobile and web companion client |
| [`apps/desktop/rune/`](apps/desktop/rune/) | Native Rune desktop workspace |
| [`packages/`](packages/) | Shared TypeScript API, state, and UI packages |
| [`docs/`](docs/README.md) | Stable architecture and contributor documentation |

## Development

The repository uses Rust for the core runtime and Expo/React Native for the
shared client.

```bash
cargo check --workspace
cargo test --workspace
cargo clippy --workspace -- -D warnings
cargo fmt --all
```

For the mobile and web client:

```bash
cd apps/mobile
bun install --frozen-lockfile
npx tsc --noEmit
npx expo export --platform web
```

Read [CONTRIBUTING.md](CONTRIBUTING.md) before opening a pull request. Detailed
engineering guidance lives in [AGENTS.md](AGENTS.md).

## Documentation

- [Project overview](docs/architecture/overview.md)
- [Architecture and data flow](docs/architecture/data-flow.md)
- [Mobile app](docs/frontends/mobile-app.md)
- [Hive](docs/interfaces/hive.md)
- [Extensions and integrations](docs/extensions/mcp-and-plugins.md)
- [Build and deployment](docs/operations/build-and-deploy.md)

## Project status

Mitsuro is under active development. Current source, release artifacts, and
documentation use Mitsuro for the harness and Hive for durable autonomous work.

## License

Mitsuro is available under the [MIT License](LICENSE).
