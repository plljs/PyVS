# Agent quick path

[简体中文](agent-quickstart.md) | English

For AI agents on a computer: follow these fixed steps to install Poem and connect the phone, without weighing options. Full details: [Install](computer-install.en.md) and [CLI](cli.en.md).

## 1. Use the local Poem source

The release feed is not configured. Build or use a supplied Poem APK as described in [local distribution](source-distribution.en.md), keeping the phone and computer tools on matching source versions.

## 2. CLI or Skill

- Agents supporting Skills: copy the complete tools/poem folder into a poem folder in the agent skills directory.
- Otherwise, from the source root run `pipx install ./tools/poem`.

## 3. Verify the computer tool

```sh
python3 tools/poem/scripts/poem_cli.py --version
```

On Windows use `py -3`. For a copied Skill, run its scripts/poem_cli.py. Below, use that script in place of the poem command if the CLI is not installed.

## 4. Connect

Use the connection method the user picked on the phone (Settings › Connect a computer). The agent cannot see the phone: if the user has not said which one, ask once; do not guess.

1. USB: use authorized ADB.
   ```sh
   poem devices --json
   poem connect --device SERIAL --json
   ```
   With more than one phone online, ask the user which one and keep using it.
2. Wi-Fi / private VPN: use the HTTP address and token file path the user gives you (read the token from the file only; never show it):
   ```sh
   poem --url http://PHONE:8765 --token-file /path/to/token doctor --json
   ```

State `unauthorized`: ask the user to allow USB debugging on the phone. `offline`: ask them to replug the cable. Connection information unreadable (`connection_info`): ask them to unlock the phone and open Poem once, then run `connect` again.

## Export a run record

If a task is stuck or the result looks wrong, pull the redacted record (the same events as the phone's process view, without screenshot files) and line it up with `task status`:

```sh
poem task export TASK_OR_RUN_ID --json
```

The header states `task_id`, `conversation_id` and run_id. `partial: true` means it is still in progress. An unknown id is an explicit error, not an empty record.

## Notes

- Do not submit phone tasks; never print or echo the token.
- A successful `connect` / `doctor` only proves connectivity, not that a task will succeed.