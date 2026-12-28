"""The CoPet v1 cue sheet, manifest and audio checks shared by the three CLIs."""

from __future__ import annotations

import json
import math
import os
import re
import shutil
import subprocess
from pathlib import Path
from typing import NamedTuple


class Cue(NamedTuple):
    group: str
    filename: str
    role: str
    low: float
    high: float


# Filenames and keys are fixed. Timing ranges guide creation and yield warnings only.
INTERACTION = "interactionSounds"
AGENT = "agentSounds"
CUES = {
    "click": Cue(
        INTERACTION, "click.mp3", "Single touch, tiny friendly acknowledgment", 0.15, 0.35
    ),
    "doubleClick": Cue(
        INTERACTION, "surprised.mp3", "Double tap, quick surprised upward reaction", 0.3, 0.7
    ),
    "petted": Cue(INTERACTION, "purr.mp3", "Repeated pats, soft contented flutter", 0.5, 1.2),
    "pettedSlow": Cue(
        INTERACTION, "sigh.mp3", "Settling in or slow petting, relaxed exhale", 0.6, 1.2
    ),
    "dragLand": Cue(
        INTERACTION, "wheee.mp3", "Drag release, playful swoop into a soft landing", 0.3, 0.8
    ),
    "thinking": Cue(AGENT, "hmm.mp3", "Thinking, gentle curious inflection", 0.4, 0.9),
    "editing": Cue(AGENT, "tap.mp3", "Working, quiet precise rhythmic tap", 0.2, 0.5),
    "inspecting": Cue(AGENT, "peek.mp3", "Reviewing, short attentive discovery", 0.25, 0.6),
    "awaitingApproval": Cue(
        AGENT, "wait.mp3", "Waiting for input, patient questioning pause", 0.5, 1.0
    ),
    "celebrating": Cue(
        AGENT, "yay.mp3", "Success or startup entrance, bright welcoming flourish", 0.5, 1.1
    ),
    "failed": Cue(AGENT, "oof.mp3", "Setback, soft falling reaction without alarm", 0.4, 0.9),
}
MAX_BYTES = 16 * 1024 * 1024


def config_dir() -> Path:
    return Path(os.getenv("COPET_CONFIG_DIR") or Path.home() / ".copet").expanduser()


def available_id(sounds: Path, base: str) -> str:
    candidate = base
    suffix = 2
    while os.path.lexists(sounds / candidate):
        candidate = f"{base}-{suffix}"
        suffix += 1
    return candidate


def manifest(pack_id: str, name: str) -> dict:
    if not isinstance(pack_id, str) or not re.fullmatch("[a-z0-9]+(?:-[a-z0-9]+)*", pack_id):
        raise ValueError("expected a lowercase ASCII --id, e.g. xiao-ju")
    if not isinstance(name, str) or not name.strip():
        raise ValueError("displayName must be a non-empty string")
    data = {"id": pack_id, "displayName": name, "schemaVersion": 1, INTERACTION: {}, AGENT: {}}
    for key, cue in CUES.items():
        data[cue.group][key] = cue.filename
    return data


def regular_file(path: Path) -> None:
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"missing or linked file: {path.name}")


def read_json(path: Path) -> dict:
    regular_file(path)
    data = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(data, dict):
        raise TypeError(f"{path.name} must be a JSON object")
    return data


def write_json(path: Path, data: dict) -> None:
    path.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


def read_manifest(pack: Path, installed: bool = False) -> dict:
    if pack.is_symlink() or not pack.is_dir():
        raise ValueError(f"expected a sound pack directory: {pack}")
    data = read_json(pack / "sound.json")
    expected = manifest(data.get("id"), data.get("displayName"))
    if type(data.get("schemaVersion")) is not int or data.get("schemaVersion") != 1:
        raise ValueError("sound.json requires schemaVersion 1")
    if data.keys() != expected.keys():
        raise ValueError("unexpected sound.json keys")
    for group in (INTERACTION, AGENT):
        if data[group] != expected[group]:
            raise ValueError(f"invalid {group}, expected {expected[group]}")
    if installed and data["id"] != pack.name:
        raise ValueError("installed directory name must match sound.json id")
    extra = {p.name for p in pack.iterdir()} - {"sound.json"} - {c.filename for c in CUES.values()}
    if extra:
        raise ValueError(f"unexpected pack files: {sorted(extra)}")
    return data


def execute(*args: str) -> subprocess.CompletedProcess:
    result = subprocess.run(
        args, capture_output=True, encoding="utf-8", errors="replace", timeout=60, check=False
    )
    if result.returncode:
        raise ValueError(f"{args[0]} failed: {result.stderr.strip()[-500:]}")
    return result


def check_tools() -> None:
    for tool in ("ffprobe", "ffmpeg"):
        if not shutil.which(tool):
            raise ValueError(f"missing {tool} on PATH")
    if "libmp3lame" not in execute("ffmpeg", "-hide_banner", "-encoders").stdout:
        raise ValueError("FFmpeg needs the libmp3lame encoder")


# Trim at each edge separately so a pause inside the cue survives.
EDGE = "silenceremove=start_periods=1:start_threshold=-50dB:start_silence=0.005:window=0.005"
TRIM = f"aformat=channel_layouts=mono,{EDGE},areverse,{EDGE},areverse"


def ffmpeg(source: Path, filters: str, *output: str) -> subprocess.CompletedProcess:
    return execute(
        "ffmpeg",
        "-hide_banner",
        "-nostdin",
        "-nostats",
        "-xerror",
        "-n",
        "-protocol_whitelist",
        "file",
        "-i",
        str(source.absolute()),
        "-map",
        "0:a:0",
        "-map_metadata",
        "-1",
        "-af",
        filters,
        "-ac",
        "1",
        "-ar",
        "44100",
        *output,
    )


def measure(source: Path, trim: bool = False) -> tuple[float, float, str]:
    # EBU R128 needs a 400 ms window. Pad the meter input only, never the exported MP3.
    filters = (
        TRIM + "," if trim else ""
    ) + "apad=whole_dur=0.4,loudnorm=I=-16:TP=-1:LRA=7:print_format=json"
    result = ffmpeg(source, filters, "-f", "hash", "-hash", "sha256", "-")
    match = re.search(r'\{\s*"input_i"[^}]+\}', result.stderr)
    if not match:
        raise ValueError("could not measure loudness")
    levels = json.loads(match.group())
    loudness, peak = float(levels["input_i"]), float(levels["input_tp"])
    if not math.isfinite(loudness) or not math.isfinite(peak) or loudness < -50:
        raise ValueError("silent or near-silent clip")
    return loudness, peak, result.stdout.strip()


def inspect_clip(path: Path, cue: Cue) -> tuple[dict, str]:
    regular_file(path)
    if not 0 < path.stat().st_size <= MAX_BYTES:
        raise ValueError("empty or larger than 16 MiB")
    probe = execute(
        "ffprobe",
        "-v",
        "error",
        "-protocol_whitelist",
        "file",
        "-show_entries",
        "stream=codec_name,duration,sample_rate:format=format_name",
        "-of",
        "json",
        str(path.absolute()),
    )
    info = json.loads(probe.stdout)
    streams = info.get("streams", [])
    if (
        info.get("format", {}).get("format_name") != "mp3"
        or len(streams) != 1
        or streams[0].get("codec_name") != "mp3"
    ):
        raise ValueError("expected one MP3 audio stream")
    seconds = float(streams[0].get("duration", 0))
    if not math.isfinite(seconds) or seconds <= 0:
        raise ValueError("invalid audio duration")
    loudness, peak, fingerprint = measure(path)
    if peak > -1:
        raise ValueError(f"true peak {peak} dBTP exceeds -1 dBTP, lower gain and re-encode")
    warnings = []
    if not cue.low <= seconds <= cue.high:
        warnings.append(f"duration outside suggested {cue.low}-{cue.high} s")
    if abs(loudness + 16) > 3:
        warnings.append("loudness differs from -16 LUFS by over 3 LU")
    return {
        "seconds": round(seconds, 3),
        "lufs": loudness,
        "dbtp": peak,
        "sample_rate": int(streams[0]["sample_rate"]),
        "warnings": warnings,
    }, fingerprint


def inspect_pack(pack: Path, installed: bool = False) -> dict:
    data = read_manifest(pack, installed)
    clips, errors, seen = {}, {}, {}
    for key, cue in CUES.items():
        try:
            stats, fingerprint = inspect_clip(pack / cue.filename, cue)
            if fingerprint in seen:
                raise ValueError(f"duplicate audio of {seen[fingerprint]}")
            clips[key] = stats
            seen[fingerprint] = key
        except (ValueError, OSError, subprocess.TimeoutExpired) as exc:
            errors[key] = str(exc)
    return {
        "status": "invalid" if errors else "validated",
        "id": data["id"],
        "display_name": data["displayName"],
        "clips": clips,
        "errors": errors,
    }


def cli(action) -> int:
    try:
        result = action()
    except (ValueError, TypeError, OSError, subprocess.TimeoutExpired) as exc:
        result = {"status": "error", "error": str(exc)}
    print(json.dumps(result, ensure_ascii=False, indent=2))
    return int(result["status"] in ("invalid", "error"))
