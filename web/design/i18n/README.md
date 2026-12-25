# i18n: Vietnamese and English texts

- `vi.json` is the source; `en.json` must have the same keys. `tools/gates/web.sh` (step 4/5) names every key that is missing in either file and ends with 1.
- `useText()` returns `(key, values?) => string` for the current language. Values fill `{name}` holes.
- `LanguageProvider` belongs to the app layer (`web/app-web`). It is set from `Preferences.language` and wraps the whole app. Without a provider the language is Vietnamese. This package only exports it; `useText()` reads from it. Changing the language re-renders, so no page is loaded.
- `bytes(n, lang)` always shows MB (1 MB = 1,000,000 bytes): one decimal below 1000 MB, none from 1000 MB on. Vietnamese: `41,8 MB`, `1.284 MB`. English: `41.8 MB`, `1,284 MB`.
- `speed(bytesPerSec, unit, lang)` shows `MB/s` or `Mbit/s` with one decimal.
- Plural forms: a text with `{count}` may have one entry per form, `list.files.one` and `list.files.other` (also `zero`, `two`, `few`, `many`). `useText()` chooses the form with `Intl.PluralRules` of the current language and falls back to `.other`, then to the plain key. Vietnamese keeps one plain key. The key check treats `list.files.one` as `list.files`.
