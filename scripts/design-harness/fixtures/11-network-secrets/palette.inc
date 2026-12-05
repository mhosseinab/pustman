# open_palette "<command>": opens the command palette (Ctrl+Shift+P, held as separate
# key-downs), types the command and runs it. Key presses were seen not to register, so
# the open is retried until the palette's input box shows (the strip under the title
# bar changes), and the run until the palette is gone.
strip() { import -window root -crop 400x12+440+32 +repage -format '%[fx:mean]' info:; }
open_palette() {
  local before; before=$(strip)
  for _ in 1 2 3 4 5; do
    click 1000 245
    xdotool keydown ctrl keydown shift key p keyup shift keyup ctrl
    settle 1
    if [ "$(strip)" != "$before" ]; then break; fi
  done
  type_text "$1"
  settle 0.5
  for _ in 1 2 3 4 5; do
    key Return
    settle 1
    if [ "$(strip)" = "$before" ]; then break; fi
  done
}
