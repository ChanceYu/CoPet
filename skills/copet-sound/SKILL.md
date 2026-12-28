---
name: copet-sound
description: Create, resume, check or install a global CoPet sound pack with 11 distinct MP3 effects from text or an image. Use for CoPet 音效包、桌宠配音效、修复缺失音效, including matching audio requested with a pet. Skip pet-art-only requests and unrelated audio.
---

# CoPet Sound

Deliver one global sound pack. Speak the user's language and keep their display name. Never ask for a target pet, read pet directories or edit `pet.json`. When the user also wants artwork, coordinate with [copet-gen](https://github.com/ChanceYu/CoPet/tree/main/skills/copet-gen) using one shared character brief in context. Keep the two results independent.

## Choose a starting point

- **New effects** — Accept nonempty text up to 2,000 characters or a decodable PNG/JPEG up to 8 MiB with visible content. A caption can guide an image. Read [sound design](references/sound-design.md) to infer one concise sound profile and choose a real source before rendering.
- **New pack from existing audio** — Start a run with the requested display name. Use the supplied manifest or the user's mapping to pair each original file with a cue. Skip rendering and pass each original directly to `--clip` and `--source`. Keep the originals intact.
- **Interrupted run** — Reuse the saved run directory and profile. Check `--resume` below, then recover existing takes before requesting any new cues. A missing file alone cannot tell you whether a job was submitted.
- **Finished pack with its current identity** — Go directly to validation or installation. For validation-only requests stop before installation.

Set `SOUND` to the absolute directory containing **this** SKILL.md. Use a working Python 3 executable as `PY` (try `python3`, then `python`, or `py -3` on Windows). Check ffprobe and FFmpeg with libmp3lame. For image input use Pillow. For automatic Chinese IDs use pypinyin or provide a meaningful ASCII `--id` such as `xiao-ju`. With uv, `uv run --no-project --with pillow --with pypinyin python -B` can replace `"$PY" -B` without changing the project.

## Create the cues

1. Start once. Add `--image "$IMAGE"` for a local image. Set `PROFILE` to the sound description, including the subject, material, pitch, energy and microphone perspective.

   ```sh
   "$PY" -B "$SOUND/scripts/prepare-sound-pack.py" --display-name "$NAME" --profile "$PROFILE"
   ```

2. Save the returned `run_dir` as `RUN`. Read `$RUN/plan.json` for all 11 prompts and target lengths. Use Sound's `generate_audio` for new effects when available. Pass only each cue's `caption` and `seconds`. Follow the backend's own delivery and recovery instructions. Keep original takes and private recovery files outside `pack/`. See [sound design](references/sound-design.md) for source and retry rules.
3. Listen to each completed take and process it individually. Replace the example key with the current cue key. Report progress as accepted cues out of 11.

   ```sh
   "$PY" -B "$SOUND/scripts/prepare-sound-pack.py" --resume "$RUN" --clip click --source "$TAKE"
   "$PY" -B "$SOUND/scripts/prepare-sound-pack.py" --resume "$RUN"
   ```

   Resume checks all files and returns `ready` and `pending` with reasons. Use `--replace` only to repair one existing cue. Preserve the other takes and the run on failure.

## Validate, install and preview

Set `PACK` to the returned `pack_dir` or the supplied staging folder. Review the [audio checks](references/audio-quality.md) and listen for character consistency. For structure errors consult the [pack schema](references/sound-pack-schema.md).

```sh
"$PY" -B "$SOUND/scripts/validate-sound-pack.py" --pack-dir "$PACK"
"$PY" -B "$SOUND/scripts/install-sound-pack.py" --pack-dir "$PACK"
```

Install only after all 11 cues pass and the requested work includes installation. Use `--dry-run` on the installer to predict the final destination. The default root is `${COPET_CONFIG_DIR:-$HOME/.copet}/sounds`. An explicit `--copet-config-dir` replaces the config root.

Report the final display name, ID, path, collision suffix if any, clip count and any unverified listening checks. Offer playable links to representative final MP3s, e.g. click and success. For a standard install point to **Settings → General → Pet sounds → Custom sounds** (设置 → 通用 → 宠物音效 → 自定义音效). Leave selection unchanged. State whether the pack was generated, validated, installed or actually played in CoPet. On failure give the cue, reason and run path.
