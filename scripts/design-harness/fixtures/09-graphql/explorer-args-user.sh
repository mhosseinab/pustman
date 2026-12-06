# Figma 126:2768: Query user(login) expanded, a value typed for login.
source "$(dirname "${BASH_SOURCE[0]}")/explorer-args-common.inc"
# Replace the query with one the schema answers, so the tree ticks it.
click 900 400
key ctrl+a
type_text "{ user { avatarUrl company name } }"
settle 1
click 389 349
settle 1
click 400 397
click 600 397
type_text '"octocat"'
key Return
settle 1
click 400 397
settle 1
