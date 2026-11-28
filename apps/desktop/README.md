# Mitsuro Desktop (Rune)

[`rune/`](rune/) (`mitsuro-desktop`) is the native GPU desktop client, built on Rune and [`crates/mitsuro-ui`](../../crates/mitsuro-ui/). It connects to a local or remote `mitsuro serve` instance for sessions, tools, Git changes, terminals, and artifacts.

## Run from source

```bash
cargo run -p mitsuro-desktop
```

## Offscreen snapshots

```bash
cargo run -p mitsuro-desktop -- --list-scenes
cargo run -p mitsuro-desktop -- --scene demo --size 1440x900 --scale 2 --snap demo.png
```

## Retired targets

Earlier desktop prototypes (`canvas/`, `gpui/`, `shell/`, `ui/`, and `crates/mitsuro-desktop-backend`) are retired and preserved in Git history.
