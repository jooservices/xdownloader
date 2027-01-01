# The files inside a ZIP

`GET /api/v1/downloads/{id}/files` lists the files of a ZIP, also while it is still loading. `PATCH /api/v1/downloads/{id}/files` turns files on or off. Extracting the chosen files is not part of these routes.

## Reading the list

The list comes from the central directory at the end of the ZIP, so the engine reads the last 64 KiB and the directory, and no byte of the packed data. A part that is already on the disk is read from the unfinished file. The end of the file, which a download that goes from the start has not loaded, is asked from the server with the source and lane of the download: about 64 KiB and the size of the directory, far below 1 MB. A list that was read is kept for ten minutes, so a second look sends nothing.

```
curl -H "Authorization: Bearer $XDL_KEY" "$XDL/api/v1/downloads/$ID/files"
```

Each entry has `path`, `size` (unpacked), `selected` (true until the user turns it off), `done` (the part of `size` whose packed bytes are on the disk) and `encrypted`.

| Answer | Code | When |
| --- | --- | --- |
| 422 | `zip.damaged` | the directory is wrong, too big (more than 100 000 entries or 32 MiB), or encrypted |
| 422 | `zip.not_a_zip` | there is no end record, or the size of the download is not known yet |
| 404 | `download.missing` | no download has this id |
| 409 | `source.changed` | the file on the server is not the one that is loading |
| 502 | `source.unreachable` | the end of the file could not be asked from the server |

## Choosing

```
curl -X PATCH -H "Authorization: Bearer $XDL_KEY" -H "Content-Type: application/json" \
  -d '{"paths":["big/two.bin"],"selected":false}' "$XDL/api/v1/downloads/$ID/files"
```

The answer is the new list. A member may choose; a viewer may only read.

- `409 files.fixed`: the download is complete, its choice can no longer change.
- `422 files.none`: `paths` is empty, names a file that is not in the ZIP, or the change would turn off every file.
