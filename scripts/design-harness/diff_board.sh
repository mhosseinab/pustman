#!/usr/bin/env bash
# diff_board.sh <page>/<board-slug>
# Compares the app capture with the Figma export of the same board.
#   reference: design-ref/<page>/<board-slug>.figma.png  (1280x800 1x export of the board's
#              window frame; export it with the Figma MCP get_screenshot and save it there)
#   writes:    target/design-harness/capture/<page>/<board-slug>.{app,diff}.png
# Exit 0 when the mismatch is within tolerance, 1 above it, 2 on a setup error.
# Tolerance: per-pixel fuzz absorbs text anti-aliasing only; any geometry, colour or position
# change moves whole runs of pixels and exceeds MAX_PERCENT.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
out="${DESIGN_HARNESS_DIR:-$repo/target/design-harness}"
fixture="$1"
reference="$repo/design-ref/${fixture}.figma.png"
[ -f "$reference" ] || { echo "missing reference $reference" >&2; exit 2; }
app="$out/capture/${fixture}.app.png"; diff="$out/capture/${fixture}.diff.png"
"$here/run_fixture.sh" "$fixture" "$app" >/dev/null
size=$(identify -format "%wx%h" "$reference")
[ "$size" = "1280x800" ] || { echo "reference is $size, expected 1280x800 at 1x" >&2; exit 2; }
cp "$reference" "$out/capture/${fixture}.figma.png"
# Optional fixtures/<page>/<slug>.mask: one "x y w h" per line, painted out of both images.
# Only for values that change per run (timings, sizes): list each with a reason comment.
mask="$here/fixtures/${fixture}.mask"
if [ -f "$mask" ]; then
  draw=$(grep -v '^#' "$mask" | awk 'NF==4{printf "rectangle %d,%d %d,%d ", $1,$2,$1+$3-1,$2+$4-1}')
  for image in "$reference" "$app"; do
    convert "$image" -fill magenta -draw "$draw" "$out/capture/${fixture}.$(basename "$image" .png).masked.png"
  done
  reference="$out/capture/${fixture}.$(basename "$reference" .png).masked.png"
  app="$out/capture/${fixture}.$(basename "$app" .png).masked.png"
fi
pixels=$(compare -metric AE -fuzz "${FUZZ:-12%}" "$reference" "$app" "$diff" 2>&1 >/dev/null | awk '{print $1}') || true
percent=$(awk -v p="$pixels" 'BEGIN{printf "%.3f", p*100/(1280*800)}')
max="${MAX_PERCENT:-0.30}"
echo "$fixture mismatch=${percent}% (max ${max}%) diff=$diff"
awk -v a="$percent" -v b="$max" 'BEGIN{exit !(a<=b)}'
