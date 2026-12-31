#!/usr/bin/env python3
"""Cardinality experiment exporter. USERS=5000 python3 card.py  (BOUNDED=1 drops the user_id label)"""
import os, random
from http.server import BaseHTTPRequestHandler, HTTPServer
USERS, BOUNDED = int(os.environ.get("USERS", "5000")), os.environ.get("BOUNDED") == "1"
LE = [0.005, 0.01, 0.025, 0.05, 0.1, 0.2, 0.3, 0.5, 1.0, 2.5, 5.0]
n = {}
class H(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        out = ["# TYPE lab_request_duration_seconds histogram"]
        for u in range(1 if BOUNDED else USERS):
            lab = 'route="/checkout"' + ('' if BOUNDED else f',user_id="u{u}"')
            n[u] = n.get(u, 0) + random.randint(1, 3) * (USERS if BOUNDED else 1)
            c = n[u]
            for i, b in enumerate(LE): out.append(f'lab_request_duration_seconds_bucket{{{lab},le="{b}"}} {c * (i + 1) // 12}')
            out += [f'lab_request_duration_seconds_bucket{{{lab},le="+Inf"}} {c}',
                    f'lab_request_duration_seconds_sum{{{lab}}} {c * 0.05}', f'lab_request_duration_seconds_count{{{lab}}} {c}']
        b = ("\n".join(out) + "\n").encode()
        self.send_response(200); self.send_header("Content-Length", str(len(b))); self.end_headers(); self.wfile.write(b)
HTTPServer(("0.0.0.0", 8099), H).serve_forever()
