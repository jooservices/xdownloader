# check-views

`node web/tools/check-views.mjs [V13 V15 ...]` opens each view at six sizes (see `configs`) and prints one line per fault: view, size, theme, language and what is wrong. Exit 0 ok, 1 a fault, 2 a wrong call.

Checks: picture (Playwright `toHaveScreenshot`, `maxDiffPixelRatio` 0.01), axe WCAG 2.2 AA, sideways scroll, cut text, touch areas of 44 px on phones, visible focus, fonts loaded, no request outside the app.

- `views.json`: view code to address. A new view adds one line.
- Pictures: `docs/design/V13-desktop.png`, `-desktop-dark`, `-phone`, `-phone-dark` (css pixels, scale 1). A size without a picture file is only noted.
- Without `--url` the app starts with the sample data: `npm run dev -w @xdownloader/app-web -- --mode sample`.
