# Board "New workspace — field errors" (25:3255 / window 25:3121): a name typed and
# cleared, a location that does not exist.
source "$here/fixtures/10-workspace/open-form.inc"
xdotool mousemove 560 362 click --repeat 3 --delay 80 1
type_text "~/wrk"
click 640 304
type_text "x"
key BackSpace
hover 1000 650
settle 1.5
