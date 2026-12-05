# Board "History — error toasts" (21:8177): List orders sent; the history table is
# renamed away under the app and the POST row's trash clicked -> "could not be deleted";
# then the seeded GQL row (stored in a shape History cannot reopen) is opened -> "could
# not be opened". The toast stack puts the newest at the bottom, as the board draws it.
click 25 156
click 740 140
key ctrl+Return
settle 3
python3 -I -c 'import sqlite3, sys; sqlite3.connect(sys.argv[1]).execute("ALTER TABLE history RENAME TO history_unreadable")' "$run/config/pustman/pustman.db"
hover 180 214
click 268 206
settle 1
click 180 247
settle 1
hover 640 640
settle 1
