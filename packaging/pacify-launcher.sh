#!/bin/sh
# Pacify launcher wrapper (Linux packages).
#
# Why this exists: v1.1.0 shipped a binary built on a too-new Ubuntu, so
# the dynamic loader killed it before main() with
# "version `GLIBC_2.43' not found" -- and a desktop-menu launch
# (Terminal=false) showed the user absolutely nothing for an hour.
# This wrapper makes every failure visible and recoverable:
#   * stderr + exit code of every launch go to the startup log
#   * a GUI launch that fails (or hangs before the first frame, e.g.
#     old Intel GL drivers) is retried once with software rendering
#   * a final failure shows an error dialog naming the log file
# Headless subcommands pass straight through (output untouched), but
# their failures are logged too.
set -u

self_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
bin=${PACIFY_BIN:-"$self_dir/pacify-bin"}
state_dir=${XDG_STATE_HOME:-"$HOME/.local/state"}/pacify
log_file=$state_dir/startup.log
mkdir -p "$state_dir" 2>/dev/null || true

log() {
    printf '[%s] pacify-launcher %s\n' "$(date +%s 2>/dev/null || echo 0)" "$*" \
        >>"$log_file" 2>/dev/null || true
}

show_error() {
    msg="Pacify could not start.

$1

Details were written to:
$log_file

Try running 'pacify doctor' in a terminal."
    if command -v zenity >/dev/null 2>&1; then
        zenity --error --title="Pacify" --text="$msg" >/dev/null 2>&1 || true
    elif command -v kdialog >/dev/null 2>&1; then
        kdialog --title "Pacify" --error "$msg" >/dev/null 2>&1 || true
    elif command -v xmessage >/dev/null 2>&1; then
        xmessage -center "$msg" >/dev/null 2>&1 || true
    fi
}

case "${1:-}" in
    --version|version|--help|help|doctor|search|installed|updates|managers)
        "$bin" "$@"
        code=$?
        if [ "$code" -ne 0 ]; then
            log "headless command '$1' exited with code $code"
        fi
        exit "$code"
        ;;
esac

# GUI launch. Watchdog: if the app has not logged its first frame within
# the timeout, assume GL context creation hung (seen on 2010-era Intel
# HD / Ironlake) and retry with software rendering instead of leaving
# an invisible process running forever.
first_frame_timeout=${PACIFY_FIRST_FRAME_TIMEOUT:-25}

run_gui() {
    # $1 = "hardware" or "software"; remaining args go to the app.
    mode=$1
    shift
    log "launching GUI ($mode rendering): $bin $*"
    # Remember log size so the watchdog only accepts a first-frame line
    # written by THIS launch, not a previous one.
    log_size_before=$(wc -c <"$log_file" 2>/dev/null || echo 0)
    err_file=$(mktemp "${TMPDIR:-/tmp}/pacify-launcher.XXXXXX" 2>/dev/null || echo /dev/null)
    # setsid: own process group, so the watchdog can kill the whole
    # tree if GL creation hangs, not just the top process.
    if [ "$mode" = software ]; then
        # LIBGL_ALWAYS_SOFTWARE only: forcing eframe HardwareAcceleration::Off
    # finds no glutin config at all on some Mesa/Xvfb setups, while
    # llvmpipe through the normal path works.
    LIBGL_ALWAYS_SOFTWARE=1 setsid "$bin" "$@" 2>"$err_file" &
    else
        setsid "$bin" "$@" 2>"$err_file" &
    fi
    pid=$!
    waited=0
    hung=0
    while kill -0 "$pid" 2>/dev/null; do
        if tail -c "+$((log_size_before + 1))" "$log_file" 2>/dev/null \
            | grep -q "first frame rendered"; then
            break
        fi
        if [ "$waited" -ge "$first_frame_timeout" ]; then
            hung=1
            log "no first frame after ${first_frame_timeout}s ($mode); killing pid $pid"
            kill -TERM "-$pid" 2>/dev/null || kill "$pid" 2>/dev/null || true
            sleep 2
            kill -9 "-$pid" 2>/dev/null || kill -9 "$pid" 2>/dev/null || true
            break
        fi
        sleep 1
        waited=$((waited + 1))
    done
    wait "$pid" 2>/dev/null
    code=$?
    if [ -s "$err_file" ]; then
        log "stderr ($mode): $(cat "$err_file")"
        cat "$err_file" >&2
    fi
    rm -f "$err_file"
    if [ "$hung" -eq 1 ]; then
        return 124
    fi
    log "GUI ($mode) exited with code $code"
    return "$code"
}

if [ "${PACIFY_SOFTWARE_RENDER:-}" = "1" ] || [ "${LIBGL_ALWAYS_SOFTWARE:-}" = "1" ]; then
    run_gui software "$@"
    code=$?
else
    run_gui hardware "$@"
    code=$?
    if [ "$code" -ne 0 ]; then
        log "hardware launch failed (code $code); retrying with software rendering"
        run_gui software "$@"
        code=$?
    fi
fi

if [ "$code" -ne 0 ]; then
    show_error "The application exited with code $code before opening a window."
fi
exit "$code"
