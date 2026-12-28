#!/usr/bin/env python3
"""Check a staged or installed CoPet sound pack, including decoded audio."""

import argparse
from pathlib import Path

from sound_pack import cli, inspect_pack


def validate() -> dict:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pack-dir", type=Path, required=True)
    parser.add_argument("--installed", action="store_true", help="Also require folder name == id")
    args = parser.parse_args()
    return inspect_pack(args.pack_dir.expanduser(), args.installed)


if __name__ == "__main__":
    raise SystemExit(cli(validate))
