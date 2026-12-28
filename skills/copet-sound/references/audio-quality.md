# Audio processing and acceptance

Use the original take when repairing a cue. The preparation script trims the two edges separately, preserves internal pauses, downmixes to mono and adjusts gain towards −16 LUFS with peak headroom. It exports a 44.1 kHz, 96 kbps MP3. For cues shorter than 400 ms only the loudness meter receives padding.

## Read the validation report

- **Errors** block installation. Resolve missing, linked, empty, oversized, malformed or undecodable clips, non-MP3 streams, silence or near-silence (non-finite readings or below −50 LUFS), true peaks above −1 dBTP and duplicate decoded audio fingerprints. A structural error explains which manifest or directory check failed.
- **Warnings** identify cues outside the role's suggested duration or more than 3 LU from −16 LUFS. Inspect the sound in context. MP3 encoder padding can affect the reported duration. Keep a quiet, natural tail when it fits.
- **Listening** checks what measurements cannot. Listen to the take and final export for delayed starts, clipping, clicks, cut-off tails, unwanted speech or music, repeated variants and shifts in character or recording space. Compare frequent cues in quick succession. A valid report alone cannot establish provenance or artistic quality.

Repair only affected keys. Reuse the original recording for processing failures. The optional `--replace` publishes the new cue only after its individual checks pass. Run whole-pack validation again to catch duplicates across cues. Keep previews, notes, private receipts and rejected takes outside the package.
