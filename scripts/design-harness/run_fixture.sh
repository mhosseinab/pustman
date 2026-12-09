#!/usr/bin/env bash
# run_fixture.sh <page>/<board-slug> [out.png]
# Fresh config + seeded workspace, fixed clock 2026-12-03 10:00 UTC, 1280x800 at 1x under
# Xvfb (SCALE=2 for 2560x1600 at device scale 2; steps keep 1x coordinates), then the
# board's steps file (fixtures/<page>/<board-slug>.sh, sourced, with the
# helpers below), then a capture of the window.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
out="${DESIGN_HARNESS_DIR:-$repo/target/design-harness}"
# One CA per machine: the mock on :443 is shared by every checkout, so all must trust the same CA.
ca=/var/tmp/pustman-design-harness-ca
fixture="$1"; png="${2:-$out/capture/${fixture}.app.png}"
steps="$here/fixtures/${fixture}.sh"
[ -f "$steps" ] || { echo "no fixture steps: $steps" >&2; exit 2; }
display=":$(( 90 + RANDOM % 9 ))"
run="$(mktemp -d /tmp/pustman-fixture.XXXXXX)"
mkdir -p "$(dirname "$png")"
cleanup() { kill ${app_pid:-} ${mock_pid:-} ${x_pid:-} 2>/dev/null || true; rm -rf "$run"; }
trap cleanup EXIT

# Optional fixtures/<page>/<slug>.env sets SEED (default | empty | readonly | recent-broken
# | noenv = the default workspace with zero environments | problems = the default workspace
# plus two collection files the tree shows as problem rows | disabled-secret = the default
# workspace with `token` disabled in Development and List orders' Authorization header on),
# TABS (1 = restore List orders,
# Create order, Product query; 0 = none) and THEME (dark | light; an exported THEME is the
# default, the .env wins).
SEED=default; TABS=1; SCALE="${SCALE:-1}"
[ -f "$here/fixtures/${fixture}.env" ] && source "$here/fixtures/${fixture}.env"
mkdir -p "$run/config/pustman"
if [ "$SEED" != empty ]; then
  DESIGN_FIXTURE_ENVIRONMENTS="$([ "$SEED" = noenv ] && echo 0 || echo 1)" \
  DESIGN_FIXTURE_TABS="$TABS" "$repo/target/debug/design_fixture" "$run/home/work/commerce-api" "$run/config/pustman"
fi
if [ "$SEED" = readonly ]; then
  # A greater format major opens the workspace read-only (workspace_store FORMAT_VERSION).
  sed -i 's/"format_version": "1.0"/"format_version": "2.0"/' "$run/home/work/commerce-api/pustman.json"
fi
if [ "$SEED" = problems ]; then
  # A file left mid-merge and one that is not JSON: each becomes a problem row in the tree.
  collection_dir="$(dirname "$(grep -rl '"List orders"' "$run/home/work/commerce-api" | head -1)")"
  printf '{\n<<<<<<< HEAD\n  "name": "Refund order"\n=======\n  "name": "Refund an order"\n>>>>>>> theirs\n}\n' \
    > "$collection_dir/refund-order.request.json"
  printf '{ "name": "Cancel order", ' > "$collection_dir/cancel-order-with-a-long-file-name.request.json"
fi
if [ "$SEED" = disabled-secret ]; then
  python3 -I - "$run/home/work/commerce-api" <<'PY'
import json, pathlib, sys
for path in pathlib.Path(sys.argv[1]).rglob("*.json"):
    data = json.loads(path.read_text())
    if data.get("name") == "Development":
        for variable in data.get("variables", []):
            if variable.get("key") == "token":
                variable["enabled"] = False
    elif data.get("name") == "List orders":
        for header in data.get("request", data).get("headers", []):
            if header.get("key") == "Authorization":
                header["enabled"] = True
    else:
        continue
    path.write_text(json.dumps(data, indent=2) + "\n")
PY
fi
if [ "$SEED" = recent-broken ]; then
  # A store the app cannot read: the recent list reports its read failure.
  printf 'not a database' > "$run/config/pustman/pustman.db"
fi
# Boards show branch "main" with 2 changes: a fixture repo outside this checkout.
mkdir -p "$run/home/work/commerce-api"
git -C "$run/home/work/commerce-api" init -q -b main
git -C "$run/home/work/commerce-api" -c user.name=fixture -c user.email=fixture@example.invalid add -A
git -C "$run/home/work/commerce-api" -c user.name=fixture -c user.email=fixture@example.invalid commit -q --allow-empty -m fixture
printf "notes\n" > "$run/home/work/commerce-api/NOTES.md"; printf "todo\n" > "$run/home/work/commerce-api/TODO.md"
cat > "$run/config/pustman/settings.json" <<JSON
{ "theme": "${THEME:-dark}", "network": { "ca_bundle_path": "$ca/ca.pem" } }
JSON
pgrep -f "mock_server.py" >/dev/null || { python3 "$here/mock_server.py" "$ca/leaf.pem" "$ca/leaf.key" & mock_pid=$!; }
width=$((1280 * SCALE)); height=$((800 * SCALE))
Xvfb "$display" -screen 0 "${width}x${height}x24" -nolisten tcp >/dev/null 2>&1 & x_pid=$!
sleep 1
export DISPLAY="$display"
env -u HTTPS_PROXY -u HTTP_PROXY -u https_proxy -u http_proxy \
  GPUI_X11_SCALE_FACTOR="$SCALE" HOME="$run/home" XDG_CONFIG_HOME="$run/config" TZ=UTC \
  faketime -f "@2026-12-03 10:00:00" "$repo/target/debug/pustman" >"$run/app.log" 2>&1 & app_pid=$!

# Helpers for steps files.
wait_window() { for _ in $(seq 1 100); do xdotool search --name Pustman >/dev/null 2>&1 && return 0; sleep 0.2; done; echo "window never appeared" >&2; return 1; }
key() { xdotool key --clearmodifiers "$@"; sleep 0.3; }
type_text() { xdotool type --delay 20 "$1"; sleep 0.3; }
click() { xdotool mousemove $(($1 * SCALE)) $(($2 * SCALE)) click 1; sleep 0.3; }
hover() { xdotool mousemove $(($1 * SCALE)) $(($2 * SCALE)); sleep 0.4; }
settle() { sleep "${1:-1.5}"; }

wait_window
settle 3
# Without a window manager the window can land a few pixels off the origin (seen: x=2),
# which shifts every capture against the 1280x800 board; pin it to 0,0.
for window in $(xdotool search --name Pustman 2>/dev/null); do
  xdotool windowmove "$window" 0 0 2>/dev/null || true
done
settle 0.5
# shellcheck source=/dev/null
source "$steps"
# A steps file that sets KEEP_POINTER=1 captures a hover state, so the pointer stays put.
if [ "${KEEP_POINTER:-0}" != 1 ]; then
  xdotool mousemove $((width - 1)) $((height - 1)) 2>/dev/null || true
fi
import -window root -crop "${width}x${height}+0+0" "$png"
echo "$png"
