#!/usr/bin/env python3
"""Deliberately vulnerable multi-tenant API for the module 13 labs. Python 3 standard library only.

    PORT=8101 python3 vuln_api.py                       # every hole open
    PORT=8101 FIX=idor,enum python3 vuln_api.py         # close some (comma list), or FIX=all
Fixes: idor enum rate mass tenantlimit ssrf replay.  Any language can re-implement the *behavior* in the labs' spec;
this file exists so the exploits have something to hit.  Never expose it beyond localhost.
"""
import hashlib, hmac, ipaddress, json, os, socket, threading, time, urllib.parse, urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

PORT = int(os.environ.get("PORT", "8101"))
FIX = set(filter(None, os.environ.get("FIX", "").split(",")))
if "all" in FIX: FIX = {"idor", "enum", "rate", "mass", "tenantlimit", "ssrf", "replay"}
KEY = b"lab-signing-key-not-a-real-secret"
WHSEC = b"whsec_lab_not_a_real_secret"
SCRYPT_N = int(os.environ.get("SCRYPT_N", str(2 ** 14)))         # 16 MiB with r=8; raise to slow logins down
LOCK = threading.Lock()

def kdf(pw, salt): return hashlib.scrypt(pw.encode(), salt=salt, n=SCRYPT_N, r=8, p=1, maxmem=256 * 1024 * 1024, dklen=32)
USERS = {}
for t, u, pw, role in [("acme", "alice", "correct-horse-1", "admin"), ("acme", "bob", "battery-staple-2", "member"),
                       ("globex", "carol", "tr0ub4dor-3", "admin"), ("globex", "mallory", "hunter2-hunter2", "member")]:
    salt = hashlib.sha256(f"{t}/{u}".encode()).digest()[:16]
    USERS[(t, u)] = {"salt": salt, "hash": kdf(pw, salt), "role": role, "display": u}
DUMMY_SALT = b"d" * 16
INVOICES = {i: {"id": i, "tenant": "acme", "amount_cents": 1000 * i} for i in range(1, 6)}
INVOICES.update({i: {"id": i, "tenant": "globex", "amount_cents": 7000 + i} for i in range(101, 106)})
CREDITS, SEEN_EVENTS = {"acme": 0, "globex": 0}, set()
POOL = threading.BoundedSemaphore(8)        # the shared resource behind /export
INFLIGHT = {}

class Bucket:
    def __init__(self, rate, burst): self.rate, self.burst, self.tok, self.t = rate, burst, burst, time.monotonic()
    def take(self):
        with LOCK:
            now = time.monotonic(); self.tok = min(self.burst, self.tok + (now - self.t) * self.rate); self.t = now
            if self.tok >= 1: self.tok -= 1; return True
            return False
BUCKETS = {}
def allow(key, rate, burst): return BUCKETS.setdefault(key, Bucket(rate, burst)).take()

def mint(tenant, user, role, ttl=900):
    body = f"{tenant}.{user}.{role}.{int(time.time()) + ttl}"
    return body + "." + hmac.new(KEY, body.encode(), hashlib.sha256).hexdigest()
def verify(tok):
    try:
        body, mac = tok.rsplit(".", 1); tenant, user, role, exp = body.split(".")
        if not hmac.compare_digest(hmac.new(KEY, body.encode(), hashlib.sha256).hexdigest(), mac): return None
        return (tenant, user) if int(exp) > time.time() else None
    except Exception: return None

def blocked(host):
    for fam, _, _, _, sa in socket.getaddrinfo(host, None):
        ip = ipaddress.ip_address(sa[0])
        if ip.is_private or ip.is_loopback or ip.is_link_local or ip.is_reserved or ip.is_multicast: return True
    return False
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k): return None

def metadata_server():                       # stands in for a cloud metadata service on a link-local address
    class M(BaseHTTPRequestHandler):
        def log_message(self, *a): pass
        def do_GET(self):
            b = json.dumps({"AccessKeyId": "AKIALAB0000000000000", "SecretAccessKey": "lab-fake-secret", "Token": "lab-fake-token"}).encode()
            self.send_response(200); self.send_header("Content-Length", str(len(b))); self.end_headers(); self.wfile.write(b)
    ThreadingHTTPServer(("127.0.0.1", 9169), M).serve_forever()

class H(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def log_message(self, *a): pass
    def send(self, code, obj, extra=None):
        b = json.dumps(obj).encode(); self.send_response(code); self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(b)))
        for k, v in (extra or {}).items(): self.send_header(k, v)
        self.end_headers(); self.wfile.write(b)
    def body(self):
        n = int(self.headers.get("Content-Length") or 0); return self.rfile.read(n) if n else b""
    def who(self):
        a = self.headers.get("Authorization", ""); p = verify(a[7:]) if a.startswith("Bearer ") else None
        if not p: self.send(401, {"error": "unauthenticated"}); return None
        return p
    def do_GET(self): self.route("GET")
    def do_POST(self): self.route("POST")
    def do_PATCH(self): self.route("PATCH")
    def route(self, m):
        path, _, qs = self.path.partition("?"); raw = self.body() if m != "GET" else b""
        if path == "/health": return self.send(200, {"ok": True})
        if m == "POST" and path == "/login": return self.login(raw)
        if m == "POST" and path == "/webhook": return self.webhook(raw)
        p = self.who()
        if not p: return
        t, u = p
        if m == "GET" and path == "/invoices": return self.send(200, [i for i in INVOICES.values() if i["tenant"] == t])
        if m == "GET" and path.startswith("/invoices/"):
            try: inv = INVOICES.get(int(path.rsplit("/", 1)[1]))
            except ValueError: inv = None
            if "idor" in FIX and (inv is None or inv["tenant"] != t): inv = None
            return self.send(200, inv) if inv else self.send(404, {"error": "not found"})
        if m == "PATCH" and path == "/me":
            try: d = json.loads(raw or b"{}")
            except ValueError: return self.send(400, {"error": "bad json"})
            allowed = {"display"} if "mass" in FIX else set(d)
            USERS[(t, u)].update({k: v for k, v in d.items() if k in allowed and k not in ("salt", "hash")})
            return self.send(200, {"user": u, "role": USERS[(t, u)]["role"], "display": USERS[(t, u)]["display"]})
        if m == "GET" and path == "/admin/users":
            if USERS[(t, u)]["role"] != "admin": return self.send(403, {"error": "forbidden"})
            return self.send(200, [{"user": k[1], "role": v["role"]} for k, v in USERS.items() if k[0] == t])
        if m == "GET" and path == "/credits": return self.send(200, {"tenant": t, "credits": CREDITS[t]})
        if m == "GET" and path == "/export": return self.export(t, qs)
        if m == "POST" and path == "/fetch": return self.fetch(raw)
        return self.send(404, {"error": "no route"})
    def login(self, raw):
        try: d = json.loads(raw); t, u, pw = d["tenant"].lower(), d["user"].lower(), d["password"]
        except Exception: return self.send(400, {"error": "bad request"})
        if "rate" in FIX:
            ip = self.client_address[0]
            if not (allow(f"acct:{t}/{u}", 5 / 60, 5) and allow(f"ip:{ip}", 100 / 60, 100)):    # BEFORE any hashing
                return self.send(429, {"error": "too many attempts"}, {"Retry-After": "12"})
        rec = USERS.get((t, u))
        if rec is None and "enum" not in FIX: return self.send(401, {"error": "unknown user"})
        ok = hmac.compare_digest(kdf(pw, rec["salt"] if rec else DUMMY_SALT), rec["hash"] if rec else b"\0" * 32) and rec is not None
        if ok: return self.send(200, {"token": mint(t, u, rec["role"])})
        return self.send(401, {"error": "invalid credentials" if "enum" in FIX else "bad password"})
    def export(self, t, qs):
        if "tenantlimit" in FIX:
            if not allow(f"rate:{t}", 20, 40): return self.send(429, {"error": "tenant rate limit"}, {"Retry-After": "1"})
            with LOCK:
                if INFLIGHT.get(t, 0) >= 5: return self.send(429, {"error": "tenant concurrency limit"}, {"Retry-After": "1"})
                INFLIGHT[t] = INFLIGHT.get(t, 0) + 1
        try:
            if not POOL.acquire(timeout=3): return self.send(503, {"error": "pool wait timeout"})
            try: time.sleep(0.05)
            finally: POOL.release()
            self.send(200, {"tenant": t, "rows": 1000})
        finally:
            if "tenantlimit" in FIX:
                with LOCK: INFLIGHT[t] -= 1
    def fetch(self, raw):
        try: url = json.loads(raw)["url"]
        except Exception: return self.send(400, {"error": "bad request"})
        try:
            if "ssrf" in FIX:
                pu = urllib.parse.urlparse(url)
                if pu.scheme not in ("http", "https") or not pu.hostname or blocked(pu.hostname):
                    return self.send(400, {"error": "destination not allowed"})
                data = urllib.request.build_opener(NoRedirect).open(url, timeout=3).read(2048)
            else:
                data = urllib.request.urlopen(url, timeout=3).read(2048)
            self.send(200, {"body": data.decode(errors="replace")})
        except Exception as e: self.send(502, {"error": type(e).__name__})
    def webhook(self, raw):
        sig = self.headers.get("X-Signature", "")
        signed = raw
        if "replay" in FIX:
            ts = self.headers.get("X-Timestamp", "0"); signed = ts.encode() + b"." + raw
            if not ts.isdigit() or abs(time.time() - int(ts)) > 300: return self.send(400, {"error": "stale timestamp"})
        if not hmac.compare_digest("sha256=" + hmac.new(WHSEC, signed, hashlib.sha256).hexdigest(), sig):
            return self.send(401, {"error": "bad signature"})
        try: ev = json.loads(raw); t, amt, eid = ev["tenant"], int(ev["amount"]), ev["id"]
        except Exception: return self.send(400, {"error": "bad event"})
        with LOCK:
            if "replay" in FIX and eid in SEEN_EVENTS: return self.send(409, {"error": "duplicate event"})
            SEEN_EVENTS.add(eid); CREDITS[t] = CREDITS.get(t, 0) + amt
        self.send(200, {"ok": True})

if __name__ == "__main__":
    threading.Thread(target=metadata_server, daemon=True).start()
    ThreadingHTTPServer.request_queue_size = 256
    print(f"vuln_api on :{PORT} FIX={sorted(FIX)} scrypt_n={SCRYPT_N}", flush=True)
    ThreadingHTTPServer(("127.0.0.1", PORT), H).serve_forever()
