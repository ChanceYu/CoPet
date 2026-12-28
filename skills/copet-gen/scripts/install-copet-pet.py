#!/usr/bin/env python3
"""Plan a hatch-pet ID or validate and install its finished WebP package."""

from __future__ import annotations

import argparse
import json
import os
import re
import sys
import tempfile
from io import BytesIO
from pathlib import Path

SPRITE = "spritesheet.webp"


def arguments() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--plan-name", help="Suggest an unused ID before starting hatch-pet")
    action.add_argument("--source-pet-dir", type=Path, help="Completed hatch-pet package")
    action.add_argument("--run-summary", type=Path, help="hatch-pet qa/run-summary.json")
    parser.add_argument("--pet-id", help="ASCII slug override for --plan-name")
    parser.add_argument(
        "--copet-config-dir",
        type=Path,
        default=os.getenv("COPET_CONFIG_DIR") or Path.home() / ".copet",
    )
    parser.add_argument("--dry-run", action="store_true", help="Validate without writing")
    parser.add_argument("--json", action="store_true", help="Return machine-readable results")
    args = parser.parse_args()
    if args.pet_id is not None and args.plan_name is None:
        parser.error("--pet-id is only valid with --plan-name")
    return args


def read_object(path: Path) -> dict:
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"expected a regular file: {path}")
    data = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(data, dict):
        raise TypeError(f"expected a JSON object: {path}")
    return data


def required_text(data: dict, key: str) -> str:
    value = data.get(key)
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"missing or invalid {key}")
    return value


def available_id(base: str, *roots: Path) -> str:
    candidate = base
    suffix = 2
    while any(os.path.lexists(root / candidate) for root in roots):
        candidate = f"{base}-{suffix}"
        suffix += 1
    return candidate


def plan_name(name: str, slug: str | None, pets: Path) -> dict:
    if not name.strip():
        raise ValueError("display name cannot be empty")
    if slug is None:
        words = name
        if not name.isascii():
            try:
                from pypinyin import lazy_pinyin
            except ImportError:
                raise ValueError(
                    "supply --pet-id or install pypinyin for automatic transliteration"
                )
            words = "-".join(lazy_pinyin(name))
        slug = re.sub("[^a-z0-9]+", "-", words.lower()).strip("-")
    if not re.fullmatch("[a-z0-9]+(?:-[a-z0-9]+)*", slug):
        raise ValueError("supply a lowercase ASCII --pet-id, e.g. xiao-ju")
    codex = Path(os.getenv("CODEX_HOME") or Path.home() / ".codex").expanduser() / "pets"
    pet_id = available_id(slug, codex, pets)
    return {
        "status": "planned",
        "display_name": name.strip(),
        "pet_id": pet_id,
        "collision": pet_id != slug,
        "source_pet_dir": str(codex / pet_id),
    }


def completed_run(summary_path: Path) -> tuple[Path, Path]:
    summary = read_object(summary_path.expanduser())
    if summary.get("ok") is not True:
        raise ValueError(f"hatch-pet run is incomplete: {summary_path}")
    for key in ("validation", "review"):
        report = read_object(Path(required_text(summary, key)).expanduser())
        if report.get("ok") is not True or report.get("errors"):
            raise ValueError(f"hatch-pet {key} did not pass: {summary_path}")
    return Path(required_text(summary, "package")), Path(required_text(summary, "spritesheet"))


def load_package(source: Path, original: Path | None) -> tuple[dict, bytes]:
    source = source.expanduser()
    if source.is_symlink() or not source.is_dir():
        raise ValueError(f"expected a package directory: {source}")
    data = read_object(source / "pet.json")
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]*", required_text(data, "id")):
        raise ValueError("invalid pet.json id")
    required_text(data, "displayName")
    for key in ("slug", "description"):
        if not isinstance(data.get(key, ""), str):
            raise TypeError(f"invalid pet.json {key}")
    if data.get("spritesheetPath", SPRITE) != SPRITE:
        raise ValueError(f"expected spritesheetPath to be {SPRITE}")
    if not isinstance(data.get("builtIn", False), bool):
        raise TypeError("invalid pet.json builtIn")
    metadata = data.get("copet")
    if metadata is not None and (
        not isinstance(metadata, dict) or metadata.get("sound") is not None
    ):
        raise ValueError("expected a hatch-pet package without embedded sounds")

    def dimension(key: str, default: int) -> int:
        value = data.get(key, default)
        if type(value) is not int or value <= 0:
            raise ValueError(f"invalid pet.json {key}")
        return value

    columns = dimension("gridColumns", 8)
    rows = dimension("gridRows", 11 if dimension("spriteVersionNumber", 1) == 2 else 9)
    if columns != 8 or rows not in (9, 11):
        raise ValueError("expected an 8x9 or 8x11 CoPet grid")
    size = (columns * dimension("frameWidth", 192), rows * dimension("frameHeight", 208))
    image_path = source / SPRITE
    if image_path.is_symlink() or not image_path.is_file():
        raise ValueError(f"missing or linked {SPRITE}")
    content = image_path.read_bytes()
    if original is not None and original.expanduser().read_bytes() != content:
        raise ValueError("packaged sprite differs from the validated hatch-pet run")
    try:
        from PIL import Image, features
    except ImportError:
        raise ValueError("Pillow with WebP support is required to validate the sprite")
    if not features.check("webp"):
        raise ValueError("this Pillow installation does not support WebP")
    try:
        with Image.open(BytesIO(content), formats=["WEBP"]) as image:
            if image.size != size or image.is_animated:
                raise ValueError(f"expected a static {size[0]}x{size[1]} WebP spritesheet")
            image.load()
            if "A" not in image.getbands():
                raise ValueError("sprite has no alpha channel")
            low, high = image.getchannel("A").getextrema()
            if low == 255 or high == 0:
                raise ValueError("sprite must contain both visible artwork and transparency")
    except (OSError, Image.DecompressionBombError) as exc:
        raise ValueError(f"cannot decode {image_path} as WebP") from exc
    return data, content


def install(pets: Path, manifest: dict, sprite: bytes, dry_run: bool) -> dict:
    base = manifest["id"]
    pet_id = available_id(base, pets)
    if not dry_run:
        # CoPet enumerates every directory under pets, including hidden directories.
        pets.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=pets.parent, prefix=".copet-pet-") as tmp:
            stage = Path(tmp) / "package"
            stage.mkdir()
            (stage / SPRITE).write_bytes(sprite)
            while True:
                pet_id = available_id(base, pets)
                target = pets / pet_id
                installed = dict(manifest, id=pet_id)
                (stage / "pet.json").write_text(
                    json.dumps(installed, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
                )
                try:
                    stage.rename(target)
                except OSError:
                    if os.path.lexists(target):
                        continue  # A simultaneous installer claimed this ID.
                    raise
                try:
                    if (
                        read_object(target / "pet.json") != installed
                        or (target / SPRITE).read_bytes() != sprite
                    ):
                        raise ValueError(f"installed package verification failed: {target}")
                except Exception:
                    target.rename(stage)
                    raise
                break
    return {
        "status": "validated" if dry_run else "installed",
        "source_pet_id": base,
        "installed_pet_id": pet_id,
        "installed_pet_dir": str(pets / pet_id),
        "collision": pet_id != base,
        "display_name": manifest["displayName"],
    }


def main() -> int:
    args = arguments()
    try:
        pets = args.copet_config_dir.expanduser().resolve() / "pets"
        if args.plan_name is not None:
            result = plan_name(args.plan_name, args.pet_id, pets)
        else:
            source, original = (
                completed_run(args.run_summary) if args.run_summary else (args.source_pet_dir, None)
            )
            manifest, sprite = load_package(source, original)
            result = install(pets, manifest, sprite, args.dry_run)
    except (OSError, ValueError, TypeError, RuntimeError) as exc:
        message = str(exc)
        if args.json:
            print(json.dumps({"status": "error", "error": message}, ensure_ascii=False))
        else:
            print(f"error={message}", file=sys.stderr)
        return 1

    if args.json:
        print(json.dumps(result, ensure_ascii=False))
    else:
        for key, value in result.items():
            print(f"{key}={str(value).lower() if isinstance(value, bool) else value}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
