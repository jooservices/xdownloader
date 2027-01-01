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

## Previewing resolved images

`GET /api/v1/resolutions/{id}/entries/{n}/preview` serves a same-origin preview for entry `n` (0-based index in `items`) of resolution `id`:

- Fetches only the resolved address of that entry over the same lane, proxy and header rules as the resolution itself (never a free URL; cross-origin private addresses and cross-origin cookies are refused).
- Refuses unknown resolutions with `404 resolution.missing`, unknown or invalid indices with `404 resolution.entry_missing`, non-image entries or non-image / SVG upstream responses with `409 resolution.not_image`, and images larger than 5 MB with `413 preview.too_large`.
- Answers with the sanitized `image/*` content type, `X-Content-Type-Options: nosniff`, `Content-Security-Policy: default-src 'none'; sandbox`, and `Cache-Control: private, max-age=300`.

## Scan again after scrolling (V24)

"Quét lại, cuộn hết trang" in V24 asks the browser extension to scan the page again:

1. V24 posts a `rescan-resolution` message with the `page_url` of the resolution to its own window. Only the content script of the extension hears it, and only on a page of the engine the extension is connected to; a message on any other origin is ignored and nothing is sent.
2. The background finds the tab whose address is `page_url` (the fragment is ignored; the tab the user looks at wins). It needs the optional host permission for the page; without it, or when the tab is closed, nothing happens.
3. The tab is scrolled to the bottom again and again until its height stops growing (there is no time limit; a page that never ends is out of scope), then put back where the user left it.
4. The HTML of the tab is sent with `POST /resolutions` as described above, and V24 opens on the new resolution.

## From the context menu of the browser extension

The menu of the right mouse button sends its links with `POST /resolutions` and opens V24 (`/downloads/add/files?id=…`) on the answer:

| Entry | Links sent |
|---|---|
| Tải link này / Tải ảnh này | the one link or image address, with the browser headers of the page (`Referer`, and cookies only with the cookie permission) |
| Tải link trong phần chọn | the anchors and the written `http(s)` addresses of the marked text, each once (no headers) |
| Tải mọi link trên trang | the address of the page as `links` and the page as the browser has it as `html`; the address alone when the tab cannot be read |
| Tải link từ mọi tab | the address of every open `http(s)` tab, each once; private windows only from a private window |

An empty list is not sent; the tab shows "Không có link nào trong phần chọn" (selection) or "Không có link nào để tải". The entry for all tabs needs the optional `tabs` permission: it is checked with `permissions.contains` and asked for inside the click when missing.
