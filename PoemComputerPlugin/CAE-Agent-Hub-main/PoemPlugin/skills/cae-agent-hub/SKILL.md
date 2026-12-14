---
name: cae-agent-hub
description: Route engineering simulation tasks to the CAE Agent Hub solver-specific skills, inspect available WindowsPoem MCP tools, and require traceable solver and physics evidence. Use when users ask to create, run, validate, or explain a CAE/FEA/CFD/multiphysics workflow.
---

# CAE Agent Hub for WindowsPoem

Use this skill as the entry point for engineering simulation work. Select one or more specialist skills shipped alongside this file, then work only through tools actually exposed in the current WindowsPoem session.

## Route by intent

- Abaqus: use the Abaqus master skill, then route to static, modal, dynamic, thermal, contact, fatigue, or optimization skills.
- Ansys Fluent: use `run-fluent-autoclave` only when the requested model matches its documented autoclave case; otherwise use it as a reference, not as a universal CFD recipe.
- Mechanical / Workbench: use the Ansys structural and Workbench skills for supported structural workflows.
- Open-source finite elements: use CalculiX skills for `.inp` decks and the FEP Agent Hub skill for the documented FreeCAD → Gmsh/Elmer → ParaView workflows.
- Multiphysics and electromagnetic analysis: use the relevant COMSOL, CST, AEDT, or Peridigm skills only within their stated physics, solver, and validation limits.
- Molecular dynamics and atomistic post-processing: use LAMMPS and OVITO skills.
- Rigid-body dynamics: use the Adams skill and follow its stated validation status.

## Before running a solver

1. Inspect the current WindowsPoem MCP tool list. A bundled skill is workflow guidance; it does not install a solver, license, Python environment, MCP server, or application bridge.
2. Identify required inputs and units. Ask focused questions when geometry, material, loads, boundary conditions, initial conditions, or acceptance criteria are missing.
3. Read the selected skill's references and scripts before relying on them. Some source workflows refer to supporting repository MCP documentation that is not bundled into this plugin; if a required reference is unavailable, report that and use the repository checkout or its installation guide.
4. Create a new, clearly named run directory. Keep user source models unchanged and write derived files, logs, and exports into the run directory.
5. Use solver-native completion evidence and independent physical checks. Never infer success from a result file alone or present a demonstration case as a validated design.

## Report

State the solver and version when known, the actual inputs and assumptions, the files and tools used, completion status, numerical and physical checks, results with units, limitations, and any missing evidence. Distinguish `not configured`, `not run`, `failed`, and `verified` outcomes.
