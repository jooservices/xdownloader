#!/bin/sh
# Prints a line for every completed or failed download. Needs: curl.
# XDL = engine address, XDL_KEY = API key; XDL_KINDS and XDL_WAIT are optional.
: "${XDL:?set XDL to the engine address}"
: "${XDL_KEY:?set XDL_KEY to an API key}"
KINDS="${XDL_KINDS:-completed,failed}"
WAIT="${XDL_WAIT:-2}"
state=$(mktemp)
trap 'rm -f "$state"' EXIT

handle() {
  # Reads the stream on stdin; keeps the last handled number in $state.
  id=""
  while IFS= read -r line; do
    line=${line%"$(printf '\r')"}
    case "$line" in
      id:*) id=${line#id:}; id=${id# } ;;
      data:*)
        last=$(cat "$state")
        [ -n "$id" ] || continue
        if [ -n "$last" ] && [ "$id" -le "$last" ]; then continue; fi
        data=${line#data:}
        kind=$(printf '%s' "$data" | sed -n 's/.*"kind" *: *"\([a-z]*\)".*/\1/p')
        item=$(printf '%s' "$data" | sed -n 's/.*"id" *: *"\([^"]*\)".*/\1/p')
        code=$(printf '%s' "$data" | sed -n 's/.*"code" *: *"\([^"]*\)".*/\1/p')
        printf '%s %s %s\n' "$kind" "$item" "$code"
        echo "$id" > "$state"
        ;;
      *events.expired*)
        # 410: the number is too old. Read GET /api/v1/downloads, then start again.
        : > "$state"
        echo "expired: read the list again" >&2
        ;;
      "") id="" ;;
    esac
  done
}

while true; do
  last=$(cat "$state")
  if [ -n "$last" ]; then header="Last-Event-ID: $last"; else header="Accept: text/event-stream"; fi
  curl -sSN -H "Authorization: Bearer $XDL_KEY" -H "$header" \
    "$XDL/api/v1/events?kinds=$KINDS" | handle
  sleep "$WAIT"
done
