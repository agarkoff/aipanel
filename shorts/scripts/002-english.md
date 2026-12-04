# Short 002 — English version of 001

Format: A (pain → phone). Length: 23 s. Voice: Yandex SpeechKit, `john`, en-US. Music is added in
the app at publish time.

Published: https://www.youtube.com/shorts/el_r6A9vsDE (voice `john`, speed 1.25; the first upload with
speed 1.0 was deleted and replaced).

## Why a separate upload and not a translation track

Shorts are matched to an audience by the language of the audio and the on-screen text, so a second
upload in English gets its own seed audience instead of competing with the Russian one for the same
impressions.

## Hook variants

1. **Stakes.** "The agent stopped for permission. I was on the subway." — chosen.
2. **Contrast.** "The terminal asks. The phone answers."
3. **Specific.** "One button in the browser — and the turn moves on."
4. **Identity.** "If you run Claude Code, you've stared at that terminal."

## Beats

| Time | Frame | Caption | Voice-over |
|---|---|---|---|
| 0–4.6 | Hook card | (text is on the card) | The agent stopped for permission. I was on the subway. |
| 4.6–10.7 | Panel, permission card appears | It wants to run cargo test / the session waits | It wants to run cargo test — and waits until you answer. |
| 10.7–14 | Tap "Allow" | Approving from my phone / one tap — the turn goes on | I approve it from my phone. One tap. |
| 14–18.4 | Answer arrives, scroll to the diff | And you see what it changed | The turn moves on. And you see exactly what it changed. |
| 18.4–23 | End card | — | AiPanel. The panel for Claude Code, opencode and Codex. |

## Publishing

- Title: `Panel for Claude Code from your phone`
- Description: value line, repository link with `?utm_source=shorts`, three hashtags.
- Pinned comment: same as 001 — repo link, one line about the outbound WebSocket.

## Known mismatch

The panel interface in the frame is Russian: AiPanel has no localisation yet. The captions and the
voice-over carry the meaning, which is normal for a non-English product, but an English UI is the
next quality step if this version works.

## Rebuild

```sh
node shorts/voice.mjs 002
node shorts/record.mjs 002
node shorts/build.mjs 002
```
