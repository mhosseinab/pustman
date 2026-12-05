# Sends List orders (the boards show its response), then opens "Request: Set Proxy
# Password" from the command palette and fills the entry name and username.
source "$here/fixtures/11-network-secrets/palette.inc"
click 1195 146
settle 2
open_palette "Set Proxy Password"
click 640 280
type_text "corp-proxy"
click 640 358
type_text "svc-pustman"
click 620 436
