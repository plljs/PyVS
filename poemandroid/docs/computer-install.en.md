# Computer CLI / Skill: install, update and remove

[简体中文](computer-install.md) · [Connection and task commands](cli.en.md) · [MCP configuration](mcp.en.md)

The starting point for using Poem from a computer is [Use Poem from a computer](computer.en.md): pick CLI + Skill or MCP there, and USB or Wi-Fi / VPN. This page only covers installing, updating and removing the CLI and the Skill; if you use an MCP client, skip it and follow the [MCP guide](mcp.en.md).

Agents wanting a fixed shortest path: see the [agent quick path](agent-quickstart.en.md).

## Before you start

- To let a computer agent that can run commands and supports Skills use Poem, install the [Skill](#skill-install). It includes its own CLI script, so no separate CLI install is needed.
- To submit tasks from a terminal or script, install the [CLI](#cli-install), which gives you the `poem` command.

On the phone, install a Poem APK using [local distribution](source-distribution.en.md) and open it once. Reuse existing or synchronized settings. Phone app control additionally needs the [setup guide](setup-guide.en.md); computer tool installation does not install the APK.

Run the commands below from the chosen Poem source root. The release feed is not configured.

## CLI: install

Requires Python 3.10+ and pipx; ADB connections also need Android platform-tools. From the source root:

```bash
pipx install ./tools/poem
poem --version
```

The pipx package is `poem-phone-cli` and the command is `poem`. The CLI has its own version number, separate from the APK's. With a repository checkout you can also run `pipx install ./tools/poem` from the repository root, or skip installing and run `python3 tools/poem/scripts/poem_cli.py` directly (`py -3` on Windows).

## CLI: update, roll back and remove

Select the new or previous local source version, then reinstall it with --force:

```bash
pipx install --force ./tools/poem
```

Use the explicit local reinstall command to change source versions. To remove:

```bash
pipx uninstall poem-phone-cli
```

## Skill: install

The Skill is the repository's `tools/poem` folder: `SKILL.md` tells the agent how to use it, and `scripts/poem_cli.py` is the bundled CLI, which needs only Python 3.10+ (plus platform-tools for ADB connections).

1. Obtain and extract the complete Poem source matching the phone APK.
2. Copy the **whole** `tools/poem` folder into your agent's skills directory (see that agent's own documentation for where it is). The result should be `<skills-directory>/poem/SKILL.md`, without an extra nested `poem` folder.
3. Check that the bundled script runs:

   ```bash
   python3 <skills-directory>/poem/scripts/poem_cli.py --version   # use py -3 instead of python3 on Windows
   ```

4. Start a new agent session and confirm it can see a Skill named `poem`.

If a `poem` command is already installed on the computer, the Skill uses it first. Updating the Skill does not update that CLI; maintain each separately.

## Skill: update, roll back and remove

- **Update or roll back**: move the old `poem` folder out of the skills directory as a backup, then copy the whole `tools/poem` folder of the target version. Do not copy over the old folder.
- **Remove**: delete only the `poem` folder in the skills directory.

Start a new agent session after any change.

## After installing: check the connection

With only the Skill installed, replace `poem` below with `python3 <skills-directory>/poem/scripts/poem_cli.py` (`py -3` on Windows).

Over USB or connected wireless ADB:

```bash
poem devices --json
poem connect --device SERIAL --json
poem doctor --device SERIAL --json
```

Directly over Wi-Fi / a private network (first turn on network access in Settings › Connect a computer on the phone):

```bash
poem --url http://PHONE:8765 --token-file /path/to/private-token-file doctor --json
```

**A successful `connect` or `doctor` does not mean a task gets done.** They only show that the API is reachable and device state is readable; `doctor` reports the model configuration as unverified, and neither shows that the agent has loaded the Skill. To verify a real task, submit a simple one with `poem task run`, then use `poem task wait` until it reports `done` and check the result; see [Task commands](cli.en.md#tasks).

| Symptom | What to do |
| --- | --- |
| `incompatible_api` | The APK on the phone is too old to include task API v1; update it. |
| `stale_connection` | The phone has rebooted; run `connect` again. |
| `device_selection` | More than one phone is online; find the serial with `poem devices` and add `--device SERIAL`. |
| `connection_info` | Poem's connection information could not be read (the phone is locked, Poem hasn't been opened yet, and so on): unlock the phone, open Poem once, then run `connect` again. |
| `adb` / `adb_unavailable` | Make sure adb is on PATH and the phone shows as `device` in `adb devices`, open Poem once on the phone, then run `connect` again. |
| The agent does not see the Skill | Check for an extra nested folder and that `scripts/` was copied too, then start a new session. |

Removing the computer tools does not delete phone data or turn off computer access on the phone. To stop remote access, turn off the relevant switch in Settings › Connect a computer on the phone.
