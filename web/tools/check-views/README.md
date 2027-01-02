# check-views

`node web/tools/check-views.mjs [V13 V15 ...]` opens each view at six sizes (see `configs`) and prints one line per fault: view, size, theme, language and what is wrong. Exit 0 ok, 1 a fault, 2 a wrong call.

Checks: picture (Playwright `toHaveScreenshot`, `maxDiffPixelRatio` 0.01), axe WCAG 2.2 AA, sideways scroll, cut text, touch areas of 44 px on phones, visible focus, fonts loaded, no request outside the app.

- `views.json`: view code to address. A new view adds one line. A view of the extension (V65, V66, V67 and V69: the popups and the button over a video) has `"host": "extension"`: it opens in the preview build of the extension (`npm run preview -w @xdownloader/extension`, started on its own port, with the sample data of `web/extension/entrypoints/popup-preview-chrome.ts`) and gets the same checks at the same sizes.
- Pictures: `docs/design/V13-desktop.png`, `-desktop-dark`, `-phone`, `-phone-dark` (whole page; the scale is read from the width of the picture file: 1440 css px drawn 2880 wide is scale 2, drawn 1440 wide is scale 1, and the browser opens at that scale). A size without a picture file, for example a missing `-phone-dark`, is only noted.
- Without `--url` the app starts with the sample data: `npm run dev -w @xdownloader/app-web -- --mode sample`.
