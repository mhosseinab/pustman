#!/usr/bin/env python3
"""Canned HTTPS responses for the design harness. Serves the hosts the fixture
environment points at (api.dev.orbit.example, shop.dev.orbit.example) on 127.0.0.1:443
with a certificate signed by the harness CA. Routes live in ROUTES; add one per board
that needs a response. Deterministic: no clocks, no randomness."""
import http.server, json, os, ssl, sys

# The Explorer boards (Figma 126:3714) browse a schema; an introspection query to
# /graphql gets this one instead of the Product query's data.
with open(os.path.join(os.path.dirname(os.path.abspath(__file__)),
                       "fixtures", "09-graphql", "explorer-schema.json"), encoding="utf-8") as schema:
    EXPLORER_SCHEMA = schema.read()

ORDERS = {
    "data": [
        {"id": "ord_1042", "status": "processing", "amount_minor": 12400, "currency": "EUR",
         "gift": False, "coupon": None, "customer": {"id": "cus_081", "name": "Demo customer A"}},
        {"id": "ord_1043"},
    ],
    "next_cursor": "c_9f2",
}

# Board 20:6509 (Response 200 OK) and its Headers pane 20:3542: 1432 bytes, eight headers
# in this order. The board's body ends in an elided `{ "id": "ord_1043", ... }` line no JSON
# can produce; trailing whitespace pads the real JSON to the board's byte count (a
# pretty-printed view does not show it).
ORDERS_BODY = json.dumps(ORDERS, indent=2)
ORDERS_BODY += " " * max(0, 1432 - len(ORDERS_BODY.encode()))
ORDERS_HEADERS = [
    ("content-type", "application/json; charset=utf-8"),
    ("content-length", str(len(ORDERS_BODY.encode()))),
    ("date", "Thu, 03 Dec 2026 10:41:02 GMT"),
    ("cache-control", "no-store"),
    ("x-request-id", "req_7f3a91c2"),
    ("x-ratelimit-remaining", "4987"),
    ("vary", "Accept-Encoding"),
    # The board's value, its ellipsis included; written as raw UTF-8 (see _serve).
    ("set-cookie", "session=\u2026; Path=/; HttpOnly; Secure; SameSite=Lax"),
]

ROUTES = {
    ("GET", "/v1/orders"): (200, ORDERS_HEADERS, ORDERS_BODY),
    ("GET", "/v1/health"): (200, {"Content-Type": "application/json"}, '{"ok": true}'),
    ("POST", "/graphql"): (200, {"Content-Type": "application/json"},
                           json.dumps({"data": {"product": {"id": "sku-1042", "title": "Demo product"}}})),
}

class Handler(http.server.BaseHTTPRequestHandler):
    def _serve(self):
        length = int(self.headers.get("Content-Length") or 0)
        request_body = self.rfile.read(length) if length else b""
        status, headers, body = ROUTES.get((self.command, self.path.split("?")[0]),
                                           (404, {"Content-Type": "text/plain"}, "no fixture route"))
        if self.path.split("?")[0] == "/graphql" and b"__schema" in request_body:
            status, headers, body = 200, {"Content-Type": "application/json"}, EXPLORER_SCHEMA
        data = body.encode()
        if isinstance(headers, list):
            # A board's exact header list: no automatic Server/Date, nothing added, and
            # values written as UTF-8 bytes (send_header insists on latin-1).
            self.send_response_only(status)
            for key, value in headers:
                self._headers_buffer.append(f"{key}: {value}\r\n".encode())
        else:
            self.send_response(status)
            for key, value in headers.items():
                self.send_header(key, value)
            self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
    do_GET = do_POST = do_PUT = do_PATCH = do_DELETE = _serve
    def log_message(self, *args):
        pass

if __name__ == "__main__":
    cert, key = sys.argv[1], sys.argv[2]
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 443), Handler)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(cert, key)
    server.socket = context.wrap_socket(server.socket, server_side=True)
    server.serve_forever()
