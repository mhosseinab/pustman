# Board "Set proxy password — new" (26:650 / window 26:418): a password typed, no saved
# entry yet (the harness keychain holds nothing for corp-proxy).
source "$here/fixtures/11-network-secrets/open-proxy.inc"
type_text "correct-pw1"
hover 1000 650
settle 1
