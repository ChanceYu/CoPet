---
name: copet-gen
description: Create and install a CoPet desktop pet from a description, photo or mascot, or resume a finished hatch-pet run. Use for 自定义 CoPet 桌宠、照片生成宠物、继续安装宠物. For a matching sound pack also use copet-sound when requested. Skip audio-only and ordinary image requests.
---

# CoPet Gen

Generate in Codex with [hatch-pet](https://github.com/openai/skills/tree/main/skills/.curated/hatch-pet). Its image tools and visual reviewers own the artwork, animation, repairs and QA. This skill owns naming and installation of the completed package.

## Route the request

- Use the user's language. Keep their display name, including Chinese, separate from the storage ID. Infer missing creative details from the references and request.
- For a combined pet and sound request, agree on one short character brief in context (name, species or material, size, markings, personality, energy and motion). Pass that brief to [copet-sound](https://github.com/ChanceYu/CoPet/tree/main/skills/copet-sound) separately. Each package installs independently. Do not embed audio or change the active selection.
- For a retry, locate this run's `qa/run-summary.json` or the completed package supplied by the user. Skip generation when only installation remains. For incomplete artwork, resume the original hatch run at the failed row.
- Show progress at meaningful milestones in the user's language. Extend hatch-pet's progress with CoPet validation and installation.

## Resolve tools

Set `GEN` to the absolute directory containing **this** SKILL.md. Run the commands below from any working directory. Resolve `PY` to a working Python 3 executable (try `python3`, then `python`, or `py -3` on Windows). Check Pillow WebP support. With uv available, an isolated prefix for all Python commands is `uv run --no-project --with pillow --with pypinyin python -B`. Use it in place of `"$PY" -B` if needed.

For new artwork only, check the active Codex image tool, jq and hatch-pet's scripts before spending a render. If hatch-pet is missing, install just that dependency using the active skill installer or `npx skills add openai/skills --skill hatch-pet -a codex`. Recheck discovery. If the host needs a reload, preserve the brief and report the exact next step. Use hatch-pet's normal generation and QA workers where supported and authorized.

## Generate or resume

1. For a new pet, plan an unused slug across both Codex and CoPet. For example, keep `小橘` as the display name and use `xiao-ju` as the ID. Automatic Chinese transliteration uses pypinyin. Without it, pass a meaningful ASCII `--pet-id` yourself.

   ```sh
   "$PY" -B "$GEN/scripts/install-copet-pet.py" --plan-name "$NAME" --json
   ```

2. Give hatch-pet the returned `pet_id` via `--pet-id`, the original `display_name` via `--display-name`, all relevant references and the brief. Keep style, proportions, identifying marks and props stable across poses. Recheck that `source_pet_dir` is free before packaging. If another run claimed it, re-plan the ID and update the run's packaging metadata without regenerating accepted frames.
3. Wait for atlas validation, frame inspection and visual approval of the contact sheet and motion previews. Fix only rejected rows through hatch-pet. For a completed run, use its actual summary path.

   ```sh
   "$PY" -B "$GEN/scripts/install-copet-pet.py" --run-summary "$SUMMARY" --json
   ```

   For an already completed package supplied without a summary, substitute `--source-pet-dir "$PACKAGE"`. Never bypass a failed report. Add `--dry-run` for validation only, or `--copet-config-dir "$ROOT"` for an explicitly requested destination. Keep the same root when planning. No source files are moved.

## Verify and deliver

The installer checks the reports and sprite match when given a summary, decodes WebP, checks grid dimensions, and publishes only `pet.json` and `spritesheet.webp` under `${COPET_CONFIG_DIR:-$HOME/.copet}/pets/<id>/`. The manifest ID matches the directory. Occupied IDs get `-2`, `-3`, etc.

Report the display name, final ID and directory, any suffix, and a link to the contact sheet or a representative motion preview when available. For a standard install, point to **Settings → Pets → Custom** (设置 → 宠物 → 自定义). Distinguish generated, validated, installed and verified in CoPet. A dry run only predicts paths. On error, retain the run, identify the failed check and resume from the same summary.
