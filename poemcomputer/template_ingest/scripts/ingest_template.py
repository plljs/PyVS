#!/usr/bin/env python3
"""Ingest a PPTX template into a structured slide-template asset library."""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

PACKAGE_ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(PACKAGE_ROOT))

from template_ingest.manifest import init_template_dir
from template_ingest.render import pptx_to_images


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description=(
            "Initialize a template asset library and render PPTX slides to images."
        )
    )
    parser.add_argument(
        "--pptx",
        required=True,
        help="Path to the source PPTX template file.",
    )
    parser.add_argument(
        "--output-dir",
        required=True,
        help="Output directory for the template asset library.",
    )
    parser.add_argument(
        "--template-id",
        required=True,
        help="Unique template identifier (e.g. ppt_template_01).",
    )
    parser.add_argument(
        "--template-name",
        default=None,
        help="Human-readable template name. Defaults to --template-id.",
    )
    parser.add_argument(
        "--aspect-ratio",
        default="16:9",
        help="Slide aspect ratio for the manifest. Default: 16:9.",
    )
    parser.add_argument(
        "--format",
        choices=["jpg", "png"],
        default="jpg",
        help="Rendered slide image format. Default: jpg.",
    )
    parser.add_argument(
        "--zoom",
        type=float,
        default=2.0,
        help="PDF render zoom factor. Default: 2.0.",
    )
    parser.add_argument(
        "--keep-pdf",
        action="store_true",
        help="Keep the intermediate PDF next to the template directory.",
    )
    parser.add_argument(
        "--force",
        action="store_true",
        help="Overwrite existing template.json and rendered slide images.",
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)

    pptx_path = Path(args.pptx).resolve()
    output_dir = Path(args.output_dir).resolve()

    if not pptx_path.exists():
        print(f"Error: PPTX file not found: {pptx_path}", file=sys.stderr)
        return 1

    try:
        manifest_path = init_template_dir(
            output_dir=output_dir,
            template_id=args.template_id,
            source_pptx=pptx_path.name,
            template_name=args.template_name,
            aspect_ratio=args.aspect_ratio,
            force=args.force,
        )

        raw_slides_dir = output_dir / "raw_slides"
        images = pptx_to_images(
            pptx_path=pptx_path,
            output_dir=raw_slides_dir,
            image_format=args.format,
            zoom=args.zoom,
            keep_pdf=args.keep_pdf,
            force=args.force,
        )
    except (FileNotFoundError, ValueError, RuntimeError, ImportError, OSError) as exc:
        print(f"Error: {exc}", file=sys.stderr)
        return 1

    print("Template ingest completed.")
    print()
    print(f"Template directory: {output_dir}")
    print(f"Manifest: {manifest_path}")
    print(f"Raw slides directory: {raw_slides_dir}")
    print(f"Rendered slides: {len(images)}")
    print(f"Image format: {args.format}")
    print()
    print("Next step:")
    print(
        "Use an agent/VLM to inspect raw_slides, classify pages, "
        "copy images into category folders, and fill template.json."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
