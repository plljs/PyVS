# template_ingest

Convert a PowerPoint (`.pptx`) template into a structured slide-template asset library for later AI slide generation.

This package only implements **template ingest** — it does not implement `ppt_generate`, web backends, or automatic VLM classification.

## Installation

```bash
pip install -r requirements.txt
```

## Microsoft PowerPoint Dependency (Windows)

Slide rendering uses **PowerPoint COM automation** on Windows to export PPTX → PDF. Requirements:

- Windows OS
- Microsoft PowerPoint installed
- `pywin32` (included in `requirements.txt`)

PowerPoint is launched headlessly via COM, exports a PDF, then PyMuPDF renders each page to an image.

## Usage

Run a single command to create the directory structure, generate `template.json`, and render all slides:

```bash
python scripts/ingest_template.py \
  --pptx demo_template.pptx \
  --output-dir data/templates/ppt_template_01 \
  --template-id ppt_template_01
```

Optional flags:

| Flag | Default | Description |
|------|---------|-------------|
| `--template-name` | same as `--template-id` | Display name |
| `--aspect-ratio` | `16:9` | Aspect ratio in manifest |
| `--format` | `jpg` | Output image format (`jpg` or `png`) |
| `--zoom` | `2.0` | PDF render zoom factor |
| `--keep-pdf` | off | Keep intermediate PDF |
| `--force` | off | Overwrite existing manifest and images |

The script can be run from any working directory.

## What Happens After Ingest

1. Standard category directories are created (empty except `raw_slides/`).
2. A base `template.json` is written with an empty `pages` array.
3. Every PPTX slide is rendered to `raw_slides/slide_NNN.jpg`.

## Filling template.json (Agent / VLM Step)

After ingest, an agent or VLM should:

1. Inspect images in `raw_slides/`.
2. Classify each slide into a fixed category.
3. Copy images into the matching category folder.
4. Add page entries to `template.json` following the schema in `references/template_json_schema.md`.

See `SKILL.md` for the full agent workflow and constraints.

## Skill Discovery

`SKILL.md` must be located at the skill package root:

```text
skill_packages/template_ingest/SKILL.md
```

For compatibility with different agent skill discovery mechanisms, identical copies also exist at:

```text
.agents/skills/template_ingest/
.claude/skills/template_ingest/
```

During the current testing phase these are **direct copies**, not symlinks. When you modify `skill_packages/template_ingest/`, sync the copies to `.agents` and `.claude`.

## Scope

- **Implemented**: `template_ingest` — directory init, PPTX rendering, base manifest.
- **Not implemented**: `ppt_generate`, web backend, automatic VLM classification.
