# Live event stream for scripts

`GET /api/v1/events` sends what happens in the engine as server-sent events (SSE). A script keeps one connection open and reads lines as they come.

```
curl -N -H "Authorization: Bearer $XDL_KEY" "$XDL/api/v1/events?kinds=completed,failed"
```

`$XDL` is the address of the engine, `$XDL_KEY` is an API key.

## Kinds of events

Choose kinds with `?kinds=` (comma separated). Without it you get all of them.

| Kind        | Means                                         | Fields besides `kind`       |
|-------------|-----------------------------------------------|-----------------------------|
| `completed` | A file is complete                            | `id`, `revision`            |
| `failed`    | A download stopped with a failure             | `id`, `revision`, `failure` |
| `changed`   | A download was changed (state, name, target)  | `id`, `revision`            |
| `removed`   | A download was removed                        | `id`                        |
| `module`    | A module changed (on, off, settings, failure) | `name`, `version`, `subject`, `data` |

`failure` is `{ "code": "...", "values": { ... } }`.

## Messages

Every message has an `event:` line and a `data:` line:

```
id: 41
event: event
data: {"kind":"completed","id":"d_7","revision":9}

event: progress
data: [{"id":"d_8","done":1048576,"size":9437184,"bytes_per_sec":524288,"left_seconds":16}]
```

- `event: event` has an `id:` (the number of the stored event) and one Event in `data:`.
- `event: progress` has no `id:`. It is sent at most 4 times per second and holds the newest numbers. A script that only wants results can ignore it.
- A line that starts with `:` is a comment that keeps the connection open (every 15 seconds). Ignore it.

## Connect again with Last-Event-ID

The connection can end at any time (network, restart of the engine, slow reader). Keep the last `id:` that you handled and send it back:

```
curl -N -H "Authorization: Bearer $XDL_KEY" -H "Last-Event-ID: 41" "$XDL/api/v1/events?kinds=completed,failed"
```

The engine sends every stored event after 41 first, then follows new ones. Nothing is missed. Because a script can see an event twice (for example when it is cut while handling it), compare the number with the last one handled and skip numbers that are not larger.

If the number is older than the engine keeps, the answer is `410 events.expired`. Read the list again with `GET /api/v1/downloads`, then connect without `Last-Event-ID`.

Other answers: `401 access.no_key`, `403 access.denied`.

## Examples

Both examples print one line per `completed` or `failed` event, connect again by themselves after a lost connection, and use `Last-Event-ID`.

- `examples/events/watch.sh` needs `curl`.
- `examples/events/watch.py` needs Python 3 and nothing else.

```
export XDL=http://127.0.0.1:8080   # address of your engine
export XDL_KEY=...                 # an API key
sh examples/events/watch.sh
python3 examples/events/watch.py
```

Output: `completed d_7` or `failed d_9 download.source_gone`.

Set `XDL_KINDS` to change the kinds (default `completed,failed`) and `XDL_WAIT` to change the seconds to wait before connecting again (default 2).
