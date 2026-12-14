# Computer Use plugin for Poem

Lets the agent see and operate desktop applications. Standalone: it builds without the Poem
workspace and installs from a single `.pvix` file.

## Install

```
poem plugin install computer-use-1.2.3.pvix
```

Then open **Settings > Computer Use** and turn it on. It is **off by default**: until you turn it
on, every desktop call is refused, so installing the plugin gives the model no desktop control.

The **main switch takes effect immediately**: the server re-reads it before every call (at most
about half a second late), so turning it off stops the agent on its next action and turning it on
resumes it, with no restart. An unreadable settings file counts as off. Isolation mode, desktop
scope and screenshot content are read once when the server starts, so those need a restart.

## Using it

1. Turn on the main switch.
2. Ask the agent in a chat to use an app, for example "open Notepad and type hello".
3. When the agent asks for an app, **Poem shows a dialog** (the client's own question dialog, not a
   PowerShell box). Allow it; the app is not asked about again this session. If the client cannot
   show questions, the plugin falls back to a PowerShell dialog. A script set in
   `POEMAI_COMPUTER_USE_PERMISSION_COMMAND` always wins.
4. **Emergency stop** on the settings page, or the global hotkey **Ctrl+Alt+Esc** from any window,
   turns the switch off immediately, cancels the running helper processes and forgets remembered
   approvals. While the agent is acting, a red frame around the screen shows that it is in control.
   Approvals last 30 minutes, then the dialog asks again.

The settings page also shows live status (running or not, the isolation mode actually in effect,
the apps approved this session, the last few actions) and a self-check. The server publishes the
status into `settings.json` under a read-only `status` key; it never reads it back, and it holds no
screen content or typed text.

## Settings

Saved to `${PLUGIN_DATA}/settings.json` by the plugin's own settings page
(`PoemHost.pluginSettings`, permission `host.plugin.settings`). The file is not reachable through
any tool the model can call, so the model cannot loosen its own switches.

| key | default | meaning |
|---|---|---|
| `enabled` | `false` | allow the server to start |
| `allowDesktopScope` | `false` | allow acting outside approved windows on the real desktop |
| `isolation` | `hidden-desktop` | `hidden-desktop` runs apps on a private desktop; `window` limits actions to approved windows on your desktop |
| `screenshotMode` | `both` | what `screenshot` returns: `both` (image + UI element list), `image`, or `text` (element list only, for APIs that cannot take images) |

Wrong types or unknown values fall back to the safe defaults. A corrupt file stops the server with
an error instead of being silently reset.

## What works in the hidden desktop

The private desktop never takes your mouse or keyboard, so only input the driver can deliver in the
background is available. Verified against Notepad and the Character Map:

| works | limits |
|---|---|
| left, double, triple, right and middle click; drag; typing; single keys; `request_access` | **Shift/Ctrl/Alt + click** is refused (Windows only delivers it as real foreground input) |
| `mouse_move` (sets where the next press or position query starts; no hover effect) | **Mouse wheel** is not available in the background: `scroll` is sent as arrow keys to the same window, so it moves the caret rather than a pure wheel scroll |
| `left_mouse_down` / `left_mouse_up` (a click, or a drag if the pointer moved in between) | **Key combinations** such as Ctrl+A or Ctrl+S are refused by modern packaged apps (Notepad, XAML/UWP) unless the shortcut is shown on a button in the element list |
| | **Packaged apps** (Calculator, Paint) cannot start on the private desktop; Windows does not allow it |

For those limits, switch isolation to *window* mode (approved windows on your own desktop, which can
interfere with your input), or use the keyboard and clickable controls instead.

## Provider

The server needs a backend: set `POEMAI_COMPUTER_USE_CUA_DRIVER` to a cua-driver executable, or
`POEMAI_COMPUTER_USE_PYTHON` and `POEMAI_COMPUTER_USE_HELPER` for the Python bridge.

## APIs without image support

Set **Screenshot content** to *Text only*. `screenshot` then returns the UIA element list of each approved window, each as `[index] role "name" at (x, y)`, with `(x, y)` in screenshot pixels that the click, scroll and drag tools accept directly. `zoom` is not offered. The list comes from the accessibility tree, so apps that draw their own UI (games, some canvas apps) show few or no elements; use *Both* or *Image* with an image-capable API for those.

## Build

```
cargo test
.\build-pvix.ps1 -PoemRepo <path to the Poem repository>
```

The script builds the plugin and bundled Cua Driver from this directory, then packages `plugin.json`,
`bin/`, `web/`, and the license files using the host's `package_pvix` tool. Pass `-Offline` when all
Cargo dependencies are already cached. Existing package files are preserved; choose a new output path.

## Differences from the built-in version

- Process execution has no sandbox of its own (the host sandboxes the plugin process).
- Audit events go to `${PLUGIN_DATA}/audit.jsonl`.
- Messages are English only.
- The bundled native runtime currently targets Windows x86_64; other platforms are not packaged.
