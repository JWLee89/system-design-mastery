#!/usr/bin/env python3
"""Reference service for the module 12 labs. Python 3 stdlib only; any language works equally well."""
import json, os, secrets, sys, threading, time, urllib.request, urllib.error
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

PORT = int(os.environ.get("PORT", "8001"))
NAME = os.environ.get("NAME", "shop")
VERSION = os.environ.get("VERSION", "2.6")        # 2.7 = the seeded regression (cache key bug)
DEP = os.environ.get("DEP", "")                   # downstream base URL, e.g. http://127.0.0.1:9101
DEP_PATH = os.environ.get("DEP_PATH", "/")        # path called on the downstream
OTLP = os.environ.get("OTLP", "")                 # e.g. http://127.0.0.1:4318 (Jaeger OTLP/HTTP)
DROP_TRACE = os.environ.get("DROP_TRACE") == "1"  # break context propagation on purpose (lab 6)
BUCKETS = [0.005, 0.01, 0.025, 0.05, 0.1, 0.2, 0.3, 0.5, 1.0, 2.5]
LOCK = threading.Lock()
REQS, HIST, DEPS, CACHE, SPANS = {}, {}, {}, {}, []
INFLIGHT = 0
ROUTES = [("GET", "/items/", "/items/:id"), ("POST", "/orders", "/orders"), ("GET", "/chain", "/chain")]
for _, _, r in ROUTES:                      # pre-register every series so rate() works from the first request
    for c in ("2xx", "4xx", "5xx"):
        REQS[(r, c)] = 0
    HIST[r] = [[0] * (len(BUCKETS) + 1), 0.0]

def esc(v): return v.replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n")

def metrics_text():
    o = []
    with LOCK:
        o += ["# HELP http_requests_total Requests served, by route template and status class.", "# TYPE http_requests_total counter"]
        o += [f'http_requests_total{{route="{r}",code="{c}"}} {n}' for (r, c), n in sorted(REQS.items())]
        o += ["# HELP http_request_duration_seconds Request latency in seconds.", "# TYPE http_request_duration_seconds histogram"]
        for r, (cnt, s) in sorted(HIST.items()):
            cum = 0
            for i, b in enumerate(BUCKETS):
                cum += cnt[i]; o.append(f'http_request_duration_seconds_bucket{{route="{r}",le="{b}"}} {cum}')
            cum += cnt[-1]
            o += [f'http_request_duration_seconds_bucket{{route="{r}",le="+Inf"}} {cum}',
                  f'http_request_duration_seconds_sum{{route="{r}"}} {s}',
                  f'http_request_duration_seconds_count{{route="{r}"}} {cum}']
        o += ["# HELP http_in_flight_requests Requests currently being served.", "# TYPE http_in_flight_requests gauge", f"http_in_flight_requests {INFLIGHT}"]
        o += ["# HELP dependency_requests_total Calls to the downstream, by outcome.", "# TYPE dependency_requests_total counter"]
        o += [f'dependency_requests_total{{dep="downstream",outcome="{k}"}} {n}' for k, n in sorted(DEPS.items())]
        o += ["# HELP build_info Build metadata; the value is always 1.", "# TYPE build_info gauge", f'build_info{{version="{esc(VERSION)}",service="{esc(NAME)}"}} 1']
    return "\n".join(o) + "\n"

def span(trace, sid, parent, name, kind, t0, t1, attrs):
    if not OTLP: return
    s = {"traceId": trace, "spanId": sid, "name": name, "kind": kind,
         "startTimeUnixNano": str(t0), "endTimeUnixNano": str(t1),
         "attributes": [{"key": k, "value": {"stringValue": str(v)}} for k, v in attrs.items()]}
    if parent: s["parentSpanId"] = parent
    with LOCK: SPANS.append(s)

def flusher():
    while True:
        time.sleep(1)
        with LOCK: batch, SPANS[:] = SPANS[:], []
        if not batch: continue
        body = {"resourceSpans": [{"resource": {"attributes": [{"key": "service.name", "value": {"stringValue": NAME}}]},
                                   "scopeSpans": [{"spans": batch}]}]}
        try:
            urllib.request.urlopen(urllib.request.Request(OTLP + "/v1/traces", json.dumps(body).encode(),
                                   {"Content-Type": "application/json"}), timeout=2).read()
        except Exception as e: print("otlp export failed:", e, file=sys.stderr)

def call_dep(trace, parent):
    sid = secrets.token_hex(8); t0 = time.time_ns()
    hdr = {} if DROP_TRACE else {"traceparent": f"00-{trace}-{sid}-01"}
    try:
        with urllib.request.urlopen(urllib.request.Request(DEP + DEP_PATH, headers=hdr), timeout=1.0) as r:
            out, code = "ok", r.status
    except urllib.error.HTTPError as e: out, code = "error", e.code
    except Exception: out, code = "timeout", 0
    with LOCK: DEPS[out] = DEPS.get(out, 0) + 1
    span(trace, sid, parent, "GET downstream", 3, t0, time.time_ns(), {"http.status_code": code})
    return out

class H(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def log_message(self, *a): pass
    def do_GET(self): self.handle_any("GET")
    def do_POST(self): self.handle_any("POST")
    def reply(self, code, body, ctype="application/json"):
        b = body.encode(); self.send_response(code)
        self.send_header("Content-Type", ctype); self.send_header("Content-Length", str(len(b)))
        self.send_header("X-Trace-Id", self.trace); self.end_headers(); self.wfile.write(b)
    def handle_any(self, method):
        global INFLIGHT
        if self.path == "/metrics":
            self.trace = "0" * 32; return self.reply(200, metrics_text(), "text/plain; version=0.0.4")
        if self.path == "/health":
            self.trace = "0" * 32; return self.reply(200, "ok", "text/plain")
        n = int(self.headers.get("Content-Length") or 0)
        if n: self.rfile.read(n)
        route = next((r for m, p, r in ROUTES if m == method and (self.path.startswith(p) if p.endswith("/") else self.path.split("?")[0] == p)), None)
        tp = (self.headers.get("traceparent") or "").split("-")
        ok = len(tp) == 4 and len(tp[1]) == 32 and len(tp[2]) == 16
        self.trace, parent = (tp[1], tp[2]) if ok else (secrets.token_hex(16), "")
        sid = secrets.token_hex(8); t0 = time.time_ns(); start = time.perf_counter()
        with LOCK: INFLIGHT += 1
        attrs, code = {}, 200
        try:
            if route is None: code = 404
            elif route == "/items/:id":
                path, _, qs = self.path.partition("?")      # ?ms=N adds N ms of simulated work (labs 2 and 10)
                extra = int(qs[3:]) / 1000 if qs.startswith("ms=") and qs[3:].isdigit() else 0
                time.sleep(0.002 + extra)
                if not path.rsplit("/", 1)[1].isdigit() or int(path.rsplit("/", 1)[1]) > 1000: code = 404
            elif route == "/orders":
                sku = (self.headers.get("X-Sku") or "sku-1")
                key = sku if VERSION != "2.7" else f"{sku}:{time.time_ns()}"   # 2.7 bug: key never repeats
                hit = key in CACHE; attrs["cache.hit"] = hit
                if not hit:
                    time.sleep(0.24 if VERSION == "2.7" else 0.03); CACHE[key] = 1
                    if len(CACHE) > 5000: CACHE.clear()
                if DEP and call_dep(self.trace, sid) != "ok": code = 502
            elif route == "/chain":
                time.sleep(0.005)
                if DEP and call_dep(self.trace, sid) != "ok": code = 502
            self.reply(code, json.dumps({"name": NAME, "version": VERSION, "trace_id": self.trace}))
        finally:
            dur = time.perf_counter() - start
            cls = f"{code // 100}xx"; label = route or "other"
            with LOCK:
                INFLIGHT -= 1
                REQS[(label, cls)] = REQS.get((label, cls), 0) + 1
                h = HIST.setdefault(label, [[0] * (len(BUCKETS) + 1), 0.0])
                h[0][next((i for i, b in enumerate(BUCKETS) if dur <= b), len(BUCKETS))] += 1; h[1] += dur
            span(self.trace, sid, parent, f"{method} {label}", 2, t0, time.time_ns(), {"http.status_code": code, **attrs})
            print(json.dumps({"ts": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), "level": "INFO", "msg": "request",
                              "service": NAME, "version": VERSION, "trace_id": self.trace, "method": method, "route": label,
                              "status": code, "duration_ms": round(dur * 1000, 2), **attrs}), file=sys.stderr, flush=True)

if __name__ == "__main__":
    if OTLP: threading.Thread(target=flusher, daemon=True).start()
    ThreadingHTTPServer.request_queue_size = 512
    ThreadingHTTPServer(("0.0.0.0", PORT), H).serve_forever()
