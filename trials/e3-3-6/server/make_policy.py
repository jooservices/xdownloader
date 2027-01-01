#!/usr/bin/env python3
"""Make the recorded-browser policy from the hellos a real browser sent to the server in record mode.

Usage: make_policy.py <record.jsonl> <policy.json> <browser name and version> [core]
Every field that the browser hellos share is kept; the extension set is the extensions that
every recorded hello of the browser contains (some extensions change between connections).
"""
import json
import sys

rows = [json.loads(line) for line in open(sys.argv[1]) if '"grease_seen": true' in line]
if not rows:
    sys.exit("no browser hello with GREASE in the record")
policy = {"browser": sys.argv[3], "hellos_used": len(rows)}
for key in ("ciphers", "groups", "sig_algs", "versions", "alpn", "formats"):
    values = {json.dumps(r[key]) for r in rows}
    if len(values) != 1:
        sys.exit("field %s is not the same in every recorded hello" % key)
    policy[key] = rows[0][key]
policy["extension_set"] = sorted(set.intersection(*[set(r["extensions_in_order"]) for r in rows]))
if len(sys.argv) > 4 and sys.argv[4] == "core":
    # Drop what moves with every Chrome release: the newer extension codes and the newest signature algorithms.
    policy["mode"] = "core"
    policy["extension_set"] = [e for e in policy["extension_set"] if e not in (4832, 17613, 51764)]
    policy["sig_algs"] = [s for s in policy["sig_algs"] if s not in (2308, 2309, 2310)]
else:
    policy["mode"] = "strict"
json.dump(policy, open(sys.argv[2], "w"), indent=2)
print(json.dumps(policy))
