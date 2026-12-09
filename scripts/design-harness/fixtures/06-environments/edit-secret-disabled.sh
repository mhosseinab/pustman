# List orders sent with `token` disabled in Development: the send stops on the unset
# secret, and "Set token" opens Development on the disabled row, which warns in a toast.
# TABS=0 so List orders opens from its file, Authorization header on.
source "$here/fixtures/04-collections/expand.inc"
click 150 205
settle 1
# The variable line's "Set it…" for {{token}}.
click 592 280
# Inside the toast's five seconds.
settle 1
