#!/usr/bin/env python3
"""Prints a line for every completed or failed download. Needs only Python 3.

XDL = engine address, XDL_KEY = API key; XDL_KINDS and XDL_WAIT are optional.
"""
import json
import os
import sys
import time
import urllib.error
import urllib.request


def lines(response):
    for raw in response:
        yield raw.decode("utf-8").rstrip("\r\n")


def messages(response):
    """Yield (id, data) for every event message; skips comments and progress."""
    event_id, event, data = None, "message", []
    for line in lines(response):
        if line == "":
            if data and event == "event":
                yield event_id, json.loads("\n".join(data))
            event_id, event, data = None, "message", []
        elif line.startswith("id:"):
            event_id = int(line[3:].strip())
        elif line.startswith("event:"):
            event = line[6:].strip()
        elif line.startswith("data:"):
            data.append(line[5:].lstrip())


def watch(base, key, kinds, state):
    """One connection. state["last"] keeps the last handled number."""
    last = state["last"]
    request = urllib.request.Request(f"{base}/api/v1/events?kinds={kinds}")
    request.add_header("Authorization", f"Bearer {key}")
    if last is not None:
        request.add_header("Last-Event-ID", str(last))
    with urllib.request.urlopen(request) as response:
        for event_id, event in messages(response):
            if last is not None and event_id <= last:
                continue
            code = (event.get("failure") or {}).get("code", "")
            print(f"{event['kind']} {event.get('id', '')} {code}".rstrip(), flush=True)
            last = state["last"] = event_id


def main():
    base = os.environ["XDL"]
    key = os.environ["XDL_KEY"]
    kinds = os.environ.get("XDL_KINDS", "completed,failed")
    wait = float(os.environ.get("XDL_WAIT", "2"))
    state = {"last": None}
    while True:
        try:
            watch(base, key, kinds, state)
        except urllib.error.HTTPError as error:
            if error.code == 410:
                # The number is too old: read GET /api/v1/downloads, then start again.
                print("expired: read the list again", file=sys.stderr)
                state["last"] = None
            else:
                raise
        except (urllib.error.URLError, OSError, ValueError) as error:
            print(f"connection lost: {error}", file=sys.stderr)
        time.sleep(wait)


if __name__ == "__main__":
    main()
