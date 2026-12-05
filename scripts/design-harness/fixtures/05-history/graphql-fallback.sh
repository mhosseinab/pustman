# Board "History — reopened GraphQL entry fell back to HTTP" (21:7588): the GQL history
# row's stored request is rewritten to an HTTP POST whose body is not GraphQL JSON (the
# seed cannot produce one), then List orders is sent and the GQL row opened.
python3 -I -c '
import json, sqlite3, sys
db = sqlite3.connect(sys.argv[1])
request = {"type": "http", "id": "01JDESGNHH0000000000000009", "name": "graphql",
           "method": "POST", "url": "{{shop_url}}/graphql",
           "body": {"mode": "raw", "language": "json", "text": "not a graphql body"}}
db.execute("UPDATE history SET request_json = ? WHERE protocol = ?", (json.dumps(request), "graphql"))
db.commit()
' "$run/config/pustman/pustman.db"
click 25 156
click 740 140
key ctrl+Return
settle 3
click 180 247
settle 2
hover 640 640
settle 1
