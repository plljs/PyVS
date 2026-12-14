---
name: cae-initializer
description: Initialize CAE task planning by classifying the physical scenario, inspecting available MCP tools and Skills, and selecting one or more suitable services with an execution sequence.
---

# CAE Task Initializer

Use this Skill at the beginning of every `/cae` request and whenever the task changes materially or a planned MCP cannot complete a required step. Re-plan from the new task context instead of clinging to the first route.

## Planning procedure

1. Extract the engineering goal, physical domains, geometry/data inputs, explicit solver preference, outputs, and validation criteria. Honor a named product when it fits the requested analysis.
2. Search the actual current tool registry with `ToolSearch` using domain and action terms (for example `fluent mesh`, `mechanical static structural`, `hfss setup`). Use `ListConnectors` to inspect configured MCP servers and their observed states; treat this as a configuration snapshot, not proof of reachability or tool availability. Use `SearchSkills` to find candidate Skills, then `Skill` to read relevant instructions before execution. Map each selected tool to its real server and capability based on its advertised definition, not its name alone.
3. Prefer one primary MCP for a single-domain task. Use multiple MCPs only for an explicit multi-physics transfer, workflow dependency, or independent validation. State the sequence and what data passes between stages.
4. Before solver work, report a concise plan: selected MCP(s), relevant Skill(s), reason, order, needed inputs, and checks. Ask the smallest clarifying question if the physical domain, solver target, input, or success criterion is ambiguous.
5. At each stage, verify that the selected MCP tool is actually present and that its product/session is available. If a new subtask needs another service, repeat tool search, connector inventory, and Skill search, then update the route. A tool that was not in the initial plan may be used later if the host exposes it.
6. When a needed MCP is already configured and its tools can be exposed through the current host, use it without asking the user to name a server. If it is configured but disconnected, inspect for a host-provided connection action and use it if available. If the MCP is only in the source catalog, do not assume it is configured. If no host action can expose it, report that boundary clearly, do not fabricate tools, and continue independent work supported by available tools.

## Capability directory

Use this table as a first-pass map, then validate the actual available tool names. The repository source copy is under `hub/MCP/`; source presence does not mean runtime registration.

| Scenario | Candidate MCP(s) | Skill selection guidance |
| --- | --- | --- |
| Abaqus structural, thermal, contact, dynamics; legacy 2020 integration | Abaqus MCP, Abaqus (2020) MCP | Select the matching Abaqus analysis Skill; only use the legacy adapter when the installed version/workflow requires it. |
| Rigid-body mechanism dynamics | Adams MCP | Use the Adams evidence workflow; check installed product and bridge limits. |
| Preprocessing, meshing, model repair in ANSA | ANSA MCP | Select ANSA modeling/engineering Skills and then route solver runs to the relevant solver MCP. |
| CFD and fluid/thermal flow | Ansys Fluent MCP, PyAnsys CFX MCP, COMSOL MCP; PyAnsys MAPDL only for MAPDL-native tasks | Select the matching solver workflow Skill; separate fluid heat transfer from solid thermal stress. |
| Structural FEA, nonlinear/contact, modal, fatigue | Ansys Workbench/Mechanical MCP, Abaqus MCP, CalculiX MCP, HyperWorks MCP, Peridigm MCP; PyAnsys Mechanical/MAPDL when applicable | Select the Skill named for the solver and analysis; use evidence/validation Skills for result acceptance. |
| HFSS RF/antenna, Maxwell motors/magnetic fields, AEDT Icepak | Ansys AEDT MCP or corresponding PyAnsys AEDT MCP | Select the AEDT/HFSS/Maxwell evidence Skill; honor an explicitly named product. |
| Lumerical photonics/optics | PyAnsys Lumerical MCP | Use the Lumerical-specific workflow if present; otherwise inspect its bundled project docs and actual tools. |
| CST electromagnetic design and result export | CST MCP | Use CST simulation workflow Skill and the CST project/session tools. |
| Other coupled multiphysics | COMSOL MCP | Choose COMSOL when the requested coupled physics is represented by its installed modules and tools. |
| Electronics cooling | AEDT/Icepak, Fluent, COMSOL | Icepak for an AEDT electronics-cooling model; Fluent for general CFD cooling. Don't select based on “thermal” alone. |
| Altair pre/post-processing, meshing and supported solver runs | HyperWorks MCP | Pair preprocessing/postprocessing Skills with target solver Skills where needed. |
| Open-source modeling and FEM chain | FEP-Agent-Hub: FreeCAD, Elmer FEM, ParaView MCPs | Plan geometry → mesh → solve → postprocess and verify each stage. |
| Molecular dynamics / atomistic simulation and postprocessing | LAMMPS MCP, OVITO MCP | LAMMPS for simulation; OVITO for result postprocessing. |
| Other listed repository solvers | Inspect `hub/MCP/` project docs and actual MCP tools before choosing | Load matching `hub/Skill/` Skills; never infer runtime availability from a folder name. |

## WindowsPoem and this plugin boundary

The current plugin package declares Fluent, Workbench/Mechanical, and AEDT MCPs in a static `activateMcp` command list. WindowsPoem connects those declared servers when `/cae` is invoked; this Skill selects which tools to use after activation. WindowsPoem's `ListConnectors` reports configured connectors only; it does not discover arbitrary servers, install packages, or connect a server. If a suitable additional connector is already configured, inspect whether its tools are exposed and use the host's actual connection workflow when available. A Skill cannot dynamically register an undeclared MCP by itself. If the connector is not configured and no host connection/install action is exposed, report that limit and continue independent work. Never imply the Skill itself installed or started an undeclared server.

## Safety and completion

- Do not launch a solver while the physical interpretation or acceptance target is unresolved.
- Reuse a uniquely identified safe session; never guess AEDT PID/port or choose among ambiguous live sessions.
- Keep inputs untouched and use a separate run directory.
- A submitted job is not a successful result. Inspect native status, logs, convergence, conservation/balance, and expected output files.
- Report actual MCP and Skill names used, product/version, assumptions, evidence, limitations, and any unavailable step.
