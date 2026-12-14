#!/usr/bin/env python3
"""Recursively sort the keys of a locale JSON file.

Usage:
    python scripts/i18n-sort-locale-keys.py [input.json] [output.json]

With no arguments it rewrites the GUI en-US locale in place.
"""

import json
import sys
from pathlib import Path

DEFAULT_LOCALE = (
    Path(__file__).resolve().parent.parent
    / "crates/poem-gui/ui/src/locales/en-US.json"
)


def sort_dict_recursively(obj):
    if isinstance(obj, dict):
        return {key: sort_dict_recursively(value) for key, value in sorted(obj.items())}
    if isinstance(obj, list):
        return [sort_dict_recursively(item) for item in obj]
    return obj


def sort_json_full(input_file: str, output_file: str) -> None:
    try:
        with open(input_file, "r", encoding="utf-8") as handle:
            data = json.load(handle)
    except Exception as error:  # noqa: BLE001 - CLI helper
        print(f"读取文件失败: {error}")
        sys.exit(1)

    with open(output_file, "w", encoding="utf-8") as handle:
        json.dump(sort_dict_recursively(data), handle, indent=2, ensure_ascii=False)
    print(f"完成！已保存至 {output_file}")


if __name__ == "__main__":
    source = Path(sys.argv[1]) if len(sys.argv) > 1 else DEFAULT_LOCALE
    target = Path(sys.argv[2]) if len(sys.argv) > 2 else source
    sort_json_full(str(source), str(target))
