# Listing the files of a page

`POST /api/v1/resolutions` starts listing the files of a page. `GET /api/v1/resolutions/{id}` reads the answer (kept for one hour). The answer shows `page_url`, the page the files were found on (no user info, no fragment), so a client can find the tab it came from.

## A page the engine fetches

```
curl -X POST -H "Authorization: Bearer $XDL_KEY" -H "Content-Type: application/json" \
  -d '{"links":["https://example.test/downloads"]}' "$XDL/api/v1/resolutions"
```

## A page the browser already has

Files that a page adds with script exist only in the browser. Send the page as the browser has it in `html`, with the address of the page as the one link:

```
curl -X POST -H "Authorization: Bearer $XDL_KEY" -H "Content-Type: application/json" \
  -d '{"links":["https://example.test/downloads"],"html":"<a href=\"/a.zip\">a</a>"}' \
  "$XDL/api/v1/resolutions"
```

- The engine does not fetch the page. It reads the files from `html`, with the link as the base of relative addresses, and asks each file for its size as usual.
- `links` must hold exactly one link when `html` is present, otherwise the answer is `422 link.invalid` with the value `field` = `links`.
- `html` may be at most 5 MB (5 000 000 bytes), the same limit as a page the engine fetches. A larger page is refused with `413 html.too_large`; the same code answers a request body that is far larger than that.
