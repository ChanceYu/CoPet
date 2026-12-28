#!/usr/bin/env python3
"""Install a complete CoPet sound pack without overwriting an existing pack."""

from __future__ import annotations

import argparse
import os
import shutil
import tempfile
from pathlib import Path

from sound_pack import (
    CUES,
    available_id,
    cli,
    config_dir,
    inspect_pack,
    manifest,
    read_manifest,
    write_json,
)


def install() -> dict:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pack-dir", type=Path, required=True)
    parser.add_argument("--copet-config-dir", type=Path, default=config_dir())
    parser.add_argument("--dry-run", action="store_true")
    args = parser.parse_args()
    source = args.pack_dir.expanduser()
    report = inspect_pack(source)
    if report["errors"]:
        return report

    sounds = args.copet_config_dir.expanduser().resolve() / "sounds"
    base = report["id"]
    pack_id = available_id(sounds, base)
    if not args.dry_run:
        sounds.mkdir(parents=True, exist_ok=True)
        # Copy from temporary storage first. Only the final rename must be on one volume.
        with tempfile.TemporaryDirectory(dir=sounds.parent, prefix=".copet-sound-") as tmp:
            stage = Path(tmp) / "package"
            stage.mkdir()
            for cue in CUES.values():
                shutil.copyfile(source / cue.filename, stage / cue.filename, follow_symlinks=False)
            write_json(stage / "sound.json", manifest(base, report["display_name"]))
            copied = inspect_pack(stage)
            if copied["errors"]:
                return copied
            while True:
                pack_id = available_id(sounds, base)
                target = sounds / pack_id
                installed = manifest(pack_id, report["display_name"])
                write_json(stage / "sound.json", installed)
                try:
                    stage.rename(target)
                except OSError:
                    if os.path.lexists(target):
                        continue
                    raise
                try:
                    if read_manifest(target, installed=True) != installed:
                        raise ValueError(f"installed sound.json verification failed: {target}")
                    for cue in CUES.values():
                        if (target / cue.filename).read_bytes() != (
                            source / cue.filename
                        ).read_bytes():
                            raise ValueError(f"installed {cue.filename} differs from source")
                except Exception:
                    target.rename(stage)
                    raise
                break
    return {
        "status": "validated" if args.dry_run else "installed",
        "source_sound_pack_id": base,
        "installed_sound_pack_id": pack_id,
        "installed_sound_pack_dir": str(sounds / pack_id),
        "collision": pack_id != base,
        "display_name": report["display_name"],
        "clip_count": len(report["clips"]),
    }


if __name__ == "__main__":
    raise SystemExit(cli(install))
