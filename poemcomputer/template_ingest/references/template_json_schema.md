# template.json Schema

This document describes the simplified schema for `template.json` in a slide-template asset library.

## Top-Level Fields

| Field | Type | Description |
|-------|------|-------------|
| `template_id` | string | Unique template identifier (e.g. `ppt_template_01`) |
| `template_name` | string | Human-readable display name |
| `source_pptx` | string | Original PPTX filename |
| `version` | string | Schema version (currently `"1.0"`) |
| `aspect_ratio` | string | Slide aspect ratio (e.g. `"16:9"`) |
| `pages` | array | Classified slide page objects (empty after ingest) |

Do **not** add extra top-level fields.

## Page Object Fields

Each entry in `pages` must contain exactly these fields:

| Field | Type | Description |
|-------|------|-------------|
| `page_id` | string | Unique ID, format: `{template_id}/{relative_path_without_ext}` |
| `path` | string | Relative path to the classified image (e.g. `title/title_001.jpg`) |
| `source_slide` | string | Relative path to the original rendered slide (e.g. `raw_slides/slide_001.jpg`) |
| `type` | string | One of the fixed top-level categories |
| `subtype` | string | Relationship sub-type (`relation_1`, `relation_2`, `relation_3`) or `""` |
| `description` | string | Detailed English description of the slide |

Do **not** add extra fields to page objects (no `layout`, `style`, `slots`, `negative_constraints`, etc.).

## Fixed Categories for `type`

```
title, image_text, timeline, people, relationship,
section_divider, chart, quote, ending, misc
```

## `subtype` Rules

- For `type: "relationship"`, set `subtype` to `relation_1`, `relation_2`, or `relation_3`.
- For all other types, `subtype` must be an empty string `""`.

## `description` — Primary Information Field

All slide metadata (visual style, layout, suitable content, text capacity, restrictions) belongs in the single `description` string. Keep it detailed but concise, in English.

## Example

```json
{
  "template_id": "ppt_template_01",
  "template_name": "ppt_template_01",
  "source_pptx": "demo_template.pptx",
  "version": "1.0",
  "aspect_ratio": "16:9",
  "pages": [
    {
      "page_id": "ppt_template_01/title/title_001",
      "path": "title/title_001.jpg",
      "source_slide": "raw_slides/slide_001.jpg",
      "type": "title",
      "subtype": "",
      "description": "Bold centered title on a dark gradient background. Large headline area (up to 8 words) with a subtitle line below. Suitable for presentation openers. Avoid long paragraphs or dense bullet lists."
    }
  ]
}
```
