# "+" > WebSocket opens a tab with no window manager (no
# windowfocus), and its URL variable shows on the variable line with the environment.
settle 2
click 643 63
settle 0.5
click 668 146
settle 2
type_text "wss://{{base_url}}/ws"
settle 1.5
