# Setting up phone control, step by step

[简体中文](setup-guide.md) | English

This guide walks you through "Set up phone control" in Poem. No technical knowledge needed; just follow along. It takes about 3 to 5 minutes.

## Before you start

- **What you need**: an Android phone running Android 12 or later (Poem installs on Android 11 but can't use apps there; Android 14 or later recommended), connected to any Wi-Fi network (internet access not required, just being connected is enough).
- **Why this is needed**: Poem uses apps for you on an invisible "background screen", so you can keep using your own screen. To do that, Poem borrows Android's built-in "Wireless debugging" to start a small built-in helper.
- **Everything happens on the phone**: no computer, no cable.
- **You do it once**: after pairing once, Poem connects by itself. Even if the system later turns wireless debugging off, Poem turns it back on, with your permission.
- **Optional**: web, files and chat work without it. You only need it for tasks that use apps on your phone.

> The paths below follow stock Android. Some phones name or place menus differently. If you can't find something, use the search box at the top of system Settings (search for "Build number", "Developer options" or "Wireless debugging").

## Where to find the wizard

- The first time you open Poem, "Set up phone control" is the last step after setting up a model.
- If you tapped "Not now" back then, that's fine: open Poem's Settings and tap the notice in the status card at the top, or go to Settings › Phone control › Pair again.
- If a task needs your phone before you've set it up, a line appears in the chat; tap "Open Settings".

The wizard is a numbered checklist of six steps. **Each step ticks itself off when it's done**: Poem checks the system switches by itself, so you usually don't need to press "Next". The current step is highlighted and has a button that takes you straight to the right system settings page; when you're done there, press Back to return to Poem.

Some phones can't report these switches, or report them wrong: you've turned a setting on but Poem stays on that step. Then tap "I’ve turned it on, next" under the step to carry on; the wizard never locks you in. What counts in the end is pairing and connecting: once Poem connects, setup is done. You can also tap any ticked step to go back and redo it.

<!-- Screenshot: the six-step checklist in "Set up phone control" -->

---

## Step 1: Turn on Developer options

**In Poem**: tap "Open About phone".

**In system settings**:

1. Go to Settings › About phone.
2. Scroll all the way down to "Build number".
3. **Tap "Build number" 7 times quickly in a row.** Along the way you'll see "You are now X steps away from being a developer". If your phone has a screen lock, you'll be asked for your PIN or password once.
4. When you see "You are now a developer!" (or similar), you're done.

<!-- Screenshot: "Build number" on the About phone page -->

**How to tell it worked**: back in Poem, step 1 shows "On" with a tick.

**Common snags**:

- Can't find "Build number": on some phones it's inside "Software information" or "Version" under "About phone". You can also search Settings for "Build number".
- Nothing happens: tap in quick succession without long pauses.
- "No need, you are already a developer": it was already on; just go back to Poem.
- It's on but Poem stays on this step: tap "I’ve turned it on, next" to continue.

## Step 2: Turn on USB debugging

> Note: in Developer options, don't change any switch this guide doesn't mention. Setup only needs "USB debugging" here and "Wireless debugging" in step 4. Some switches can erase the phone: "Boot with 16 KB page size", for example, asks to erase all data on some phones. If you see a prompt to erase data, reformat or factory reset the phone, tap "Cancel", not "Erase all data".

**In Poem**: tap "Open Developer options".

**In system settings**:

1. Go to Settings › System › Developer options (Poem takes you there).
2. Scroll to "USB debugging" and turn it on.
3. When asked "Allow USB debugging?", tap "OK".

<!-- Screenshot: the "USB debugging" switch in Developer options -->

**No cable needed.** With it on, Poem can keep working even when Wi-Fi is off, once pairing is done.

**How to tell it worked**: back in Poem, step 2 is ticked.

**Common snags**:

- Can't find "Developer options": on stock Android it's under Settings › System; some phones put it under "Additional settings" or similar. Searching Settings for "Developer options" is fastest.
- **Keep USB debugging on** from now on. Turning it off stops phone control.
- It's on but Poem stays on this step: tap "I’ve turned it on, next" to continue.

## Step 3: Turn on Poem's accessibility (we suggest skipping this)

**Suggestion: just tap "Skip (Poem turns it on after pairing)"**, the top button on this step.

Why we suggest skipping:

- Once pairing is done, Poem turns on its own accessibility service **by itself** ("Turn on accessibility for me" in Settings › Recovery & repair is on by default). You don't have to hunt for it in system settings.
- Doing it by hand can get stuck: if Poem wasn't installed from an app store (for example, you downloaded the APK from a web page), Android marks accessibility as a "Restricted setting" and won't let you turn it on directly. When Poem turns it on after pairing, this restriction doesn't get in the way.

The only cost of skipping: in the next steps you type the 6-digit pairing code yourself once (it's easy, see step 5).

<!-- Screenshot: the "Skip (Poem turns it on after pairing)" button on the accessibility step -->

**If accessibility is already on**: this step ticks itself off and Poem reads the pairing code by itself, which is even easier.

**If you really want to turn it on by hand now**: tap "Open Accessibility settings", find Poem in the list, turn it on and confirm. If the switch is greyed out or you see "Restricted setting":

1. Go back to Poem and tap "Can't turn it on? Allow restricted settings in App info first" (or go to Settings › Apps › Poem yourself).
2. On the "App info" page, tap ⋮ (three dots) at the top right and choose "Allow restricted settings", then confirm.
3. Go back to Accessibility settings and turn Poem on.

<!-- Screenshot: "Allow restricted settings" in the ⋮ menu on App info -->

> Note: "Allow restricted settings" only appears in the ⋮ menu **after you've tried once** to turn on accessibility and the system blocked it.

If the system says "An app is obscuring a permission request" when you turn it on: close other apps' floating windows or bubbles (chat bubbles, floating buttons), then try again.

## Step 4: Turn on Wireless debugging

**First make sure the phone is on Wi-Fi** (internet access not required).

**In Poem**: tap "Open Developer options".

**In system settings**:

1. In Developer options, scroll to "Wireless debugging" and turn on the **switch** on its right.
2. When the system asks "Allow wireless debugging on this network?": **tick "Always allow on this network"**, then tap "Allow". With that ticked, Poem can turn wireless debugging on by itself on this Wi-Fi in future.

<!-- Screenshot: "Wireless debugging" in Developer options -->
<!-- Screenshot: the "Allow wireless debugging" dialog with the "Always allow on this network" checkbox -->

**How to tell it worked**: back in Poem, step 4 is ticked.

**Common snags**:

- The switch turns itself off again: usually the phone isn't on Wi-Fi, or "Allow" wasn't tapped in the dialog. Join Wi-Fi and try again.
- The switch is on but Poem stays on this step: some phones don't report this switch. Tap "I’ve turned it on, next" to continue.
- There's no "Wireless debugging" in Developer options at all: tap "Can’t find Wireless debugging?" in this step and start it from a computer instead (see [Another way](#another-way-start-it-from-a-computer-usb-cable) below).

## Step 5: Pair with a code

**The one thing that trips people up**: the pairing code only works while the system's pairing dialog is open. **As soon as the dialog closes (switching apps, pressing Back, locking the screen), the code is no longer valid.** So stay on the pairing dialog while you enter the code; don't switch apps.

**Before you start**: at this step Poem asks for permission to send notifications. Please tap "Allow": without accessibility, the pairing code is entered in Poem's notification. If notifications are off, the main button on this step is to turn them on first:

- Poem isn't allowed to send notifications: the wizard says "The pairing code goes into a notification, so allow Poem’s notifications first." Tap "Allow notifications".
- Allowed, but Poem's "Pairing" notifications are turned off: tap "Turn on “Pairing” notifications" and turn them on in the system notification settings.
- "Pairing" notifications are set not to pop up: the wizard mentions it; tap "Turn on" and turn on "Pop on screen". You can also skip that and enter the code from the notification shade.

**In Poem**: tap "Open Wireless debugging".

**In system settings**:

1. Poem takes you to Developer options with the "Wireless debugging" row highlighted. **Tap the words "Wireless debugging"** (not the switch) to open its page.
2. Tap "Pair device with pairing code".
3. A dialog appears with a **6-digit pairing code** and an "IP address & port".

<!-- Screenshot: "Pair device with pairing code" on the Wireless debugging page -->
<!-- Screenshot: the pairing dialog showing the 6-digit code -->

Then one of two things happens:

### Case A: accessibility is already on — nothing to do

The wizard shows a green hint: "When the code appears, wait a few seconds — Poem reads it and finishes pairing." Stay on the pairing dialog and **wait a few seconds**. Poem reads the code and pairs by itself, and the dialog closes on its own.

Some phones pause Poem's accessibility as soon as you open system Settings, and then Poem can't read the code. If nothing happens after a few seconds, **swipe down from the top of the screen** and type the 6 digits into Poem's "Enter pairing code" notification in the shade (same as in case B below). The pairing dialog stays open.

### Case B: accessibility is off (you skipped step 3) — enter the code in the notification

The wizard shows this as three small steps: ① Tap “Pair device with pairing code” ② Poem’s notification pops up at the top of the screen; if not, swipe down to open the notification shade ③ Tap “Enter code” and type the 6 digits. In detail:

1. **Don't leave the pairing dialog.** Note the 6 digits.
2. As soon as the pairing dialog opens, Poem's notification "Enter pairing code" pops up at the top of the screen, saying "Type the 6 digits shown on screen here — no need to leave the pairing window". If nobody answers it, it pops up again a little later, at most three more times.
   - If it doesn't pop up, or disappears quickly: **swipe down from the top of the screen** to open the notification shade, and you'll find it there. Pulling down the shade doesn't close the pairing dialog.
3. Tap "Enter code" on the notification. An input box labelled "6 digits" appears.
4. Type the 6 digits and tap send (the arrow next to the box). Spaces, dashes or full-width digits are fine.
5. The notification changes to "Pairing…", then a few seconds later to "Paired", and goes away by itself.

<!-- Screenshot: Poem's "Enter pairing code" notification with the input box in the notification shade -->

**Tips**:

- Allow Poem's notifications first. If you haven't, the wizard shows a note and an "Allow notifications" button.
- If the wizard shows an orange note saying "Needs you" and "Task results" notifications won't pop up: that's about notifications during later tasks, not pairing. You can tap "Turn on", or ignore it for now.
- If what you typed isn't 6 digits, the notification says "Enter 6 digits, then try again" right away and keeps the input box; nothing is sent.
- If the code was wrong or expired, the notification says "Wrong or expired code: in the pairing window, tap “Pair device with pairing code” again to get a new code, then enter it again" and keeps the input box. The same goes if the pairing dialog has already closed: go back to "Wireless debugging" and tap "Pair device with pairing code" again to get a **new** code, then enter the new one.
- Still no notification? The wizard has "No notification? Enter it here". But going back to Poem closes the pairing dialog, so use **split screen**: the pairing dialog on one side, Poem on the other. If Poem hasn't found the pairing dialog yet, it asks for one more number: the digits after the colon in "IP address & port" in the pairing dialog.

**How to tell it worked**: back in Poem, step 5 shows "Paired".

This step has no "Next": pairing has to actually happen. If neither the notification nor reading the code works, use "No notification? Enter it here" described above.

## Step 6: Connect automatically

Nothing to do here. Once paired, Poem connects and gets ready by itself, usually in a few seconds. When you see "Phone control is set up", you're done.

<!-- Screenshot: the wizard showing "Phone control is set up" -->

If you skipped step 3, Poem now turns on its own accessibility service. You can see Poem switched on in the system's Accessibility settings.

To find the Wireless debugging port, Poem first tries the one it used last time, the one the system reports and the one announced on the local network. If none of these works (some routers block those announcements), it searches this phone itself; the wizard shows "Looking for the Wireless debugging port on this phone…" for up to about ten seconds. It only looks at this phone, never at other devices on the same Wi-Fi.

If it still can't find it, the "Connect automatically" step shows "Enter the Wireless debugging port": open the system's "Wireless debugging" page, look at the "IP address & port" line, enter **the number after the colon** (for example `41235` in `192.168.1.5:41235`) and tap "Connect". Poem remembers it once connected. The number changes when you turn Wireless debugging off and on; Poem can usually find the new one by itself, otherwise just enter it again.

While connecting and after a failed connection, "Not now" is always at the bottom, so you can leave at any time and continue later from Settings.

If pairing or connecting fails, Poem uses what it could read to say which earlier step is the most likely cause (for example "“Wireless debugging” seems to be off" or "This phone doesn’t let Poem read the “Wireless debugging” switch"), with a button such as "Back to “Turn on Wireless debugging”" that takes you back to redo that step.

## Another way: start it from a computer (USB cable)

If wireless pairing doesn't work (some vendor ROMs have no working "Wireless debugging" at all), or you'd like an AI agent on your computer to set things up, you can start the same built-in helper from a computer with adb over a USB cable. Both wireless pairing and USB startup provide the adb shell identity that the helper needs. USB debugging already provides that identity, so if the system has removed the "Wireless debugging" entry, there is no need to keep looking for a pairing page or code.

1. Open Poem on the phone once (Poem prepares the start file).
2. Do steps 1 and 2 (Developer options, USB debugging) and connect the phone to the computer with a cable; when the phone asks whether to allow USB debugging, tap "Allow". Confirm system security prompts yourself; do not let a tool simulate the taps.
3. On the computer, run (if more than one device is connected, use `adb -s <serial> shell ...` instead):

```
adb shell sh /sdcard/Android/data/jensen.poem/files/usb-start.sh
```

When you see `Poem helper starting...`, go back to Poem and check that "Phone control" shows ready. What matters is that the command runs as adb's shell user, not that it comes from a computer: if the phone already has another channel that runs adb shell commands, running the same script through it works too. On most phones you can unplug the cable afterwards and keep using phone control. Some systems stop the helper when the cable is unplugged; if that happens, plug the cable back in and run this command once more to restore it. The wizard doesn't show this option all the time. The same command, with a "Copy" button, appears in the current step as "Can’t use Wireless debugging on this phone? Start from a computer instead" when it's needed: the phone has no Wireless debugging, you tapped "Can’t find Wireless debugging?" in step 4, pairing or connecting failed, or the wizard has been waiting on step 4, step 5 (before the pairing window is found) or "Connect automatically" for about 45 seconds.

Good to know:

- **Run it again after a phone restart.** A helper started this way is gone after a restart and doesn't come back by itself. Without wireless pairing Poem can't start it either, so it shows "Phone helper stopped", and "Set up phone control" shows this command with a "Copy" button instead of sending you to look for Wireless debugging. After a restart, open Poem once (it prepares a fresh start file), then run the same command.
- If the phone has a working "Wireless debugging", pairing once (steps 4 and 5) lets Poem reconnect by itself after restarts, with no computer. Phones without it need the command after every restart.
- After starting this way, steps 4 and 5 show as "Skipped" in the wizard, and Poem doesn't ask you to turn on Wireless debugging while the helper is connected.
- If it says `Poem helper did not start` or `is not running`, open Poem once, then run the same command again.
- After a Poem update, also open Poem once before running it.
- The start file holds a one-time code only while the helper isn't connected, and the code stops working once used; while the helper is connected, the file only says it's already running.

## Rooted phone: start it with root

If your phone is rooted (Poem can find `su`), you can start the same built-in helper with root, with no pairing and no computer. Poem shows the Root entry under Settings › Advanced & other only when it detects `su`:

1. Go to Settings › Advanced & other › Root and tap the “Start the phone helper with root” row to explicitly allow Poem to use root.
2. When the system asks for root permission, allow Poem.
3. Check that “Phone control” shows ready. Once authorized, root startup has no switch and is preferred automatically.

Good to know:

- **It comes back by itself after a restart.** When the phone restarts or the helper stops, Poem starts it again with root, without pairing or a computer.
- **The helper's permissions don't change.** A helper started with root still runs as the same limited user as one started over Wireless debugging or from a computer, so Poem can do exactly the same things.
- **Opening the app doesn't suddenly request permission.** You must approve the first request yourself. If root is denied or nobody answers, Poem doesn't keep asking; Root settings explain what happened and tapping the row asks once more.
- **Revoked or unavailable root falls back.** Poem still uses existing Wireless debugging pairing or USB startup where available; otherwise Root settings explain that you need to authorize again or choose another startup method.
- Some root managers hide `su` from apps by default. If you don't see this entry, allow Poem in your root manager first.
- **Root commands (optional, off by default).** The same page has “Allow Poem to run root commands”. After you turn it on and confirm the risk, Poem can run commands as root when something you ask for really needs it (such as reading another app's data or tidying system files). Root commands can change or delete anything on the phone: in Ask mode, every command that changes or deletes something first shows you the full command on a confirmation card and runs only if you approve; read-only commands (listing folders, viewing files, querying a database) run directly. Leave it off if you don't need it.

---

## After setup

- **Keep USB debugging on.** Turning it off stops phone control.
- **The system may turn wireless debugging off**: Android turns it off when Wi-Fi disconnects or changes, and after a restart. That's normal. Poem doesn't need it day to day, only when restarting its built-in helper (for example after a phone restart or a Poem update). "Turn on Wireless debugging automatically" and "Restore after restart" in Settings › Recovery & repair are on by default, so Poem turns it back on for you while on Wi-Fi, with no new pairing code.
- **The first time on a new Wi-Fi network**: the system hasn't allowed wireless debugging on that network yet, so Poem can't turn it on. Turn on "Wireless debugging" once yourself and, in the dialog, **tick "Always allow on this network"** and tap "Allow". After that, nothing more to do on that Wi-Fi.
- **To start over**: Settings › Phone control › Pair again.
- **To stop using it**: Settings › Phone control › Unpair. You can also remove Poem under Wireless debugging › Paired devices in system settings.

## Troubleshooting

| Symptom | What to do |
|---|---|
| Can't find "Developer options" | Do step 1 first (tap "Build number" 7 times in "About phone"). Once on, stock Android has it under Settings › System › Developer options; other phones may put it under "Additional settings" or similar. Search Settings for "Developer options". |
| Can't find "Build number" | Scroll down in "About phone"; on some phones it's inside "Software information" or "Version". Or search Settings for "Build number". |
| The Wireless debugging switch turns itself off | Make sure you're on Wi-Fi; in the dialog that appears when you turn it on, tap "Allow" and tick "Always allow on this network". After changing Wi-Fi, allow it once more on the new network. |
| No pairing notification from Poem | Check that Poem is allowed to send notifications and that "Pairing" notifications aren't turned off (the wizard reminds you and gives a button); swipe down from the top to open the notification shade; if it's still not there, use "No notification? Enter it here" in the wizard together with split screen. |
| The pairing notification only shows in the shade and doesn't pop up | "Pairing" notifications are set not to pop up. Tap "Turn on" in the wizard and turn on "Pop on screen" in system settings; or just swipe down to the shade to enter the code. |
| "Wrong or expired pairing code" | The code changes each time the pairing dialog opens. Go back to "Wireless debugging", tap "Pair device with pairing code" again and enter the new 6 digits. |
| "The pairing window closed" | Keep the pairing dialog open while entering the code: don't switch apps, press Back or lock the screen. Open the dialog again and enter the code. |
| Pairing worked, but "Connect automatically" fails | Make sure "Wireless debugging" is still on and the phone is on Wi-Fi, then tap "Retry". If that doesn't help, tap "Pair again". If the wizard points at an earlier step, tap "Back to “…”" to redo it. |
| Stuck at "Connect automatically" / can't find the Wireless debugging port | Turn "Wireless debugging" off and on, then tap "Retry"; switch to a phone hotspot or your home Wi-Fi (some routers stop devices from discovering each other); or in "Enter the Wireless debugging port", enter the number after the colon in "IP address & port" on the "Wireless debugging" page and tap "Connect". |
| A switch is on but the wizard stays on that step | Some phones report switches wrong. Tap "I’ve turned it on, next" to continue; what counts in the end is pairing and connecting. |
| "Wireless debugging isn't allowed on this Wi-Fi yet" | Turn on "Wireless debugging" once yourself; in the dialog, tick "Always allow on this network" and tap "Allow". |
| "Not connected to Wi-Fi" | Join any Wi-Fi network (internet access not required); Poem resumes by itself. |
| "Pairing expired" | Pair again. Turn on "Disable adb authorization timeout" in Developer options so it won't expire again. |
| "Phone helper stopped" | The helper was started with the USB start command and doesn't come back by itself after a phone restart. Open Poem once, then run `adb shell sh /sdcard/Android/data/jensen.poem/files/usb-start.sh` again (you can copy it in "Set up phone control"). If the phone has a working "Wireless debugging", you can also pair once so it comes back by itself after restarts. |
| "Root access was denied" or "Root didn't answer" | Go to Settings › Advanced & other › Root, tap the “Start the phone helper with root” row to request permission again, and allow Poem in the system prompt. If root startup is unavailable, existing Wireless debugging pairing continues to work. |
| "Root is no longer available" | Poem can't find `su` anymore. Pair Wireless debugging or start from a computer instead; if already paired, Poem falls back to Wireless debugging automatically. |
| Poem's accessibility switch is greyed out / "Restricted setting" | Recommended: skip that step; Poem turns it on after pairing. To do it by hand: try turning it on once so the system blocks it, then go to Settings › Apps › Poem, tap ⋮ at the top right › Allow restricted settings, and go back to Accessibility settings to turn Poem on. |
| Accessibility still off after pairing | Check that "Turn on accessibility for me" in Settings › Recovery & repair is on, and wait a few seconds; if it's still off, turn it on by hand as in the row above. |
| "An app is obscuring a permission request" when turning on accessibility | Close other apps' floating windows or bubbles (chat bubbles, floating buttons), then go back to Accessibility settings and turn Poem on. |
| Stuck and nothing above fits | Tap "Copy diagnostics" at the bottom of the wizard (also inside the failed step, and under About Poem › Send feedback). Look it over, then tap "Copy" or "Share" and send it to the author (WeChat or a GitHub issue). It has the version, phone model, the state of each step and the last error — no API keys, chat content or screen content. |

## Set up but not working well: run the compatibility self-check

Pairing and connecting worked, but tasks can't open apps, taps don't land, or things freeze after a while? Open Settings › Recovery & repair › **Compatibility self-check** and tap "Start". In about 1 minute Poem opens its own test page and system Settings (look only, no taps) on its own virtual display, tries reading the screen, tapping, typing, scrolling and going back, then checks the built-in browser and the sandbox. It doesn't touch your other apps, doesn't change settings and doesn't use the network. Please stay on that page while it runs.

Each check shows pass, partial, failed or skipped, and the ones that didn't pass say why and what to do next. When it finishes, tap "Report on GitHub": the report is copied and the "Device compatibility report" issue page opens; paste the report into "Self-check report" and submit. The report only has the phone model, system version and the result of each check, with no accounts, app lists or your content. You can read it before posting.
