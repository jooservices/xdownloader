# Install the extension in bulk by company policy

An administrator installs the xDownloader extension on many computers and sets
its options with a policy file. Chrome and Edge read the same JSON; Firefox
reads `policies.json`.

Files: `packaging/policy/chrome/xdownloader.json`,
`packaging/policy/edge/xdownloader.json`, `packaging/policy/firefox/policies.json`.

## Before you copy a file

Replace the two placeholders in the copy (never in the repository):

- `EXTENSION_ID`: the id of the extension in the store of that browser.
- `UPDATE_ADDRESS`: the address of the update manifest (Chrome and Edge) or of
  the signed `.xpi` (Firefox, `install_url`).

## Where to put the file

| Browser | Linux | macOS | Windows |
| --- | --- | --- | --- |
| Chrome | `/etc/opt/chrome/policies/managed/xdownloader.json` | `/Library/Managed Preferences/com.google.Chrome.plist` | registry `HKLM\Software\Policies\Google\Chrome` |
| Edge | `/etc/opt/edge/policies/managed/xdownloader.json` | `/Library/Managed Preferences/com.microsoft.Edge.plist` | registry `HKLM\Software\Policies\Microsoft\Edge` |
| Firefox | `distribution/policies.json` in the install folder | `Contents/Resources/distribution/policies.json` in the app | `distribution\policies.json` in the install folder |

On macOS and Windows write the same keys with the tool of your management
system (profile or registry); the key names and values are those of the JSON.

## What the file sets

- Chrome and Edge: `ExtensionInstallForcelist` installs the extension, and
  `3rdparty.extensions.<id>.policy` is its managed storage.
- Firefox: `ExtensionSettings` installs it (`force_installed`), and
  `3rdparty.Extensions.<id>` is its managed storage.

| Option | Value | Meaning |
| --- | --- | --- |
| `receiver` | `"main"` | which engine receives the captures |
| `private_windows` | `false` | do not take downloads of private windows |

## What the user sees

- A value set here is shown as locked and cannot be changed in the extension.
- A wrong value (for example `private_windows` = `"yes"`) is ignored: the
  default is used, and the check page lists a permissions row with code
  `policy.invalid` and `values.field` naming the option.

## Verify by hand

1. Copy the file to the path above, with the placeholders replaced.
2. Start the browser and open its extensions page: the extension is there.
3. Open the extension options: `private_windows` is off and locked.
4. Change the file to `"private_windows": "yes"`, restart the browser: the
   value is off (default) and the check page names `private_windows`.
