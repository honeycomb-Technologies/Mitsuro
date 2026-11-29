#!/usr/bin/env bash
# Install or update the persistent Mitsuro server (`mitsuro-serve.service`) on Linux.
#
# Installs `deploy/systemd/mitsuro-serve.service` as a user systemd unit, aligns
# `~/.local/bin/.mitsuro-current` and the `.mitsuro-systemd-managed` marker so future
# `mitsuro update --apply` and `install.sh` runs restart the service automatically,
# safely drains any idle standalone server holding port 3000, and verifies `/health`
# plus Tailscale Serve status.
#
# Usage:
#   scripts/install-persistent-server.sh [--binary /path/to/mitsuro] [--force] [--dry-run]

set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd -- "$SCRIPT_DIR/.." && pwd)"
UNIT_SRC="$REPO_ROOT/deploy/systemd/mitsuro-serve.service"

INSTALL_DIR="${HOME}/.local/bin"
RELEASES_DIR="${INSTALL_DIR}/.mitsuro-releases"
CURRENT_LINK="${INSTALL_DIR}/.mitsuro-current"
SYSTEMD_MARKER="${INSTALL_DIR}/.mitsuro-systemd-managed"
USER_UNIT_DIR="${HOME}/.config/systemd/user"
USER_UNIT_DEST="${USER_UNIT_DIR}/mitsuro-serve.service"
PID_FILE="${HOME}/.mitsuro/server.pid"

BINARY_SRC=""
FORCE=0
DRY_RUN=0

usage() {
  cat <<'EOF'
Usage: scripts/install-persistent-server.sh [OPTIONS]

Options:
  --binary PATH   Stage PATH as the active managed release before starting the service.
  --force         Restart even if active_agent_streams > 0.
  --dry-run       Print planned actions without modifying files or services.
  -h, --help      Show this help text.
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --binary)
      [[ $# -ge 2 ]] || { echo "Error: --binary requires a path" >&2; exit 2; }
      BINARY_SRC="$2"
      shift 2
      ;;
    --force)
      FORCE=1
      shift
      ;;
    --dry-run)
      DRY_RUN=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown argument: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

if [[ "$(uname -s)" != "Linux" ]]; then
  echo "Error: systemd user service installation is only supported on Linux." >&2
  exit 1
fi

if ! command -v systemctl >/dev/null 2>&1; then
  echo "Error: systemctl not found in PATH." >&2
  exit 1
fi

if [[ ! -f "$UNIT_SRC" ]]; then
  echo "Error: missing unit template at $UNIT_SRC" >&2
  exit 1
fi

if [[ -n "$BINARY_SRC" ]]; then
  if [[ ! -x "$BINARY_SRC" ]]; then
    echo "Error: --binary '$BINARY_SRC' does not exist or is not executable." >&2
    exit 1
  fi
elif [[ ! -x "${CURRENT_LINK}/mitsuro" ]]; then
  echo "Error: ${CURRENT_LINK}/mitsuro does not exist." >&2
  echo "Pass --binary <path-to-mitsuro> (for example target/release/mitsuro) or run install.sh first." >&2
  exit 1
fi

check_active_streams() {
  local port="${1:-3000}"
  local status_json
  status_json="$(curl --fail --silent --max-time 2 "http://127.0.0.1:${port}/api/server/status" 2>/dev/null || true)"
  if [[ -z "$status_json" ]]; then
    return 0
  fi
  local active
  active="$(printf '%s' "$status_json" | sed -n 's/.*"active_agent_streams":[[:space:]]*\([0-9][0-9]*\).*/\1/p')"
  if [[ -n "$active" && "$active" -gt 0 && "$FORCE" -ne 1 ]]; then
    echo "Error: refusing to restart while ${active} active agent stream(s) are running on port ${port}." >&2
    echo "Wait for runs to complete, or re-run with --force." >&2
    exit 1
  fi
}

read_running_pid_port() {
  if [[ ! -f "$PID_FILE" ]]; then
    return 1
  fi
  local raw pid port
  raw="$(tr -d '[:space:]' < "$PID_FILE" 2>/dev/null || true)"
  pid="${raw%%:*}"
  port="${raw##*:}"
  if [[ "$pid" =~ ^[0-9]+$ && "$port" =~ ^[0-9]+$ ]]; then
    printf '%s %s\n' "$pid" "$port"
    return 0
  fi
  return 1
}

atomic_symlink() {
  local target="$1"
  local dest="$2"
  local tmp="${dest}.mitsuro-new.$$"
  rm -f "$tmp"
  ln -s "$target" "$tmp"
  mv -Tf "$tmp" "$dest"
}

EXISTING_PID=""
EXISTING_PORT="3000"
if pid_port="$(read_running_pid_port)"; then
  EXISTING_PID="${pid_port%% *}"
  EXISTING_PORT="${pid_port##* }"
fi

check_active_streams "$EXISTING_PORT"
if [[ "$EXISTING_PORT" != "3000" ]]; then
  check_active_streams 3000
fi

if [[ "$DRY_RUN" -eq 1 ]]; then
  echo "[dry-run] Unit source: $UNIT_SRC -> $USER_UNIT_DEST"
  if [[ -n "$BINARY_SRC" ]]; then
    echo "[dry-run] Would stage binary: $BINARY_SRC into ${RELEASES_DIR}/local-*"
    echo "[dry-run] Would flip ${CURRENT_LINK} and ${INSTALL_DIR}/mitsuro"
  else
    echo "[dry-run] Would reuse active managed binary: ${CURRENT_LINK}/mitsuro"
  fi
  echo "[dry-run] Would write marker: ${SYSTEMD_MARKER} (mode 600)"
  if [[ -n "$EXISTING_PID" ]] && kill -0 "$EXISTING_PID" 2>/dev/null; then
    echo "[dry-run] Would stop non-systemd PID ${EXISTING_PID} if active before starting systemd service"
  fi
  echo "[dry-run] Would run: systemctl --user daemon-reload && systemctl --user enable --now mitsuro-serve.service"
  exit 0
fi

mkdir -p "$INSTALL_DIR" "$RELEASES_DIR" "$USER_UNIT_DIR"

if [[ -n "$BINARY_SRC" ]]; then
  RAW_VER="$("$BINARY_SRC" --version 2>/dev/null | awk '{for(i=1;i<=NF;i++) if ($i ~ /^v?[0-9]+\.[0-9]+\.[0-9]+/) {gsub(/^v/, "", $i); print $i; exit}}')"
  VER="${RAW_VER:-custom}"
  TS="$(date -u +%Y%m%dT%H%M%SZ)"
  RELEASE_ID="v${VER}-local-${TS}"
  STAGE_DIR="${RELEASES_DIR}/.${RELEASE_ID}.staging.$$"
  RELEASE_DIR="${RELEASES_DIR}/${RELEASE_ID}"

  mkdir -p "$STAGE_DIR"
  install -m 0755 "$BINARY_SRC" "${STAGE_DIR}/mitsuro"
  if [[ -d "${CURRENT_LINK}" ]]; then
    for extra in "${CURRENT_LINK}"/*; do
      [[ -f "$extra" && -x "$extra" ]] || continue
      base="$(basename -- "$extra")"
      [[ "$base" == "mitsuro" ]] && continue
      install -m 0755 "$extra" "${STAGE_DIR}/${base}"
    done
  fi
  mkdir -p "${STAGE_DIR}/systemd"
  install -m 0444 "$UNIT_SRC" "${STAGE_DIR}/systemd/mitsuro-serve.service"
  chmod 0555 "${STAGE_DIR}/systemd" "$STAGE_DIR"
  mv "$STAGE_DIR" "$RELEASE_DIR"

  atomic_symlink ".mitsuro-releases/${RELEASE_ID}" "$CURRENT_LINK"
  atomic_symlink ".mitsuro-current/mitsuro" "${INSTALL_DIR}/mitsuro"
  echo "Staged release ${RELEASE_ID} -> ${CURRENT_LINK}"
fi

install -m 0644 "$UNIT_SRC" "$USER_UNIT_DEST"

MARKER_TMP="${SYSTEMD_MARKER}.tmp.$$"
(umask 0177 && printf 'managed by %s\n' "$CURRENT_LINK" > "$MARKER_TMP")
mv -f "$MARKER_TMP" "$SYSTEMD_MARKER"
chmod 0600 "$SYSTEMD_MARKER"

SERVICE_WAS_ACTIVE=0
if systemctl --user is-active --quiet mitsuro-serve.service; then
  SERVICE_WAS_ACTIVE=1
fi

if [[ "$SERVICE_WAS_ACTIVE" -eq 0 && -n "$EXISTING_PID" ]] && kill -0 "$EXISTING_PID" 2>/dev/null; then
  echo "Gracefully stopping standalone Mitsuro server (PID ${EXISTING_PID}) before handoff to systemd..."
  kill -TERM "$EXISTING_PID" 2>/dev/null || true
  for _ in $(seq 1 50); do
    if ! kill -0 "$EXISTING_PID" 2>/dev/null; then
      break
    fi
    sleep 0.1
  done
  if kill -0 "$EXISTING_PID" 2>/dev/null; then
    echo "Error: standalone Mitsuro server (PID ${EXISTING_PID}) did not exit within 5s." >&2
    exit 1
  fi
fi

systemctl --user daemon-reload
systemctl --user enable mitsuro-serve.service >/dev/null
if [[ "$SERVICE_WAS_ACTIVE" -eq 1 ]]; then
  systemctl --user restart mitsuro-serve.service
else
  systemctl --user start mitsuro-serve.service
fi

HEALTH_JSON=""
for _ in $(seq 1 30); do
  if HEALTH_JSON="$(curl --fail --silent --max-time 2 http://127.0.0.1:3000/health 2>/dev/null)"; then
    if printf '%s' "$HEALTH_JSON" | grep -q '"status":"ok"'; then
      break
    fi
  fi
  HEALTH_JSON=""
  sleep 0.5
done

if [[ -z "$HEALTH_JSON" ]]; then
  echo "Error: mitsuro-serve.service did not become healthy on http://127.0.0.1:3000/health." >&2
  echo "Inspect logs with: journalctl --user -u mitsuro-serve.service -n 50 --no-pager" >&2
  exit 1
fi

MAIN_PID="$(systemctl --user show -p MainPID --value mitsuro-serve.service 2>/dev/null || true)"
EXE_PATH=""
if [[ -n "$MAIN_PID" && "$MAIN_PID" != "0" && -L "/proc/${MAIN_PID}/exe" ]]; then
  EXE_PATH="$(readlink -f "/proc/${MAIN_PID}/exe" 2>/dev/null || true)"
fi

echo "Persistent Mitsuro server is active:"
echo "  Unit:       mitsuro-serve.service (enabled, active)"
echo "  MainPID:    ${MAIN_PID:-unknown}"
echo "  Executable: ${EXE_PATH:-unknown}"
echo "  Health:     ${HEALTH_JSON}"

if command -v loginctl >/dev/null 2>&1; then
  LINGER="$(loginctl show-user "$USER" -p Linger --value 2>/dev/null || true)"
  if [[ "$LINGER" != "yes" ]]; then
    echo
    echo "Note: systemd user lingering is disabled for '$USER' (server stops on logout/reboot)."
    echo "Enable always-on persistence across reboots with:"
    echo "  sudo loginctl enable-linger $USER"
  fi
fi

if command -v tailscale >/dev/null 2>&1; then
  SERVE_JSON="$(tailscale serve status --json 2>/dev/null || true)"
  if ! printf '%s' "$SERVE_JSON" | grep -q '127\.0\.0\.1:3000\|localhost:3000'; then
    echo
    echo "Note: Tailscale Serve (:8443 -> 127.0.0.1:3000) does not appear active yet."
    echo "Grant non-root Serve permission once and configure HTTPS proxy:"
    echo "  sudo tailscale set --operator=$USER"
    echo "  tailscale serve --bg --https=8443 http://127.0.0.1:3000"
  fi
fi
