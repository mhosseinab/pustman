# Board "Set certificate passphrase" (26:2357 / window 26:2194): the passphrase typed,
# then shown with the Eye toggle.
source "$here/fixtures/11-network-secrets/palette.inc"
click 1195 146
settle 2
open_palette "Set Certificate Passphrase"
click 640 280
type_text "client-cert"
click 620 400
type_text "correct horse battery"
click 847 400
hover 1000 650
settle 1
