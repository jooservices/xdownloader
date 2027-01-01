#!/usr/bin/env python3
"""Tiny HTTP server that asks for NTLM and validates it with Samba's `ntlm_auth` (the way Squid does).

GET /ntlm/secret.txt -> 401 + `WWW-Authenticate: NTLM`; then the 3-message NTLM handshake on ONE connection;
then 200 with header `X-Auth-User: DOMAIN\\user` and a fixed body. Throwaway trial code, standard library only.
"""
import base64
import subprocess
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

BODY = b"secret-ntlm-body\n"


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def setup(self):
        super().setup()
        self.helper = None
        self.user = None

    def finish(self):
        if self.helper:
            self.helper.kill()
        super().finish()

    def log_message(self, fmt, *args):
        sys.stderr.write("ntlm_http: " + (fmt % args) + "\n")

    def reply(self, code, headers, body=b""):
        self.send_response(code)
        for k, v in headers:
            self.send_header(k, v)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def ask(self, line):
        self.helper.stdin.write(line.encode() + b"\n")
        self.helper.stdin.flush()
        return self.helper.stdout.readline().decode().strip()

    def do_GET(self):
        self.headers_seen = self.headers.get("Authorization", "")
        if self.user:
            return self.reply(200, [("X-Auth-User", self.user)], BODY)
        auth = self.headers_seen
        if not auth.startswith("NTLM "):
            return self.reply(401, [("WWW-Authenticate", "NTLM")])
        blob = auth[5:].strip()
        try:
            raw = base64.b64decode(blob)
        except Exception:
            return self.reply(400, [("Connection", "close")])
        msg_type = raw[8] if len(raw) > 8 else 0
        if msg_type == 1:
            if self.helper:
                self.helper.kill()
            self.helper = subprocess.Popen(
                ["ntlm_auth", "--helper-protocol=squid-2.5-ntlmssp"],
                stdin=subprocess.PIPE, stdout=subprocess.PIPE)
            out = self.ask("YR " + blob)
            if out.startswith("TT "):
                return self.reply(401, [("WWW-Authenticate", "NTLM " + out.split(" ")[1])])
            return self.reply(401, [("Connection", "close")])
        if msg_type == 3 and self.helper:
            out = self.ask("KK " + blob)
            if out.startswith("AF "):
                self.user = out[3:].strip()
                sys.stderr.write("ntlm_http: accepted " + self.user + "\n")
                return self.reply(200, [("X-Auth-User", self.user)], BODY)
            sys.stderr.write("ntlm_http: refused (" + out[:60] + ")\n")
            return self.reply(401, [("WWW-Authenticate", "NTLM"), ("Connection", "close")])
        return self.reply(401, [("WWW-Authenticate", "NTLM")])


if __name__ == "__main__":
    ThreadingHTTPServer(("0.0.0.0", int(sys.argv[1])), Handler).serve_forever()
