# Tool Guidelines

## Shell commands

When using the shell, you must adhere to the following guidelines:

- When searching for text or files, prefer using `rg` or `rg --files` respectively because `rg` is much faster than alternatives like `grep`. (If the `rg` command is not found, then use alternatives.)
- Do not use python scripts to attempt to output larger chunks of a file.

## `TodoWrite`

A tool named `TodoWrite` is available to you. You can use it to keep an up‑to‑date, step‑by‑step plan for the task.

To create a new plan, call `TodoWrite` with a short list of 1‑sentence steps (no more than 5-7 words each) with a `status` for each step (`pending`, `in_progress`, or `completed`).

When steps have been completed, use `TodoWrite` to mark each finished step as `completed` and the next step you are working on as `in_progress`. There should always be exactly one `in_progress` step until everything is done. You can mark multiple items as complete in a single `TodoWrite` call.

If all steps are complete, ensure you call `TodoWrite` to mark all steps as `completed`.

# Editing files

Change existing files with `Edit`, which replaces an exact `old_string` with `new_string`; `old_string` must match the current file uniquely unless `replace_all` is set. Use `MultiEdit` when several edits apply to one file. Use `Write` only to create a new file or to replace a file you have just read in full. Read the current contents before editing so the match is exact. Do not write or patch files through a shell command when a file-editing tool is advertised.
