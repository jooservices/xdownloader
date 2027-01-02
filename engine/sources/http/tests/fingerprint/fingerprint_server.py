#!/usr/bin/env python3
"""TLS server of the trial XDWL-152, copied for the test of XDWL-156.

Changes against the copy of the trial (trials/e3-3-6/server/fingerprint_server.py):
  * --port 0 takes a free port; the line "listening 127.0.0.1:PORT" tells which.
  * the file has a Content-Length instead of chunks, so a probe learns its size.
Nothing else is changed: the same hello check, the same log.


It reads the raw ClientHello (MSG_PEEK, before any handshake), computes JA3 and JA4,
and either only records it (no --policy) or refuses clients whose hello does not match
the recorded browser hello (--policy recorded-browser.json). A refused client gets a
fatal TLS alert (handshake_failure) and the connection is closed. An accepted client
gets a streamed body: /file.bin = SIZE bytes in chunked 64 KiB chunks.

Usage: fingerprint_server.py --cert server.pem --key server.key --port 28643
         --log hellos.jsonl [--policy recorded-browser.json] [--size 8388608]
"""
import argparse
import hashlib
import json
import socket
import ssl
import struct
import sys
import threading

GREASE = {0x0A0A + 0x1010 * i for i in range(16)}
EXT_SNI, EXT_GROUPS, EXT_FORMATS, EXT_SIGALGS, EXT_ALPN, EXT_VERSIONS = 0, 10, 11, 13, 16, 43


def peek_client_hello(conn):
    """Return the ClientHello handshake bytes without consuming them."""
    data = b""
    while True:
        data = conn.recv(65536, socket.MSG_PEEK)
        if len(data) >= 5:
            need = 5 + struct.unpack(">H", data[3:5])[0]
            if len(data) >= need:
                return data[5:need]
        if not data:
            raise ValueError("closed before ClientHello")
        threading.Event().wait(0.01)


def u16s(raw):
    return list(struct.unpack(">%dH" % (len(raw) // 2), raw))


def parse_hello(hs):
    if hs[0] != 1:
        raise ValueError("not a ClientHello")
    pos = 4
    legacy = struct.unpack(">H", hs[pos:pos + 2])[0]
    pos += 2 + 32
    pos += 1 + hs[pos]
    clen = struct.unpack(">H", hs[pos:pos + 2])[0]
    ciphers = u16s(hs[pos + 2:pos + 2 + clen])
    pos += 2 + clen
    pos += 1 + hs[pos]
    elen = struct.unpack(">H", hs[pos:pos + 2])[0]
    pos += 2
    end = pos + elen
    exts, body = [], {}
    while pos < end:
        etype, ln = struct.unpack(">HH", hs[pos:pos + 4])
        exts.append(etype)
        body[etype] = hs[pos + 4:pos + 4 + ln]
        pos += 4 + ln
    hello = {"legacy_version": legacy, "ciphers": ciphers, "extensions": exts}
    hello["groups"] = u16s(body[EXT_GROUPS][2:]) if EXT_GROUPS in body else []
    hello["formats"] = list(body[EXT_FORMATS][1:]) if EXT_FORMATS in body else []
    hello["sig_algs"] = u16s(body[EXT_SIGALGS][2:]) if EXT_SIGALGS in body else []
    hello["versions"] = u16s(body[EXT_VERSIONS][1:]) if EXT_VERSIONS in body else []
    alpn, raw = [], body.get(EXT_ALPN, b"")[2:]
    while raw:
        alpn.append(raw[1:1 + raw[0]].decode("ascii", "replace"))
        raw = raw[1 + raw[0]:]
    hello["alpn"] = alpn
    hello["sni"] = EXT_SNI in body and len(body[EXT_SNI]) > 0
    return hello


def clean(values):
    return [v for v in values if v not in GREASE]


def sha12(text):
    return hashlib.sha256(text.encode()).hexdigest()[:12]


def ja3(h):
    parts = [str(h["legacy_version"]), "-".join(map(str, clean(h["ciphers"]))),
             "-".join(map(str, clean(h["extensions"]))), "-".join(map(str, clean(h["groups"]))),
             "-".join(map(str, h["formats"]))]
    text = ",".join(parts)
    return text, hashlib.md5(text.encode()).hexdigest()


def ja4(h):
    versions = clean(h["versions"])
    version = {0x0304: "13", 0x0303: "12"}.get(max(versions) if versions else h["legacy_version"], "00")
    exts = clean(h["extensions"])
    alpn = h["alpn"][0] if h["alpn"] else ""
    a = "t%s%s%02d%02d%s" % (version, "d" if h["sni"] else "i", min(len(clean(h["ciphers"])), 99),
                              min(len(exts), 99), (alpn[0] + alpn[-1]) if alpn else "00")
    b = sha12(",".join("%04x" % c for c in sorted(clean(h["ciphers"]))))
    ext_sorted = ",".join("%04x" % e for e in sorted(e for e in exts if e not in (EXT_SNI, EXT_ALPN)))
    sig = ",".join("%04x" % s for s in clean(h["sig_algs"]))
    c = sha12(ext_sorted + ("_" + sig if sig else ""))
    return "%s_%s_%s" % (a, b, c)


def describe(h):
    text, digest = ja3(h)
    return {"ja3": text, "ja3_md5": digest, "ja4": ja4(h),
            "ciphers": clean(h["ciphers"]), "groups": clean(h["groups"]), "sig_algs": clean(h["sig_algs"]),
            "versions": clean(h["versions"]), "alpn": h["alpn"], "formats": h["formats"],
            "extensions_in_order": clean(h["extensions"]),
            "grease_cipher_first": bool(h["ciphers"]) and h["ciphers"][0] in GREASE,
            "grease_seen": any(v in GREASE for v in h["ciphers"] + h["extensions"] + h["groups"])}


def check(h, policy):
    """Return the list of reasons the hello differs from the recorded browser hello.

    mode "strict": every recorded field must be equal, in the same order.
    mode "core": what every recent Chrome shares: same ciphers in the same order, same ALPN,
    versions and formats; same groups in any order; at least the recorded signature algorithms;
    at least the recorded extensions.
    """
    d = describe(h)
    reasons = []
    core = policy.get("mode") == "core"
    if not d["grease_seen"]:
        reasons.append("no GREASE values")
    for key in ("ciphers", "alpn", "versions", "formats"):
        if d[key] != policy[key]:
            reasons.append("%s differs from the browser" % key)
    if (sorted(d["groups"]) != sorted(policy["groups"])) if core else (d["groups"] != policy["groups"]):
        reasons.append("groups differs from the browser")
    if not set(policy["sig_algs"]) <= set(d["sig_algs"]) if core else d["sig_algs"] != policy["sig_algs"]:
        reasons.append("sig_algs differs from the browser")
    missing = sorted(set(policy["extension_set"]) - set(d["extensions_in_order"]))
    if missing:
        reasons.append("missing extensions %s" % missing)
    return reasons


def serve(conn, ctx, policy, log, lock, size):
    peer = conn.getpeername()
    try:
        hello = parse_hello(peek_client_hello(conn))
    except (ValueError, struct.error, IndexError):
        conn.close()
        return
    record = describe(hello)
    reasons = check(hello, policy) if policy else []
    record.update({"peer_port": peer[1], "verdict": "refused" if reasons else "accepted", "reasons": reasons})
    with lock:
        log.write(json.dumps(record) + "\n")
        log.flush()
    if reasons:
        conn.sendall(b"\x15\x03\x03\x00\x02\x02\x28")  # fatal alert handshake_failure
        conn.close()
        return
    try:
        tls = ctx.wrap_socket(conn, server_side=True)
        tls.recv(65536)  # request head
        tls.sendall(b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\n"
                    b"Content-Length: %d\r\nConnection: close\r\n\r\n" % size)
        chunk, sent = b"\xa5" * 65536, 0
        while sent < size:
            piece = chunk[:min(len(chunk), size - sent)]
            tls.sendall(piece)
            sent += len(piece)
        tls.close()
    except (ssl.SSLError, OSError):
        conn.close()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--cert", required=True)
    ap.add_argument("--key", required=True)
    ap.add_argument("--port", type=int, default=28643)
    ap.add_argument("--log", required=True)
    ap.add_argument("--policy")
    ap.add_argument("--size", type=int, default=8 * 1024 * 1024)
    a = ap.parse_args()
    policy = json.load(open(a.policy)) if a.policy else None
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(a.cert, a.key)
    ctx.set_alpn_protocols(["http/1.1"])
    srv = socket.socket()
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind(("127.0.0.1", a.port))
    srv.listen(16)
    log, lock = open(a.log, "a"), threading.Lock()
    print("listening 127.0.0.1:%d policy=%s" % (srv.getsockname()[1], a.policy), flush=True)
    while True:
        conn, _ = srv.accept()
        threading.Thread(target=serve, args=(conn, ctx, policy, log, lock, a.size), daemon=True).start()


if __name__ == "__main__":
    sys.exit(main())
