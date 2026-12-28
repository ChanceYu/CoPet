# Designing one recognizable character

Keep the subject, apparent size, material, vocal register, distance and room consistent. Change the gesture, rhythm and emotion for each cue. A photo is a visual reference only. For a combined request reuse the character brief already inferred for the artwork, including the user's preferred name and personality.

For example, a sleepy orange kitten might use warm breathy nasal chirrups, a gentle mid-high register, rounded attacks and a close, dry perspective. For a tin robot use small mechanical contacts and soft servo motion. Give a user-specified sound direction priority over visual assumptions.

## Generate and review

Use an available [Sound app](https://chatgpt.com/apps) for new effects by default. Use a user-specified backend when available, or authorized authored recordings and curated samples that match the brief. If no suitable source is available, explain what is missing before generating. Never fill slots with oscillators, MIDI, code-generated tones, silence or pitch/speed variants of the same take.

1. Start with `click` and `celebrating` to check the quiet and expressive ends of the profile. Keep the same sonic identity for the remaining cues. Each needs its own performance.
2. For Sound, submit a single cue's `caption` and `seconds` from the plan. Durations use tenths of a second. For example, the payload for a kitten tap can look like this.

   ```json
   {
     "caption": {"description": "One tiny, warm kitten chirrup on contact. Close and dry, immediate soft attack and a short rounded decay. No speech, music or background."},
     "seconds": 0.3
   }
   ```

3. Save each original and matching continuation file privately under `sources/` or in the backend's own storage. Keep a private per-cue record of submitted jobs, outcomes, take paths and review decisions outside the pack. On interruption, check those records and retrieve existing results. Never expose credentials, job IDs or continuation files in the delivered pack.
4. Follow provider receipts for pending or uncertain jobs. Stop on blocks or backend failures. Never submit a replacement to recover a lost file or an unknown outcome. If a **completed** take clearly misses the brief, try editing first. For Sound allow at most one replacement for that cue, subject to the backend's own rules. Keep approved takes. Stop and report unresolved problems.

## Match the actual triggers

- A single tap needs the shortest attack. Double-click should sound surprised. Rapid clicks trigger contented petting. A landing should finish quickly enough to let another gesture follow.
- `pettedSlow` plays on startup arrival and on supported long presses. The native macOS long press opens the context menu instead.
- Thinking and jumping use `thinking`. Working, reviewing and waiting use `editing`, `inspecting` and `awaitingApproval`. Waving and failure use `celebrating` and `failed`. Keep frequent work cues quiet and make waiting distinct from failure.
- The entrance also plays `celebrating` before arrival. Audition that pair together. The pet sounds switch governs playback. Ordinary Agent sounds also depend on message visibility and state changes.
