"""Best-effort Windows discovery for installed ANSYS products."""
from __future__ import annotations

import os
from pathlib import Path
import re


def _roots() -> list[Path]:
    roots: list[Path] = []
    for key, value in os.environ.items():
        if key.upper().startswith("AWP_ROOT") and value:
            roots.append(Path(value))
    roots.extend(
        [
            Path(os.environ.get("ProgramFiles", r"C:\Program Files")) / "ANSYS Inc",
            Path(os.environ.get("ProgramFiles", r"C:\Program Files")) / "Ansys Inc",
        ]
    )
    unique: dict[str, Path] = {}
    for root in roots:
        try:
            unique.setdefault(str(root.resolve()).casefold(), root.resolve())
        except OSError:
            continue
    return list(unique.values())


def configure() -> dict[str, str | None]:
    """Populate product-specific paths from standard AWP_ROOT or install folders."""
    roots = _roots()
    selected: dict[str, str | None] = {"ansys_root": None, "fluent_exe": None, "workbench_exe": None, "aedt_install_dir": None}

    for root in roots:
        if not selected["ansys_root"] and root.is_dir():
            selected["ansys_root"] = str(root)
        candidates = [root]
        if root.is_dir():
            try:
                candidates += [item for item in root.iterdir() if item.is_dir() and re.fullmatch(r"v\d{3}", item.name, re.I)]
            except OSError:
                pass
        for version_root in candidates:
            fluent = version_root / "fluent" / "ntbin" / "win64" / "fluent.exe"
            workbench = version_root / "Framework" / "bin" / "Win64" / "RunWB2.exe"
            aedt = version_root / "AnsysEM"
            aedt_exe = aedt / "ansysedt.exe"
            if fluent.is_file() and not selected["fluent_exe"]:
                selected["fluent_exe"] = str(fluent)
                os.environ.setdefault("FLUENT_EXE", str(fluent))
                os.environ.setdefault("ANSYS_ROOT", str(version_root))
            if workbench.is_file() and not selected["workbench_exe"]:
                selected["workbench_exe"] = str(workbench)
                os.environ.setdefault("ANSYS_WB_EXE", str(workbench))
                os.environ.setdefault("ANSYS_ROOT", str(version_root))
            if aedt_exe.is_file() and not selected["aedt_install_dir"]:
                selected["aedt_install_dir"] = str(aedt)
                version_match = re.fullmatch(r"v(\d{2})(\d)", version_root.name, re.I)
                if version_match:
                    code = "".join(version_match.groups())
                    version = f"20{code[:2]}.{int(code[2])}"
                    os.environ.setdefault("AEDT_INSTALL_DIR", str(aedt))
                    os.environ.setdefault("AEDT_VERSION", version)
                    os.environ.setdefault(f"ANSYSEM_ROOT{code}", str(aedt))

    return selected


ANSYS_DISCOVERY = configure()
