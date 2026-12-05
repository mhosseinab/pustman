# Board "History — load error" (21:6437): List orders sent, then the history table
# is renamed away under the running app and a search edit makes the panel re-read it.
click 25 156
click 740 140
key ctrl+Return
settle 3
python3 -I -c 'import sqlite3, sys; sqlite3.connect(sys.argv[1]).execute("ALTER TABLE history RENAME TO history_unreadable")' "$run/config/pustman/pustman.db"
click 133 103
type_text "x"
key BackSpace
settle 1
