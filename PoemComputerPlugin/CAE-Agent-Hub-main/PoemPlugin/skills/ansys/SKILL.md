---
name: ansys-workflow
description: Route an ANSYS task to the appropriate Fluent, Workbench/Mechanical, or AEDT MCP tools and specialist skills. Select one MCP for single-domain work and multiple MCPs only for an explicitly coupled or staged multi-physics task.
---

# ANSYS Agent Hub

This plugin bundles three WindowsPoem ANSYS MCP servers and their matching specialist skills. The `/cae` command must classify the task before doing environment checks or modeling. Never ask the user to name an MCP server. The host currently connects all three declared servers when `/cae` is invoked; routing below controls which server tools the agent actually calls. Do not claim that an unselected server process was never started.

## Route the task

| Task or target | MCP to use | Specialist Skill |
| --- | --- | --- |
| CFD, internal/external flow, turbulence, combustion, fluid-domain heat transfer | Fluent | `run-fluent-autoclave` when relevant; otherwise the closest Fluent workflow Skill |
| Structural static/modal/transient, contact, fatigue, structural thermal stress | Workbench/Mechanical | `ansys-structural-workbench`; add `ansys-mechanical-evidence-structural` for result acceptance |
| HFSS RF/antenna/microwave, Maxwell motor/magnetic field/electromagnetic force, AEDT Icepak electronics cooling | AEDT | `aedt-evidence-electromagnetics` |

Routing rules:

1. Honor an explicit product request (for example, “use Fluent” or “open the existing HFSS design”) unless the product is unavailable or cannot perform the requested analysis.
2. Otherwise classify from the physical domain and expected outputs, not from the word “thermal” alone. Solid thermal stress routes to Mechanical; fluid heat transfer routes to Fluent; AEDT electronics cooling routes to Icepak/AEDT.
3. Use one MCP for a single-domain task. Select multiple MCPs only when the user asks for coupled/multi-physics transfer or independent cross-checks. State the stages and data passed between them; do not imply direct solver coupling unless a supported coupling path is actually available.
4. Ask one concise clarification if the physical domain or deliverable remains ambiguous (for example, “thermal analysis” without specifying solid stress, fluid heat transfer, or electronics cooling). Do this before starting a solver.
5. Before modeling, state a short route decision: selected MCP(s), why they fit, and the Skill(s) to apply. Then call environment/session checks only for the selected MCP(s); do not probe every solver by default.

Workbench/Mechanical journal and PyMechanical routes can start from MCP, but live control of an open Mechanical window requires the bundled ACT extension to be installed and enabled in that Mechanical version. AEDT tools intentionally require an explicit PID or gRPC port for session-specific actions. List sessions and show candidates before asking the user to select an ambiguous live AEDT session.

## First call

1. Classify and announce the route using the table above.
2. Read only the matching specialist Skill(s) and inspect the current tool list for the selected MCP(s).
3. Call only the selected MCP's environment/session detection tools (for example, `fluent_detect_tool`, `workbench_detect_tool` / `workbench_session_status_tool`, or `check_aedt_installed`).
4. Use the installed ANSYS product and its native completion evidence. Do not infer license availability from executable discovery.

## Session and project safety

- Prefer the provided high-level Workbench session lifecycle tools and refuse to launch a duplicate Workbench when the MCP reports an unmanaged instance. Do not use raw Mechanical Python without a validated, explicitly selected model session.
- For AEDT, never guess a PID or port. The server has no default target; inspect sessions, establish the intended design, and pass its exact identity through every call.
- Give every run its own output directory. Never overwrite user-owned projects or reference inputs.
- Submitted/background means submitted, not solved. Check job/session status, logs, native solver completion, residuals and physical gates before reporting success.
- Report ANSYS product/version, inputs and units, applied assumptions, solver status, evidence files, validation checks and limitations.

## Environment prerequisites

All three MCP servers use the bundled `uv.exe` and locked dependency files. On first launch, they need internet access to fetch their pinned Python runtime and dependencies; subsequent launches use plugin data stored by WindowsPoem. No system Python installation is required. The user must still have the relevant ANSYS products installed and licensed. Mechanical bridge workflows additionally need the provided ACT extension installed in Mechanical. See the plugin README for the product-by-product boundary.
