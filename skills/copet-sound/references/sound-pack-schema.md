# CoPet sound pack v1

A skill-generated pack contains exactly `sound.json` and 11 distinct regular MP3 files at the root. Each clip is at most 16 MiB. The app can load some partial packs, so visibility in settings alone does not verify a complete result.

The example shows all required fields and filenames. Only `id` and `displayName` vary. The [cue sheet](../scripts/sound_pack.py) drives both preparation and validation.

```json
{
  "id": "xiao-ju",
  "displayName": "小橘",
  "schemaVersion": 1,
  "interactionSounds": {
    "click": "click.mp3",
    "doubleClick": "surprised.mp3",
    "petted": "purr.mp3",
    "pettedSlow": "sigh.mp3",
    "dragLand": "wheee.mp3"
  },
  "agentSounds": {
    "thinking": "hmm.mp3",
    "editing": "tap.mp3",
    "inspecting": "peek.mp3",
    "awaitingApproval": "wait.mp3",
    "celebrating": "yay.mp3",
    "failed": "oof.mp3"
  }
}
```

Keep the localized display name. Use lowercase ASCII letters and digits separated by single hyphens for the ID. The installed folder and manifest ID must match. Only user sound packs compete for the same ID. The installer assigns the next free suffix (`-2`, `-3`, …), updates the destination manifest, verifies its copy and leaves the original staging folder intact.

During generation `pack/` is independent of the final ID. The installer validates before writing under the config root and publishes a complete directory by rename. Check a final installation with `validate-sound-pack.py --pack-dir "$INSTALLED" --installed`. This additionally checks the directory name.
