"""Template manifest creation and directory initialization."""

from __future__ import annotations

import json
from pathlib import Path

from .constants import STANDARD_DIRECTORIES, TEMPLATE_VERSION


def create_template_manifest(
    template_id: str,
    template_name: str | None = None,
    source_pptx: str | None = None,
    aspect_ratio: str = "16:9",
) -> dict:
    """Return a base template manifest dictionary."""
    return {
        "template_id": template_id,
        "template_name": template_name or template_id,
        "source_pptx": source_pptx or "",
        "version": TEMPLATE_VERSION,
        "aspect_ratio": aspect_ratio,
        "pages": [],
    }


def init_template_dir(
    output_dir: Path,
    template_id: str,
    source_pptx: str | None = None,
    template_name: str | None = None,
    aspect_ratio: str = "16:9",
    force: bool = False,
) -> Path:
    """Create standard directories and write template.json.

    Returns the path to template.json.
  """
    output_dir = Path(output_dir)
    manifest_path = output_dir / "template.json"

    for relative_dir in STANDARD_DIRECTORIES:
        (output_dir / relative_dir).mkdir(parents=True, exist_ok=True)

    if manifest_path.exists() and not force:
        return manifest_path

    manifest = create_template_manifest(
        template_id=template_id,
        template_name=template_name,
        source_pptx=source_pptx,
        aspect_ratio=aspect_ratio,
    )

    output_dir.mkdir(parents=True, exist_ok=True)
    with manifest_path.open("w", encoding="utf-8") as f:
        json.dump(manifest, f, ensure_ascii=False, indent=2)
        f.write("\n")

    return manifest_path
