# CrownOS Context browser extension

This extension tells the CrownOS visual context engine which page you see. It works in
Chromium-family browsers (Brave, Chrome, Chromium) and in Firefox, from one Manifest V3 codebase
in plain JavaScript. It has no build step and no dependencies.

The extension sends its messages to the `crown-context-browser` native messaging host
(`org.crownos.context`). The host checks each message and sends a `BrowserReport` to
crown-contextd.

## What the extension sends

| When | Message |
|---|---|
| A tab becomes active, a page commits, a title changes, a window takes or loses focus | `{kind: "tab", url, title, incognito, tab_id, window_focused}` |
| The tab is incognito or private | `{kind: "tab", incognito: true}` and nothing more |
| A form field takes or loses focus | `{kind: "field", tab_id, field}` |
| A page loads, becomes visible, or a video starts or stops | `{kind: "signals", tab_id, og_type, password_field, video_playing}` |

- `url` has the scheme, the host and the path only. The extension removes the query string,
  the fragment and the user name and password before the URL leaves it. The host removes them
  again. `data:`, `blob:` and `javascript:` URLs are never sent.
- `field` is one of `password`, `one_time_code`, `email`, `url`, `search`, `text`, `textarea`,
  `contenteditable` or `none`. A field is `one_time_code` when it has
  `autocomplete="one-time-code"`, or `inputmode="numeric"` and a `maxlength` of 8 or less.
- `og_type` is the category of the `og:type` meta tag (`website`, `article`, `video`, `music`,
  `profile`, `book`, `other` or `none`).
- `password_field` is true when the page shows an `<input type=password>`.
- `video_playing` is true when a `<video>` of the page plays.

The extension never sends page text, a field value, a field name or a placeholder. The host
types have no place for them: the host refuses a message with an unknown field. The title is
the tab title, which the compositor also sees as the window title. contextd treats the URL and
the title as untrusted text.

## Permissions

| Permission | Why |
|---|---|
| `nativeMessaging` | To start `crown-context-browser` and send it messages. |
| `tabs` | To read the URL, the title and the incognito flag of the active tab. Without it, the tab events give no URL and no title. |
| Content script on `<all_urls>`, in all frames | To see which kind of field has focus, and the page signals. The script reads element types and attributes only. Login forms are often in frames, so it runs in all frames. Only the top frame sends page signals. |

The browser shows the content script as access to all sites. Firefox can ask you to allow
this access after the install: open the extension in `about:addons`, then turn on
"Access your data for all websites".

## Extension ids

- Chromium family: `djojdngopnfmdlbgdgalecbmdnbjhpaf`. The `key` in `manifest.json` fixes this
  id, also for an unpacked extension.
- Firefox: `context@crownos.org` (`browser_specific_settings.gecko.id`).

The native messaging host manifests in `packaging/native-messaging/` name these ids. If you
change the key, compute the new id and change the Chromium host manifest too:

```sh
openssl genrsa -out crownos-context.pem 2048
openssl rsa -in crownos-context.pem -pubout -outform DER | base64 -w0   # the "key" value
openssl rsa -in crownos-context.pem -pubout -outform DER | sha256sum | cut -c1-32 | tr 0-9a-f a-p
```

Keep the private key out of the repository. You need it only to sign a CRX.

## Install for development

1. Install the native host. The package puts `/usr/bin/crown-context-browser` and the host
   manifests in place. Without the package, build the host and copy a host manifest into the
   folder of your user, with `path` changed to your build:
   - Chromium: `~/.config/chromium/NativeMessagingHosts/org.crownos.context.json`
   - Chrome: `~/.config/google-chrome/NativeMessagingHosts/org.crownos.context.json`
   - Brave: `~/.config/BraveSoftware/Brave-Browser/NativeMessagingHosts/org.crownos.context.json`
   - Firefox: `~/.mozilla/native-messaging-hosts/org.crownos.context.json`

   contextd takes reports only from `/usr/bin/crown-context-browser`, so a build in another
   place can test the extension and the host, but contextd refuses its reports.
2. Load the extension:
   - Chromium family: open `chrome://extensions` (Brave: `brave://extensions`), turn on
     Developer mode, select "Load unpacked", and select this folder.
   - Firefox: open `about:debugging#/runtime/this-firefox`, select "Load Temporary Add-on",
     and select `manifest.json`. A temporary add-on stays until Firefox stops.
3. Check the host. The browser writes the stderr of the host to its own stderr. Start the
   browser from a terminal to see it, or read `journalctl --user -f` when the desktop started
   the browser.

A smoke test with no install: start Chromium headless with a scratch profile, a host manifest
in `<profile>/NativeMessagingHosts/` that points to a script which writes each frame to a file,
and `--load-extension=<this folder>`. Then check that the file has no field value, no page text
and no query string.

## Install on CrownOS

The package installs the native host and its manifests:

- `/etc/chromium/native-messaging-hosts/org.crownos.context.json` for Chromium and Brave
- `/etc/opt/chrome/native-messaging-hosts/org.crownos.context.json` for Chrome and Brave
- `/usr/lib/mozilla/native-messaging-hosts/org.crownos.context.json` for Firefox

Brave has no host folder of its own under `/etc`: its binary reads the Chromium and the Chrome
folders. The package also puts the extension files in `/usr/share/crownos/browser-extension`,
so that you can load them unpacked. The extension itself comes in one of these ways:

- **Stores.** Publish the extension in the Chrome Web Store and on addons.mozilla.org. The
  store gives the Chromium id, so the Chromium host manifest must then name the store id.
- **Policy, for a forced install without a store.** crownos-iso can install a policy file:
  - Chromium: `/etc/chromium/policies/managed/crownos-context.json`
  - Chrome: `/etc/opt/chrome/policies/managed/crownos-context.json`
  - Brave: `/etc/brave/policies/managed/crownos-context.json`

  with `ExtensionInstallForcelist` set to
  `djojdngopnfmdlbgdgalecbmdnbjhpaf;<update URL>`. The update URL serves an update manifest
  and a CRX signed with the private key. On Linux, Chromium accepts a forced install from an
  update URL that is not the store.
  - Firefox: `/etc/firefox/policies/policies.json` with `ExtensionSettings` for
    `context@crownos.org`, `installation_mode: "force_installed"` and an `install_url` to an
    XPI. Firefox installs only a signed XPI, so sign it as an unlisted add-on on
    addons.mozilla.org first.
