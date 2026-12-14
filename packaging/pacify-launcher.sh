#!/bin/sh
# Pacify launcher wrapper (Linux packages).
#
# v1.1.1 lesson: the window could be created (llvmpipe, "first frame"
# logged) yet never seen, while every extra click stacked another
# software-rendered process and chugged a 2-core Pentium. So:
#   * single instance via flock -- a second launch focuses the existing
#     window and exits instead of stacking processes
#   * per-launch alive marker (GL alive / first frame) for the watchdog,
#     no racing the shared startup log
#   * hardware first, with a generous watchdog: a slow-but-alive GL
#     launch is never killed into software rendering
#   * software retry only when no alive marker appeared at all
#   * stderr/exit/dialog on final failure (never die invisibly)
# Headless subcommands pass straight through, before the lock.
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

# --- Single instance ---------------------------------------------------
lock_file=$state_dir/gui.lock
exec 9>"$lock_file" 2>/dev/null || true
if command -v flock >/dev/null 2>&1; then
    if ! flock -n 9; then
        log "another Pacify GUI is already running; focusing it and exiting"
        if command -v wmctrl >/dev/null 2>&1; then
            wmctrl -a Pacify >/dev/null 2>&1 || true
        elif command -v xdotool >/dev/null 2>&1; then
            xdotool search --name '^Pacify$' windowactivate >/dev/null 2>&1 || true
        fi
        exit 0
    fi
    # Lock fd 9 stays open (held) for the life of this launcher, which
    # waits on the GUI child below.
fi

# Generous: slow hardware GL on 2010 Intel must not be killed into
# llvmpipe. The alive marker (GL context created) also counts as alive.
first_frame_timeout=${PACIFY_FIRST_FRAME_TIMEOUT:-45}
marker_file=$state_dir/launch-$$.marker
rm -f "$marker_file" 2>/dev/null || true
trap 'rm -f "$marker_file"' EXIT INT TERM

run_gui() {
    # $1 = "hardware" or "software"; remaining args go to the app.
    mode=$1
    shift
    rm -f "$marker_file" 2>/dev/null || true
    log "launching GUI ($mode rendering): $bin $* DISPLAY=${DISPLAY:-} WAYLAND_DISPLAY=${WAYLAND_DISPLAY:-} LIBGL_ALWAYS_SOFTWARE=${LIBGL_ALWAYS_SOFTWARE:-} PACIFY_SOFTWARE_RENDER=${PACIFY_SOFTWARE_RENDER:-} marker=$marker_file"
    err_file=$(mktemp "${TMPDIR:-/tmp}/pacify-launcher.XXXXXX" 2>/dev/null || echo /dev/null)
    # setsid: own process group, so the watchdog can kill the whole tree.
    if [ "$mode" = software ]; then
        # LIBGL_ALWAYS_SOFTWARE (llvmpipe through the normal path) plus
        # PACIFY_SOFTWARE_RENDER so the app itself drops shadows,
        # animations and repaint rate. Forcing eframe
        # HardwareAcceleration::Off finds no glutin config on some
        # Mesa setups, so the app does not use it on this path.
        LIBGL_ALWAYS_SOFTWARE=1 PACIFY_SOFTWARE_RENDER=1 \
            PACIFY_LAUNCH_MARKER="$marker_file" \
            setsid "$bin" "$@" 2>"$err_file" &
    else
        PACIFY_LAUNCH_MARKER="$marker_file" \
            setsid "$bin" "$@" 2>"$err_file" &
    fi
    pid=$!
    waited=0
    hung=0
    alive=0
    while kill -0 "$pid" 2>/dev/null; do
        if [ -s "$marker_file" ]; then
            alive=1
            break
        fi
        if [ "$waited" -ge "$first_frame_timeout" ]; then
            hung=1
            log "no GL/first-frame marker after ${first_frame_timeout}s ($mode); killing process group $pid"
            kill -TERM "-$pid" 2>/dev/null || kill "$pid" 2>/dev/null || true
            # Verify the whole group is really gone before any retry.
            n=0
            while kill -0 "-$pid" 2>/dev/null && [ "$n" -lt 5 ]; do
                sleep 1
                n=$((n + 1))
            done
            if kill -0 "-$pid" 2>/dev/null; then
                kill -9 "-$pid" 2>/dev/null || kill -9 "$pid" 2>/dev/null || true
                n=0
                while kill -0 "-$pid" 2>/dev/null && [ "$n" -lt 5 ]; do
                    sleep 1
                    n=$((n + 1))
                done
            fi
            if kill -0 "-$pid" 2>/dev/null; then
                log "WARNING: process group $pid still alive after SIGKILL"
            else
                log "process group $pid confirmed dead"
            fi
            break
        fi
        sleep 1
        waited=$((waited + 1))
    done
    wait "$pid" 2>/dev/null
    code=$?
    if [ -s "$marker_file" ]; then
        alive=1
    fi
    if [ -s "$err_file" ]; then
        log "stderr ($mode): $(cat "$err_file")"
        cat "$err_file" >&2
    fi
    rm -f "$err_file"
    log "GUI ($mode) exited with code $code alive_marker=$alive hung=$hung"
    if [ "$hung" -eq 1 ]; then
        return 124
    fi
    # Signal the caller via a global: retrying in software only makes
    # sense if the window never came alive at all.
    GUI_ALIVE=$alive
    return "$code"
}

GUI_ALIVE=0
if [ "${PACIFY_SOFTWARE_RENDER:-}" = "1" ] || [ "${LIBGL_ALWAYS_SOFTWARE:-}" = "1" ]; then
    run_gui software "$@"
    code=$?
else
    run_gui hardware "$@"
    code=$?
    if [ "$code" -ne 0 ] && [ "$GUI_ALIVE" -eq 0 ]; then
        log "hardware launch never came alive (code $code); retrying with software rendering"
        run_gui software "$@"
        code=$?
    elif [ "$code" -ne 0 ]; then
        log "GUI exited nonzero after coming alive; not retrying (would stack a second window)"
    fi
fi

if [ "$code" -ne 0 ]; then
    show_error "The application exited with code $code before opening a window."
fi
exit "$code"
