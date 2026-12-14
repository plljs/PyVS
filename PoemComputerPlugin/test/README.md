# test plugin

A fixture for trying out Poem's plugin features. It does nothing useful on its own. The Helunox
importer is the separate `apiclub` plugin; nothing in this plugin is part of it.

## Install

```powershell
.\build-pvix.ps1 -PoemRepo D:\poem\poemcomputer      # writes ..\dist\test-<version>.pvix
poem plugin install ..\dist\test-0.1.0.pvix
```

Enable it under Settings → Plugins. Its manifest asks for `host.chat.read`, `host.chat.append`,
`host.tools.read` and `host.tools.execute`; the first use of each asks you to allow it.

## What to check

| Feature | How | You should see |
|---|---|---|
| Slot: model page | Settings → Model & Connections → left column bottom | button "Test: API page slot"; click → toast with the slot id |
| Slot: settings nav | Settings window, bottom of the left navigation | "Test: open a settings tab" → opens the Plugins tab |
| Slot: product rail | Left rail under Code / Design / Science | "Test" flask button → opens the plugin dialog |
| Slot: rail footer | Left rail, next to theme / settings | globe button → opens github.com in the browser |
| Slot: sidebar toolbar | Session sidebar, end of the icon row | plug button → toast with the slot id and the session id |
| Slot: sidebar footer | Session sidebar, above the account bubble | "Test: open plugin page" → opens the plugin page |
| Slot: input toolbar | Chat input, after the paperclip | sparkles button → toast containing `sessionId` |
| Slot: message action | Under each finished message | message button → toast containing `sessionId`, `messageId`, `role` |
| `/test:ping [text]` | type it in the chat input | a message "pong" with the label "From plugin: Test plugin" |
| `/test:history` | type it | a summary: total / yours / model's / plugins' message counts (asks for `host.chat.read`) |
| `/test:stream` | type it | one message that grows a few characters at a time and ends complete |
| `/test:tool` | type it | a plugin message with a tool card |
| `/test:forbidden` | type it | a list where every line starts with `ok —` (each forbidden call refused). Any `FAIL —` line is a host bug |
| Labels follow the app language | switch language in Settings | slot labels, command descriptions and the plugin page change language |

## Chat modes (Settings → Plugins → Test plugin → "Take part in normal chat")

| Mode | Try | You should see |
|---|---|---|
| Off (default) | send any message | exactly the built-in behaviour; the plugin is not told |
| Alongside | send `@test stats` | the built-in model replies, then a summary from the plugin |
| Alongside | send anything else | only the built-in reply; the plugin counts the notice (`repliesSeen` in its settings) |
| Take over | send `hello` | declined at once; the built-in model answers with no noticeable delay |
| Take over | send `@test hi there` | the built-in model does **not** run; a plugin message streams in: "Test plugin took over this message: hi there" |
| Take over | send `@test silent` | no reply for 60 seconds, then a dialog "plugin may not be responding": try both buttons |
| Take over | stop the plugin, then send `@test hi` | the plugin is not running → the built-in model answers |

### The "not responding" dialog (`@test silent`)

1. Send `@test silent`. After 60 seconds a dialog asks whether to keep waiting.
2. Leave it open for a few minutes: nothing else happens (it waits without a limit).
3. Click "Keep waiting": the dialog closes and comes back after another 60 seconds.
4. Click "Use the built-in model": the built-in model answers your original message.
5. Press Stop while waiting: the wait ends.

## Automated tests

```powershell
cargo test
```

These cover the decision logic, the `settings.json` protocol, the host-call client against a fake
host, and the panic guard. They cannot check the host's windows; that is what the table above is for.
