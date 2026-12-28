#!/usr/bin/env python3
"""Plan 11 authored cues, resume a run, or master one take into its staging pack."""

from __future__ import annotations

import argparse
import os
import re
import tempfile
from pathlib import Path

from sound_pack import (
    CUES,
    TRIM,
    available_id,
    check_tools,
    cli,
    config_dir,
    ffmpeg,
    inspect_clip,
    inspect_pack,
    manifest,
    measure,
    read_json,
    read_manifest,
    regular_file,
    write_json,
)


def check_image(path: Path) -> None:
    regular_file(path)
    if path.stat().st_size > 8 * 1024 * 1024:
        raise ValueError("image exceeds 8 MiB")
    try:
        from PIL import Image
    except ImportError:
        raise ValueError("Pillow is required for image input")
    try:
        with Image.open(path, formats=["PNG", "JPEG"]) as image:
            if not image.convert("RGBA").getchannel("A").getbbox():
                raise ValueError("image is fully transparent")
    except (OSError, Image.DecompressionBombError) as exc:
        raise ValueError(f"cannot decode {path} as PNG or JPEG") from exc


def slugify(name: str) -> str:
    if not name.isascii():
        try:
            from pypinyin import lazy_pinyin
        except ImportError:
            raise ValueError("supply --id or install pypinyin for automatic transliteration")
        name = "-".join(lazy_pinyin(name))
    return re.sub("[^a-z0-9]+", "-", name.lower()).strip("-")


def new_run(args: argparse.Namespace) -> Path:
    profile = (args.profile or "").strip()
    if not profile or len(profile) > 2000:
        raise ValueError("provide a --profile of 1 to 2000 characters describing the sound")
    if args.image:
        check_image(args.image.expanduser())
    name = args.display_name.strip()
    base = args.id if args.id is not None else slugify(name)
    data = manifest(base, name)
    data["id"] = available_id(config_dir() / "sounds", base)
    plan = {"id": data["id"], "displayName": name, "profile": profile, "cues": {}}
    for key, cue in CUES.items():
        plan["cues"][key] = {
            "file": cue.filename,
            "target_seconds": [cue.low, cue.high],
            "seconds": round((cue.low + cue.high) / 2, 1),
            "caption": {
                "description": (
                    f"{profile}. {cue.role}. One close, dry sound effect, immediate onset, "
                    "short natural decay. No speech, music or background noise."
                )
            },
        }

    run = Path(tempfile.mkdtemp(prefix="copet-sounds-"))
    (run / "sources").mkdir()
    (run / "pack").mkdir()
    write_json(run / "plan.json", plan)
    write_json(run / "pack" / "sound.json", data)
    return run


def master(run: Path, key: str, source: Path, replace: bool) -> dict:
    cue = CUES[key]
    target = run / "pack" / cue.filename
    if target.is_symlink() or (target.exists() and not replace):
        raise ValueError(f"{target.name} exists, only use --replace to repair this cue")
    source = source.expanduser()
    regular_file(source)
    if source.resolve().parent == target.parent.resolve():
        raise ValueError("use an original take outside pack/")
    loudness, peak, _ = measure(source, trim=True)
    # Leave some headroom for MP3 overshoot. Never clip to reach the target LUFS.
    gain = min(-16 - loudness, -2 - peak)
    with tempfile.TemporaryDirectory(dir=run) as scratch:
        candidate = Path(scratch) / cue.filename
        ffmpeg(
            source,
            f"{TRIM},volume={gain:.3f}dB",
            "-c:a",
            "libmp3lame",
            "-b:a",
            "96k",
            str(candidate),
        )
        stats, _ = inspect_clip(candidate, cue)
        if replace:
            candidate.replace(target)
        else:
            # Atomic no-clobber publication within this run.
            os.link(candidate, target)
    return {"status": "prepared", "clip": key, "file": str(target), **stats}


def prepare() -> dict:
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--display-name", help="Start a new run with this localized name")
    mode.add_argument("--resume", type=Path, help="Show pending cues or process one take")
    parser.add_argument("--id", help="Optional ASCII slug, e.g. xiao-ju")
    parser.add_argument("--profile", help="Shared sound character inferred from the request")
    parser.add_argument(
        "--image", type=Path, help="Optional PNG/JPEG reference to validate locally"
    )
    parser.add_argument("--clip", choices=CUES)
    parser.add_argument(
        "--source", type=Path, help="Original recorded or generated audio for --clip"
    )
    parser.add_argument("--replace", action="store_true", help="Repair only the specified cue")
    args = parser.parse_args()
    if args.resume and any(x is not None for x in (args.id, args.profile, args.image)):
        parser.error("resume uses the existing name, id and profile")
    if (
        bool(args.clip) != bool(args.source)
        or (args.replace and not args.clip)
        or (args.clip and not args.resume)
    ):
        parser.error("use --resume RUN --clip KEY --source AUDIO [--replace]")
    check_tools()
    run = args.resume.expanduser().resolve() if args.resume else new_run(args)
    plan = read_json(run / "plan.json")
    pack = run / "pack"
    data = read_manifest(pack)
    if (data["id"], data["displayName"]) != (plan.get("id"), plan.get("displayName")):
        raise ValueError("pack identity differs from plan.json")
    if args.clip:
        return master(run, args.clip, args.source, args.replace)

    report = inspect_pack(pack)
    return {
        "status": "in_progress" if report["errors"] else "validated",
        "id": data["id"],
        "run_dir": str(run),
        "plan": str(run / "plan.json"),
        "pack_dir": str(pack),
        "ready": list(report["clips"]),
        "pending": report["errors"],
    }


if __name__ == "__main__":
    raise SystemExit(cli(prepare))
