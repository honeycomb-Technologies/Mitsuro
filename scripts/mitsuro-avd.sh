#!/usr/bin/env bash
# Headless Android Virtual Device (AVD) controller for Mitsuro on Honey.
# Keeps all SDK/AVD storage under /mnt/data/SDKs/Android (never ~/.android/avd).
set -euo pipefail

export ANDROID_SDK_ROOT="${ANDROID_SDK_ROOT:-/mnt/data/SDKs/Android/Sdk}"
export ANDROID_HOME="${ANDROID_HOME:-$ANDROID_SDK_ROOT}"
export ANDROID_AVD_HOME="${ANDROID_AVD_HOME:-/mnt/data/SDKs/Android/avd}"
export ANDROID_USER_HOME="${ANDROID_USER_HOME:-$ANDROID_AVD_HOME/.android}"
export JAVA_HOME="${JAVA_HOME:-/home/burgess/.local/share/mise/installs/java/temurin-17.0.21+9}"
mkdir -p "$ANDROID_USER_HOME" 2>/dev/null || true

EMULATOR_BIN="$ANDROID_SDK_ROOT/emulator/emulator"
ADB_BIN="$ANDROID_SDK_ROOT/platform-tools/adb"
AVDMANAGER_BIN="$ANDROID_SDK_ROOT/cmdline-tools/latest/bin/avdmanager"

DEFAULT_AVD="${MITSURO_DEFAULT_AVD:-mitsuro-fold}"
LOG_DIR="${MITSURO_AVD_LOG_DIR:-$ANDROID_AVD_HOME/logs}"

usage() {
  cat <<'EOF'
Usage: mitsuro-avd <command> [args...]

Commands:
  status                       Show KVM readiness, configured AVDs, and running emulators
  start [avd] [--window] [--no-kvm]
                               Boot AVD (default: mitsuro-fold) and wait for Android boot
  stop [serial]                Cleanly shut down running emulator(s)
  install <apk> [package]      Install APK via adb install -r and optionally launch package
  screenshot <out.png> [serial]
                               Capture current screen to PNG via adb screencap
  perf <package> [serial]      Collect gfxinfo frame stats + meminfo for a running package
  logcat [lines] [serial]      Dump recent logcat (default: 120 lines)
  list                         List installed AVDs under ANDROID_AVD_HOME
EOF
}

first_emulator_serial() {
  "$ADB_BIN" devices | awk '$1 ~ /^emulator-/ && $2 == "device" { print $1; exit }'
}

require_serial() {
  local explicit="${1:-}"
  if [[ -n "$explicit" ]]; then
    echo "$explicit"
    return 0
  fi
  local serial
  serial="$(first_emulator_serial || true)"
  if [[ -z "$serial" ]]; then
    echo "Error: no booted Android emulator found. Run 'mitsuro-avd start' first." >&2
    exit 1
  fi
  echo "$serial"
}

cmd_status() {
  echo "ANDROID_SDK_ROOT : $ANDROID_SDK_ROOT"
  echo "ANDROID_AVD_HOME : $ANDROID_AVD_HOME"
  if [[ -e /dev/kvm ]]; then
    if [[ -r /dev/kvm && -w /dev/kvm ]]; then
      echo "KVM acceleration : READY (/dev/kvm read/write)"
    else
      echo "KVM acceleration : BLOCKED (/dev/kvm exists but is not rw for $(whoami); add user to kvm group)"
    fi
  else
    echo "KVM acceleration : DISABLED (/dev/kvm missing — enable SVM Mode in BIOS: Tweaker -> Advanced CPU Settings -> SVM Mode -> Enabled)"
  fi
  echo ""
  echo "Configured AVDs:"
  if [[ -x "$EMULATOR_BIN" ]]; then
    "$EMULATOR_BIN" -list-avds | sed 's/^/  - /' || true
  else
    echo "  (emulator binary not installed at $EMULATOR_BIN)"
  fi
  echo ""
  echo "ADB devices:"
  if [[ -x "$ADB_BIN" ]]; then
    "$ADB_BIN" devices -l | tail -n +2 | sed '/^$/d; s/^/  /'
  else
    echo "  (adb not installed at $ADB_BIN)"
  fi
}

cmd_start() {
  local avd="$DEFAULT_AVD"
  local headless=1
  local allow_no_kvm=0
  local gpu_mode="${MITSURO_AVD_GPU:-auto}"

  while [[ $# -gt 0 ]]; do
    case "$1" in
      --window) headless=0 ;;
      --no-kvm) allow_no_kvm=1 ;;
      --gpu)
        shift
        gpu_mode="${1:-swiftshader_indirect}"
        ;;
      -*)
        echo "Unknown flag: $1" >&2
        exit 2
        ;;
      *)
        avd="$1"
        ;;
    esac
    shift
  done

  if [[ ! -x "$EMULATOR_BIN" ]]; then
    echo "Error: Android emulator not found at $EMULATOR_BIN" >&2
    exit 1
  fi

  if [[ ! -e /dev/kvm && "$allow_no_kvm" -ne 1 ]]; then
    cat >&2 <<'EOF'
Error: /dev/kvm is not available (AMD SVM is disabled in BIOS).
Enable hardware virtualization for full-speed AVD emulation:
  Gigabyte X570 UD BIOS -> Del at boot -> Tweaker -> Advanced CPU Settings -> SVM Mode -> Enabled -> F10 Save.
(Pass --no-kvm only if you intentionally want slow software emulation.)
EOF
    exit 1
  fi

  local existing
  existing="$(first_emulator_serial || true)"
  if [[ -n "$existing" ]]; then
    echo "Emulator already running: $existing"
    exit 0
  fi

  mkdir -p "$LOG_DIR"
  local log_file="$LOG_DIR/${avd}.log"
  local args=(
    -avd "$avd"
    -no-audio
    -no-boot-anim
    -no-snapshot-save
    -gpu "$gpu_mode"
  )
  if [[ "$headless" -eq 1 ]]; then
    args+=(-no-window)
  fi
  if [[ ! -e /dev/kvm ]]; then
    args+=(-accel off)
  fi

  echo "Starting AVD '$avd' (log: $log_file)..."
  nohup "$EMULATOR_BIN" "${args[@]}" >"$log_file" 2>&1 </dev/null &
  local emu_pid=$!
  echo "Emulator PID: $emu_pid"

  local timeout_secs="${MITSURO_AVD_BOOT_TIMEOUT:-180}"
  local elapsed=0
  local serial=""
  while [[ "$elapsed" -lt "$timeout_secs" ]]; do
    if ! kill -0 "$emu_pid" 2>/dev/null; then
      echo "Error: emulator exited early. Tail of $log_file:" >&2
      tail -n 40 "$log_file" >&2 || true
      exit 1
    fi
    serial="$(first_emulator_serial || true)"
    if [[ -n "$serial" ]]; then
      local boot_done
      boot_done="$("$ADB_BIN" -s "$serial" shell getprop sys.boot_completed 2>/dev/null | tr -d '\r\n' || true)"
      if [[ "$boot_done" == "1" ]]; then
        "$ADB_BIN" -s "$serial" shell input keyevent 82 >/dev/null 2>&1 || true
        echo "AVD '$avd' booted cleanly as $serial in ${elapsed}s."
        exit 0
      fi
    fi
    sleep 2
    elapsed=$((elapsed + 2))
  done

  echo "Error: AVD '$avd' did not complete boot within ${timeout_secs}s. Tail of $log_file:" >&2
  tail -n 40 "$log_file" >&2 || true
  exit 1
}

cmd_stop() {
  local explicit="${1:-}"
  if [[ -n "$explicit" ]]; then
    "$ADB_BIN" -s "$explicit" emu kill || true
    echo "Stopped $explicit"
    return 0
  fi
  local found=0
  while IFS= read -r serial; do
    [[ -z "$serial" ]] && continue
    found=1
    "$ADB_BIN" -s "$serial" emu kill || true
    echo "Stopped $serial"
  done < <("$ADB_BIN" devices | awk '$1 ~ /^emulator-/ { print $1 }')
  if [[ "$found" -eq 0 ]]; then
    echo "No running emulators."
  fi
}

cmd_install() {
  local apk="${1:-}"
  local pkg="${2:-}"
  if [[ -z "$apk" || ! -f "$apk" ]]; then
    echo "Usage: mitsuro-avd install <apk-path> [package-name]" >&2
    exit 2
  fi
  local serial
  serial="$(require_serial)"
  echo "Installing $apk onto $serial..."
  "$ADB_BIN" -s "$serial" install -r -d "$apk"
  if [[ -n "$pkg" ]]; then
    echo "Launching $pkg..."
    "$ADB_BIN" -s "$serial" shell monkey -p "$pkg" -c android.intent.category.LAUNCHER 1 >/dev/null
  fi
}

cmd_screenshot() {
  local out="${1:-}"
  local serial
  serial="$(require_serial "${2:-}")"
  if [[ -z "$out" ]]; then
    echo "Usage: mitsuro-avd screenshot <output.png> [serial]" >&2
    exit 2
  fi
  mkdir -p "$(dirname "$out")"
  "$ADB_BIN" -s "$serial" exec-out screencap -p >"$out"
  echo "Saved screenshot to $out"
}

cmd_perf() {
  local pkg="${1:-}"
  if [[ -z "$pkg" ]]; then
    echo "Usage: mitsuro-avd perf <package-name> [serial]" >&2
    exit 2
  fi
  local serial
  serial="$(require_serial "${2:-}")"
  echo "=== Frame Stats ($pkg on $serial) ==="
  "$ADB_BIN" -s "$serial" shell dumpsys gfxinfo "$pkg" | grep -E "Total frames rendered|Janky frames|50th percentile|90th percentile|95th percentile|99th percentile|Number Missed" || true
  echo ""
  echo "=== Memory ($pkg) ==="
  "$ADB_BIN" -s "$serial" shell dumpsys meminfo "$pkg" | grep -E "TOTAL PSS|TOTAL RSS|Native Heap|Dalvik Heap|Graphics|GL mtrack" | head -n 12 || true
}

cmd_logcat() {
  local lines="${1:-120}"
  local serial
  serial="$(require_serial "${2:-}")"
  "$ADB_BIN" -s "$serial" logcat -d -t "$lines"
}

cmd_list() {
  "$EMULATOR_BIN" -list-avds
}

main() {
  local cmd="${1:-status}"
  shift || true
  case "$cmd" in
    status) cmd_status "$@" ;;
    start) cmd_start "$@" ;;
    stop) cmd_stop "$@" ;;
    install) cmd_install "$@" ;;
    screenshot) cmd_screenshot "$@" ;;
    perf) cmd_perf "$@" ;;
    logcat) cmd_logcat "$@" ;;
    list) cmd_list "$@" ;;
    -h|--help|help) usage ;;
    *)
      echo "Unknown command: $cmd" >&2
      usage >&2
      exit 2
      ;;
  esac
}

main "$@"
