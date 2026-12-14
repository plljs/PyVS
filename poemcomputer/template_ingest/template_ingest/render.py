"""PPTX to image rendering via PowerPoint COM and PyMuPDF."""

from __future__ import annotations

import platform
import tempfile
from pathlib import Path

import fitz

# PowerPoint ExportAsFixedFormat constants
_PP_FIXED_FORMAT_TYPE_PDF = 2
_PP_FIXED_FORMAT_INTENT_SCREEN = 1


def _require_windows_com() -> None:
    if platform.system() != "Windows":
        raise RuntimeError(
            "PPTX to PDF conversion requires Windows with Microsoft PowerPoint "
            "installed (COM automation)."
        )

    try:
        import win32com.client  # noqa: F401
    except ImportError as exc:
        raise ImportError(
            "pywin32 is required for PowerPoint COM export. "
            "Install it with: pip install pywin32"
        ) from exc


def convert_pptx_to_pdf(
    pptx_path: Path,
    output_dir: Path,
) -> Path:
    """Convert a PPTX file to PDF using PowerPoint COM automation."""
    _require_windows_com()
    import win32com.client
    from pywintypes import com_error

    pptx_path = Path(pptx_path).resolve()
    output_dir = Path(output_dir).resolve()

    if not pptx_path.exists():
        raise FileNotFoundError(f"PPTX file not found: {pptx_path}")

    output_dir.mkdir(parents=True, exist_ok=True)
    pdf_path = output_dir / f"{pptx_path.stem}.pdf"

    powerpoint = None
    presentation = None
    try:
        powerpoint = win32com.client.Dispatch("PowerPoint.Application")
        try:
            powerpoint.Visible = 0
        except com_error:
            powerpoint.Visible = 1

        presentation = powerpoint.Presentations.Open(
            str(pptx_path),
            ReadOnly=True,
            Untitled=False,
            WithWindow=False,
        )
        presentation.ExportAsFixedFormat(
            str(pdf_path),
            _PP_FIXED_FORMAT_TYPE_PDF,
            Intent=_PP_FIXED_FORMAT_INTENT_SCREEN,
            FrameSlides=False,
        )
    except com_error as exc:
        raise RuntimeError(
            "PowerPoint COM failed to export PDF. "
            "Ensure Microsoft PowerPoint is installed and the PPTX file is valid. "
            f"Details: {exc}"
        ) from exc
    finally:
        if presentation is not None:
            presentation.Close()
        if powerpoint is not None:
            powerpoint.Quit()

    if not pdf_path.exists():
        raise RuntimeError(
            f"PDF output not found after PowerPoint export: {pdf_path}"
        )

    return pdf_path


def render_pdf_to_images(
    pdf_path: Path,
    output_dir: Path,
    image_format: str = "jpg",
    zoom: float = 2.0,
    force: bool = False,
) -> list[Path]:
    """Render each PDF page to an image file."""
    pdf_path = Path(pdf_path).resolve()
    output_dir = Path(output_dir).resolve()

    if image_format not in ("jpg", "png"):
        raise ValueError(
            f"Unsupported image format: {image_format!r}. Use 'jpg' or 'png'."
        )

    if not pdf_path.exists():
        raise FileNotFoundError(f"PDF file not found: {pdf_path}")

    output_dir.mkdir(parents=True, exist_ok=True)

    ext = image_format
    matrix = fitz.Matrix(zoom, zoom)
    image_paths: list[Path] = []

    with fitz.open(pdf_path) as doc:
        for page_index in range(len(doc)):
            slide_num = page_index + 1
            image_path = output_dir / f"slide_{slide_num:03d}.{ext}"

            if image_path.exists() and not force:
                image_paths.append(image_path)
                continue

            page = doc.load_page(page_index)
            pixmap = page.get_pixmap(matrix=matrix, alpha=False)

            if image_format == "jpg":
                pixmap.save(str(image_path), output="jpeg")
            else:
                pixmap.save(str(image_path))

            image_paths.append(image_path)

    return image_paths


def pptx_to_images(
    pptx_path: Path,
    output_dir: Path,
    image_format: str = "jpg",
    zoom: float = 2.0,
    keep_pdf: bool = False,
    force: bool = False,
) -> list[Path]:
    """Convert PPTX to slide images via an intermediate PDF."""
    pptx_path = Path(pptx_path).resolve()
    output_dir = Path(output_dir).resolve()

    if not pptx_path.exists():
        raise FileNotFoundError(f"PPTX file not found: {pptx_path}")

    if image_format not in ("jpg", "png"):
        raise ValueError(
            f"Unsupported image format: {image_format!r}. Use 'jpg' or 'png'."
        )

    if keep_pdf:
        pdf_dir = output_dir.parent
        pdf_dir.mkdir(parents=True, exist_ok=True)
        pdf_path = convert_pptx_to_pdf(pptx_path, pdf_dir)
    else:
        with tempfile.TemporaryDirectory() as tmp_dir:
            pdf_path = convert_pptx_to_pdf(pptx_path, Path(tmp_dir))
            return render_pdf_to_images(
                pdf_path=pdf_path,
                output_dir=output_dir,
                image_format=image_format,
                zoom=zoom,
                force=force,
            )

    return render_pdf_to_images(
        pdf_path=pdf_path,
        output_dir=output_dir,
        image_format=image_format,
        zoom=zoom,
        force=force,
    )
