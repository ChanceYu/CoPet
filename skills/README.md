# CoPet Skills

Install either skill on its own or use both for the same character. Copy the **whole skill folder**, including its scripts. The commands resolve from each installed skill directory and work outside the CoPet checkout.

| Skill | What it does | Standard destination |
|---|---|---|
| [CoPet Gen](copet-gen/SKILL.md) | Creates a pet using Codex's [hatch-pet](https://github.com/openai/skills/tree/main/skills/.curated/hatch-pet), or resumes a completed run. Installs `pet.json` and `spritesheet.webp`. | `~/.copet/pets/<id>/` |
| [CoPet Sound](copet-sound/SKILL.md) | Creates or repairs a global sound pack with `sound.json` and 11 distinct MP3s. | `~/.copet/sounds/<id>/` |

## Example requests

- `Use $copet-gen to turn this photo into a sleepy orange cat called 小橘.`
- `用 $copet-sound 给小橘做一套轻柔的音效，尽量别打断工作。`
- `用 $copet-gen 和 $copet-sound 把这张照片做成桌宠并配上音效，名字叫小橘。`
- `Resume this sound run. Keep the approved clips and repair just the failed landing sound.`

For a combined request share the character brief in context. Keep the two packages separate and never change the active selection automatically. Each skill must work without files from the other skill or from the application repository.

Localized display names stay intact. Choose independent ASCII slugs. If a user directory is taken, append `-2`, `-3`, etc. The installed manifest ID matches the directory. For isolated runs use `COPET_CONFIG_DIR` or the installer's `--copet-config-dir`. The desktop app normally reads `~/.copet`.

## Development checks

Use Python 3 with WebP-enabled Pillow, pypinyin for automatic Chinese transliteration, and FFmpeg with libmp3lame and ffprobe. To keep those optional dependencies out of the ordinary Rust test environment, explicitly run the cross-runtime tests with the following command from the checkout.

```sh
uv run --no-project --with pillow --with pypinyin cargo test \
  --manifest-path src-tauri/Cargo.toml --test skill_packages -- --ignored
```

The tests run the skill CLIs from temporary directories with isolated Codex and CoPet roots, then load and select the results through CoPet's Rust config store. They use repository assets and do not contact generation services.
