# AiPanel on YouTube Shorts — growth plan

Version 1.4 · 11 December 2026. The Russian original is in git history (`git show HEAD:shorts/plan.md`).

## 1. What we are promoting

AiPanel is a web panel for local Claude Code, opencode and Codex sessions: the session feed in a
browser, replies from a phone, permission cards, diffs, subagents, Git, a terminal, voice input.
The server uses 0.7 MB of memory, the image is 1.7 MB. Repository: https://github.com/agarkoff/aipanel

**The hook that matters is the phone.** Almost every AI-coding video shows a terminal on a monitor;
the frame "I'm answering a Claude session from my phone" stops the scroll for people who already
run agents locally.

**Audience.** Developers who already work with Claude Code, opencode or Codex. They do not need an
explanation of what an agent is — they need to see their own pain ("I sit and stare at the terminal")
solved.

## 2. The one rule everything follows from

Shorts have no thumbnail and no click, so CTR means nothing. The algorithm watches **viewed vs
swiped away**, then retention. Each Short is tested on a small seed audience, and the first 30–60
minutes decide whether it spreads or dies. Write every script backwards from the swipe.

Four rungs every Short has to climb:

1. **Stop (0–3 s)** — on-screen text plus a striking first frame, readable on mute.
2. **Hold (~70% average view)** — one idea, a visual change every 2–4 s, burned-in captions.
3. **Angle** — a genuinely unique take, not a rehash: ours is the agent you control from a phone.
4. **Bridge** — from Shorts to the repository and to long-form, done manually: the engines are not
   connected.

Length: 20–30 s (short reaches the end). Cadence: two Shorts a week, twelve over six weeks.

## 3. Three formats

**A. Pain → phone (25–35 s).** Terminal waits → phone in hand → permission card → "Allow" → the
turn moves on.
**B. One feature in 30 seconds (20–30 s).** A single capability, screen recording with zoom and
captions.
**C. The number (20–25 s).** "0.7 MB of memory, 1.7 MB image, Rust, no frontend build step."

## 4. Six-week calendar

| # | Week | Format | Topic and hook | Status |
|---|---|---|---|---|
| 1 | 1 | A | "The agent stopped for permission. I was on the subway." | published |
| 2 | 1 | C | "The panel server takes 0.7 MB — less than this tab" | published |
| 3 | 2 | B | Voice input: dictate a task from your phone, GigaAM runs on your machine | published |
| 4 | 2 | B | Diffs in the feed: see what the agent changed without scrolling a terminal | published |
| 5 | 3 | A | "Went to lunch, the agent hit a question" — the card waits in the browser | published |
| 5a | 3 | B | "Not phone-only": the same session full-width on a monitor — sessions, feed and files at once | published |
| 6 | 3 | B | Subagents as cards: tokens, time, their own feed over the session | published |
| 7 | 4 | B | Admin terminal without UAC: one confirmation, done | published |
| 8 | 4 | C | "One panel for three agents at once: Claude Code, opencode, Codex" | published |
| 9 | 5 | B | Git of all branches in the browser: graph, commits, patches | |
| 10 | 5 | A | The home machine's screen in one tap from the phone | |
| 11 | 6 | B | "Load earlier messages" — the feed never truncates silently | |
| 12 | 6 | C | "Built in an evening" — Rust + WebSocket, no inbound ports | |

**Why 5a (desktop).** Shorts 001–006 are recorded at a 432×768 phone viewport (`record.mjs`,
`record-voice.mjs`, `record-diffs.mjs`, `record-waits.mjs`), so the frame only ever shows the mobile
layout. Someone who does not know the product can read that as "a phone-only panel" and skip it.
5a is the counterpoint: open on a desktop monitor (≥1200 px, where the files panel pins next to the
feed), show the session list, the feed and a diff at once, then cut to the same session on the
phone — one session, two screens. Script: `scripts/007-desktop.md`. Published 8 December 2026:
https://www.youtube.com/shorts/y8VWAgnC0DM

**Why 6 (subagents).** Terminal output merges all subagents into one stream: you cannot tell which
one is still running, how long it has been going or where its tokens went. The Short shows the feed
with three cards (`running` / `done`, elapsed time, `↑`/`↓` tokens) and opens one subagent's own feed
over the session, so the session itself stays in place. Script: `scripts/008-subagents.md`.
Published 9 December 2026: https://www.youtube.com/shorts/4XsOTTrTeC4

The first cut of 008 (21 s) had the bottom half of the frame empty and was taken down the same day:
it stays on the channel as private, with its statistics. The re-shoot fills every screen with real
content (seven sessions, a full feed above and below the cards, eight items in the subagent's feed)
and is built camera-off, so nothing is cropped at the edges. Old link: `shorts/CNjAZYDaOgY`.

**Why 7 (admin terminal).** "Terminal in the browser" is not a viewer: the command runs on the agent
machine, in the session's directory. On Windows, admin work usually means a UAC prompt per command,
which kills the phone case. The panel installs one scheduled task (`aipanel-agent install-admin-task`,
one confirmation) and runs every command with the "as admin" checkbox silently after that. Short 009
shows the refusal without rights (`System error 5`, code 2), the checkbox, and two commands running
with the `админ` badge — no prompt. Script: `scripts/009-admin-terminal.md`.
Published 10 December 2026: https://www.youtube.com/shorts/-PbOWK3Q6fo

**Why 8 (three agents).** Three tools usually mean three windows, three session lists and three
histories. Short 010 opens on the shared list — `claude · opus · main`, `opencode ·
deepseek-v4.1-flash · feat/hl`, `codex · gpt-5-codex · main` — then continues a Claude Code session
in opencode from the session menu: all three tools with their models, a model pick, and the new
session in the same directory with a digest of the conversation. The calendar had it as a number
Short; the screen is what proves the claim, so the numbers stay on the hook card and the body is
real interface. Script: `scripts/010-three-agents.md`.
Published 11 December 2026: https://www.youtube.com/shorts/BWwRoXCF0Vc

**Re-shoots booked from the numbers (11 December).** A Short is re-shot when its hook sits under
the 30% plateau and its body still loops: the topic works, the opening does not. Same footage and
same voice, only the first two seconds change; the original stays on the channel as private so its
statistics survive, and the re-upload goes out four to six weeks later, when the seed audience is
new.

| Re-shoot | What changes | Upload | Why |
|---|---|---|---|
| 7a — Not phone-only | the first beat only, composed full-frame | 8 January 2027 | 32.8% continued, body 0.55; hooks in `scripts/007-hooks.md` |
| 9a — Admin terminal | opens on "no UAC from now on", not on `System error 5` | 15 January 2027 | body **3.2 loops**, hook 29.6%; hooks not written yet |
| 4a — Voice input | opens on the subway dictation, not on the microphone | 29 January 2027 | worst live hook, 27.9%, on 699 views |

**009 goes before 004, and the reason is the body, not the hook.** 009 is replayed 3.2 times by the
people who stay, so a new opening is the only thing between it and the channel's best result; 004
stays under one loop (0.48), so a re-shot opening can succeed and still land on a body that does not
hold. The refusal, the checkbox and the silent `админ` badge in 009 stay as they are — only the
frame before them is new, and it has to promise the outcome, not show the failure.

## 5. Packaging every Short

- **Frame**: 1080×1920 and nothing else. The content fills the screen at every second: no empty
  halves of a list or a feed, no landscape strip floating in a vertical canvas. The build runs
  `check-frames.mjs` and fails if the body is more than 30% empty on average or 55% in any frame.
- **Title** ≤ 40 characters, keyword in the first three words:
  `Панель для Claude Code с телефона`.
- **Description**: 1–2 lines of value, repository link, list of tools.
- **Hashtags**: 2–3 (`#claudecode #aicode #rust`); `#shorts` is unnecessary — the format is detected.
- **Pinned comment**: "Repo in the description, installs in Docker in 5 minutes."
- **Sound** is added in the app at publish time (native trends are app-only).
- **Cross-post**: the same master file to Reels, TikTok, VK Clips and Telegram.

## 6. Metrics

Not views. Three signals:

1. **Viewed vs swiped away in the first seconds** — if it fails, change the hook, not the edit.
2. **Average view percentage** — target ≥ 70%. On Shorts anything above 100% is a loop, not a watch
   past the end: read it as how the body holds the people who stayed (009: 317%, 001: 64%).
3. **Subscribers and repository clicks** — links carry `?utm_source=shorts`.

A Short that failed to hold the first three seconds gets re-shot with a different opening frame and
re-uploaded a month later; that is cheaper than inventing a new topic.

## 7. Results so far

Short 001, first hours after publishing (https://www.youtube.com/shorts/vhxQs2rlpnw):

| Metric | Value |
|---|---|
| Views | 176 |
| Engaged views | 72 |
| Continued watching | **46.4%** |
| Swiped away | **53.6%** |
| Average view duration | 0:19 of 0:22 |
| Traffic source | Shorts feed — 90.9% |
| Search query | "claude code на телефоне" — 100% of search traffic |

What it says: more than half swiped, but those who stayed watched almost to the end. The Short is
not boring — it is not *started*. The problem is the first two seconds, exactly as predicted.

What we do about it: keep the Short (it is the channel's only entry point and the only result for
that search query), and re-shoot the opening beat for a new upload in three to four weeks, when the
seed audience is new. Options for the hook are in `scripts/001-permission-metro.md`.

Public counters on the channel's Shorts tab, 6 December 2026:

| Short | Views |
|---|---|
| 005 — Diffs in the feed | 350 |
| 004 — Voice input | 652 |
| 003 — The number | 1.1K |
| 002 — English cut of 001 | 13 |
| 001 — Permission from the phone | 868 |

The English cut is dead, the number Short is the only one past a thousand, and the newest Short is
still inside its first day.

Public counters on the channel's Shorts tab, 8 December 2026 (after 007's first four hours):

| Short | Views |
|---|---|
| 006 — Permission waits in the panel | 1.2K |
| 005 — Diffs in the feed | 1.1K |
| 003 — The number | 1.0K |
| 001 — Permission from the phone | 871 |
| 004 — Voice input | 685 |
| 007 — Not phone-only | 355 |
| 002 — English cut | 15 |

007 lost the first seconds harder than any other Short: **70.2% swiped away** against 53.6% on 001,
while the body holds (62% average view at four hours, 55% by 11 December). The opening card is the
problem, not the topic. Three
re-shoot hooks are prepared in `scripts/007-hooks.md`; the re-upload is planned for 8 January 2027
with only the first beat changed — and composed full-frame (tight crops of the panel filling 9:16,
not the 1080×675 desktop strip with dark fields around it).

Public counters and YouTube Studio analytics, 11 December 2026 (28 days, 13 November – 10 December):

| Metric | Value |
|---|---|
| Views | 6.8K (1,265 in the last 48 hours) |
| Watch time | 16.1 hours |
| Engaged views | 2.4K |
| Likes | 20 |
| Subscribers | +7 gained, 5 total |
| Unique viewers for the month | 1.9K |
| Continued watching / swiped away | 32.5% / 67.5% |
| Traffic source | Shorts feed 90.7%, other YouTube pages 3.8%, YouTube search 1.9%, channel pages 0.6% |

| Short | Views | 8 December |
|---|---|---|
| 005 — Diffs in the feed | 1.1K | 1.1K |
| 003 — The number | 1.0K | 1.0K |
| 006 — Permission waits in the panel | 976 | 1.2K |
| 001 — Permission from the phone | 885 | 871 |
| 007 — Not phone-only | 750 | 355 |
| 004 — Voice input | 699 | 685 |
| 008 — Subagents (re-shoot) | 632 | — |
| 008 — old cut, taken down | 430 | — |
| 009 — Admin terminal | 257 | — |
| 002 — English cut | 16 | 15 |

006 reads lower than on 8 December (1.2K → 976): counters of recent Shorts are revised after publishing,
and the earlier figure was a rounded first reading — nothing to act on.

**007 doubled in three days, and nothing was edited.** 355 on 8 December, 750 on 11 December — the same
hook that lost 70.2% of viewers on its first day found a new audience once the seed was fresh. That is
the plan's own rule (§6) proving itself: a Short that failed the first three seconds is not a dead topic.

**009 failed the first seconds exactly as 007 did.** Its first 32 hours: 257 views, 1.9 hours of watch
time, no likes, no subscribers, **70.3% swiped away** against 29.7% that stayed (007's first cut: 70.2%).
The body is not the problem — the average view percentage sits around 290% and the retention curve peaks
at 480% at the end, so whoever stays loops it. The opening frame — a failed command and `System error 5`
— reads as "something is broken", not "watch me fix it"; 230 of the 257 views came from the Shorts feed,
search gave it nothing. Remedy as for 007: keep the Short, re-shoot only the first beat — but hooks
for 009 are not written yet, and with two Shorts now waiting on a new opening they should go out
together in January rather than a month apart.

Two more readings. **The audience is who the plan targets:** new viewers are 96.5% of the month's 1.9K,
Russia 47.3% (Ukraine 8.3%, Netherlands 4.9%, Germany 3.8%), 25–34 at 49.8% and 35–44 at 32.9%, 100% men,
50.8% of watch time on phones. **Subscribing does not work, the repository link does:** 6.8K views bought
5 subscribers (0.07%), so the CTA card is not the bridge — the link in the description is, and that is
where the measurement belongs.

Hook and body for every Short — Studio → Video analytics → Engagement, "since published",
11 December 2026. Continued and swiped are measured on Shorts-feed impressions; AVP is the average
view percentage, where anything over 100% is a loop, not a watch past the end:

| Short | Length | Views | Continued | Swiped | Avg view | AVP | Likes |
|---|---|---|---|---|---|---|---|
| 001 — Permission from the phone | 0:22 | 885 | **42.7%** | 57.3% | 0:14 | 64% | 5 |
| 005 — Diffs in the feed | 0:22 | 1.1K | 34.3% | 65.7% | 0:10 | 48% | 3 |
| 003 — The number | 0:20 | 1.0K | 33.4% | 66.6% | 0:12 | 62% | 5 |
| 007 — Not phone-only | 0:22 | 750 | 32.8% | 67.2% | 0:12 | 55% | 1 |
| 008 — Subagents | 0:23 | 632 | 32.4% | 67.6% | 0:33 | 144% | 1 |
| 006 — Permission waits in the panel | 0:21 | 976 | 30.0% | 70.0% | 0:30 | 144% | 3 |
| 009 — Admin terminal | 0:27 | 257 | 29.6% | 70.4% | 1:17 | 317% | 0 |
| 004 — Voice input | 0:21 | 699 | 27.9% | 72.1% | 0:10 | 48% | 2 |
| 008 — old cut, taken down | 0:21 | 430 | 20.9% | 79.1% | 0:57 | 273% | 0 |
| 002 — English cut | 0:22 | 16 | 54.6%\* | 45.4% | 0:10 | — | 0 |

\* sixteen views: not a sample.

**The hook is the ceiling, and it has not moved.** 001 still holds the best opening with a real
audience behind it (42.7%), and everything published since sits between 27.9% and 34.3%; between
the channel's best hook and its worst (27.9%, 004) the spread is 1.5×, not the order of magnitude
the view counts differ by. The topic does not decide it; the first frame and the first sentence
do. Two sit under the plateau for a reason visible in the footage: 004 opens on dictation, which
reads as "a feature about voice" instead of "I am tied to the terminal", and 009 opens on
`System error 5`, which reads as "something broke".

**The body improved several times over.** 009 averages 1:17 of watch time on a 27-second Short —
3.2 loops a viewer; 008 and 006 average 1.4. Every Short from 001 to 005 stays below one loop
(001 0.64, 003 0.62, 007 0.55, 004 and 005 0.48). The editing rule — a visual change every 2–4 s,
no empty half-frames — is the only thing that changed between those two groups.

**So one thing is left to fix: the first two seconds.** 009 and 008 are replayed 1.4–3.2 times by
the people who stay and lose 70% before the third second. A 009 that held like 001 (42.7%) would
carry roughly half again the engaged audience at the same reach.

**The 008 re-shoot paid for itself and is now measured.** The first cut held 20.9%, the worst entry
on the channel; the re-shoot holds 32.4%, a 55% relative gain, with only the frame composition
changed. A weak opening is fixable without touching the topic — which is what the re-shoots in
section 4 are betting on.

## 8. Pipeline (everything in git)

```
shorts/
  plan.md                 — this plan
  brand.md                — channel voice, what we do and don't say
  scripts/001-*.md        — script: hook, beats, captions, variants
  scripts/001.voice.json  — voice-over lines
  assets/001/*.png        — hook and end cards
  assets/001/voice/*.wav  — voice-over
  cards/*.html            — cards, avatar and banner, rendered to PNG
  record.mjs              — panel recording under Playwright: real UI motion
  voice.mjs               — voice-over: ElevenLabs via aggregator, Yandex SpeechKit, Sber, local SAPI
  build.mjs               — edit: camera move, captions, transitions, audio
  out/                    — finished mp4 files (not in git)
```

Why this way: the footage is not drawn in an editor but captured from the **real panel page**, the
same way as the README screenshots (`tests/ui/screens.mjs`). The data is fabricated — the script
replaces the WebSocket with a stub, so no real projects or conversations ever reach the frame.

Re-shoot after UI changes with three commands:

```sh
node shorts/voice.mjs 001
node shorts/record.mjs 001
node shorts/build.mjs 001
```

## 9. One-time setup

- [x] Skills: `youtube-shorts`, `hook-writer`, `short-form-video-script`, `brand-profile`,
      `voice-builder`, `ffmpeg`, `playwright-recording`, `youtube-seo` (installed via `npx skills`).
- [x] `shorts/` scaffold and the first Short.
- [x] Channel: "AiPanel" (`@aipanel-panel`), avatar, banner, description with the repository link;
      Short 001 is live — https://www.youtube.com/shorts/vhxQs2rlpnw
- [x] Templates `cards/hook.html`, `cards/cta.html`, `cards/avatar.html`, `cards/banner.html`.
- [x] `?utm_source=shorts` in the description.
- [x] Voice-over: ElevenLabs `eleven_v4` via aggregator (key in `.local/tts.env`, `voice.mjs`);
      why v4 and not Yandex or v3 — `shorts/README.md`, section "Voice-over".
- [ ] Playlist "AiPanel in 30 seconds".
- [ ] Decide on the channel name (candidates under review; rename limit is two per 14 days).
