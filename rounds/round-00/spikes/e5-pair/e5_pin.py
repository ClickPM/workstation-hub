#!/usr/bin/env python3
"""E5 spike: drive Sunshine's pairing API on the Mac (runs ON the Mac).

Never prints PINs, pairing ids or credentials: pairing ids are shown as a
short sha256 tag. The PIN is read from stdin.

  e5_pin.py list
  e5_pin.py clients
  e5_pin.py unpair <uuid>
  e5_pin.py submit --match <client name> --as <name> [--timeout 30]   (PIN on stdin)
  e5_pin.py cancel-all
"""
import hashlib, json, os, ssl, sys, time, base64, urllib.request, urllib.error

BASE = "https://localhost:47990"
CTX = ssl.create_default_context()
CTX.check_hostname = False
CTX.verify_mode = ssl.CERT_NONE  # localhost self-signed Sunshine cert


def auth():
    with open(os.path.expanduser("~/.config/sunshine/ws-admin.cred")) as f:
        user, pw = f.read().split()
    return "Basic " + base64.b64encode(f"{user}:{pw}".encode()).decode()


def call(method, path, body=None):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(BASE + path, data=data, method=method,
                                 headers={"Authorization": auth(), "Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(req, context=CTX, timeout=60) as r:
            return r.status, json.loads(r.read() or b"null")
    except urllib.error.HTTPError as e:
        try:
            return e.code, json.loads(e.read() or b"null")
        except ValueError:
            return e.code, None


def tag(pid):
    return hashlib.sha256(pid.encode()).hexdigest()[:8]


def now():
    return time.strftime("%H:%M:%S") + ("%.3f" % (time.time() % 1))[1:]


def pending():
    st, js = call("GET", "/api/pin")
    return st, (js or {}).get("pairings", [])


def main(argv):
    cmd = argv[1] if len(argv) > 1 else "list"
    if cmd == "list":
        st, ps = pending()
        print(now(), "GET /api/pin", st, [(p["name"], p["address"], tag(p["id"])) for p in ps])
    elif cmd == "clients":
        st, js = call("GET", "/api/clients/list")
        print(now(), "GET /api/clients/list", st, [(c.get("name"), c.get("uuid"), c.get("enabled")) for c in (js or {}).get("named_certs", [])], {k: v for k, v in (js or {}).items() if k != "named_certs"})
    elif cmd == "unpair":
        print(now(), "POST /api/clients/unpair", *call("POST", "/api/clients/unpair", {"uuid": argv[2]}))
    elif cmd == "cancel-all":
        st, ps = pending()
        for p in ps:
            print(now(), "DELETE /api/pin", tag(p["id"]), *call("DELETE", "/api/pin", {"pairing_id": p["id"]}))
    elif cmd == "submit":
        args = dict(zip(argv[2::2], argv[3::2]))
        match, as_name = args["--match"], args["--as"]
        timeout = float(args.get("--timeout", "30"))
        pin = sys.stdin.readline().strip()
        t0 = time.time()
        while True:
            st, ps = pending()
            hits = [p for p in ps if p["name"] == match]
            if len(hits) == 1:
                break
            if len(hits) > 1:
                print(now(), f"REFUSE: {len(hits)} pending sessions named {match!r}", [(p["address"], tag(p["id"])) for p in hits])
                return 3
            if time.time() - t0 > timeout:
                print(now(), f"FAIL: no pending session named {match!r} within {timeout}s; pending={[(p['name'], p['address']) for p in ps]}")
                return 4
            time.sleep(0.25)
        p = hits[0]
        print(now(), f"matched {match!r} from {p['address']} {tag(p['id'])} after {time.time() - t0:.2f}s")
        t1 = time.time()
        st, js = call("POST", "/api/pin", {"pairing_id": p["id"], "pin": pin, "name": as_name})
        print(now(), "POST /api/pin", st, js, f"{time.time() - t1:.2f}s")
        return 0 if st == 200 and (js or {}).get("status") is True else 5
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
