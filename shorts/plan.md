# AiPanel on YouTube Shorts — growth plan

Version 1.7 · 23 December 2026. The Russian original is in git history (`git show HEAD:shorts/plan.md`).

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
| 9 | 5 | B | Git of all branches in the browser: graph, commits, patches | published |
| 10 | 5 | A | The home machine's screen in one tap from the phone | published |
| 10a | 5 | B | "Right-click on the phone: a long press on a word" — word menu in a file on the phone | published |
| 10b | 5 | B | "Session by link: view without signing in" — read-only link opens the conversation, no login | published |
| 10c | 5 | B | "Agent's answer as PDF: LaTeX typesetting" — export a message with formulas, tables and code | published |
| 11 | 6 | B | "Load earlier messages" — the feed never truncates silently | [published 23 Dec 2026 · 016](https://www.youtube.com/shorts/fCVBc2FMJJQ) |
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

**Why 9 (Git).** The calendar's Git Short went out on 14 December: the Git panel under the feed
shows all branches at once — graph, branch labels, Branch / User / Date filters, commit files and
a coloured patch — while the session stays on screen. Script: `scripts/011-git.md`.
Published 14 December 2026: https://www.youtube.com/shorts/-b00W9hzSwM. First four days:
447 views, 35.7% continued, 49% average view (0:12). The hook is above the channel median;
the body stays under one loop.

**Why 10 (home screen).** «Терминал дома. Я — нет.» opens on `cargo test` on the home machine,
then the phone snapshot shows the red line turn green — 32 of 32 tests — and the second monitor
opens from the arrow. Script: `scripts/012-shots.md`. Published 15 December 2026:
https://www.youtube.com/shorts/xsBnLfe3NPg. First three days: 952 views — the fastest start on
the channel — and the best hook so far: 45.0% continued against 42.7% on 001. The body does not
hold: 40% average view (0:11 of 0:28, 0.45 loop). The hook and topic work; the edit is too long
and pays off late. Keep the opening; the next Short in this vein must be 20–22 s and show the
result sooner. Studio revised 012 down on 22 December: 824 views and 37.8% continued — second
best hook after 001 (42.7%), no longer the channel leader.

**Why 10a (word menu).** Long tap on a word in a file on the phone opens the right-click menu:
«Перейти к определению» and «Где используется», then tapping a usage opens the file at that line.
Script: `scripts/013-word.md`. Published 16 December 2026:
https://www.youtube.com/shorts/Nb2K7_sKn5A. After ~50 hours: 2 views, 1 unique viewer, all from
the Shorts feed. It has not been seeded yet, so its content cannot be judged. Do not publish the
next Short in the same 24 hours; if it is still in single-digit views after 72 hours, re-upload
it later as a new Short rather than deleting it. By 22 December it is still at 3 views after ~6
days: the 72-hour window has passed, so re-upload it later as a new Short when a slot opens.

**Why 10b (share link).** «Сессия по ссылке. Без входа.» shows the «Ссылка для просмотра» menu
item, the `/s/<token>` page opening in a neighbouring tab without signing in, and «Отозвать»
closing every link of the session. Script: `scripts/014-share.md`. Published 18 December 2026:
https://www.youtube.com/shorts/tRhihnspKh8. After four days: 240 views, 31.6% continued, AVP 42%
(0:12 of 0:28), 1 like, 0 subscribers. The hook sits on the plateau; the 28-second body pays off
too late and stays under half a loop. Not a re-shoot candidate — shorten the body to 20–22 s and
show the result sooner.

**Why 10c (PDF export).** «Ответ агента — в PDF. Собран LaTeX'ом.» shows the export button on a
message, the agent building the Markdown into LaTeX on the session machine, and the finished PDF
with formulas, tables and code. Script: `scripts/015-pdf.md`. Published 22 December 2026:
https://www.youtube.com/shorts/IYAF53uvwEA. First day (~24 h): 485 views, 41.1% continued — the
strongest opening since 001 (42.7%) — AVP 43% (preliminary, channel "latest video" card; the
engagement retention chart is still processing), average view 0:10 of 0:25, 0 likes, 0
subscribers, 96% traffic from the Shorts feed, all 485 views in the last 48 hours. The hook and
topic work; the 25-second body stays under half a loop. Not a re-shoot candidate — shorten the
body and show the finished PDF sooner.

**Re-shoots booked from the numbers (updated 23 December).** A Short is re-shot when its hook
sits under the 30% plateau and its body still loops: the topic works, the opening does not. Same
footage and same voice, only the first two seconds change; the original stays on the channel as
private so its statistics survive, and the re-upload goes out four to six weeks later, when the
seed audience is new.

| Re-shoot | What changes | Upload | Why |
|---|---|---|---|
| 9a — Admin terminal | opens on "no UAC from now on", not on `System error 5` | 8 January 2027 | body **1.91 loops** (AVP 191%, 0:51 on 0:27), hook 32.3% on 327 views |
| 4a — Voice input | opens on the subway dictation, not on the microphone | 22 January 2027 | worst live hook, 28.0%, AVP 48% on 703 views |
| 7a — Not phone-only | the first beat only, composed full-frame | 29 January 2027 | 33.1% continued, body 0.55; hooks in `scripts/007-hooks.md` |

**009 goes before 004, and the reason is the body, not the hook.** 009 is replayed 1.92 times by
the people who stay, so a new opening is the only thing between it and the channel's best result;
004 stays under one loop (0.48). The refusal, the checkbox and the silent `админ` badge in 009
stay as they are — only the frame before them is new, and it has to promise the outcome, not show
the failure. 012 is not a re-shoot candidate: its opening already works (37.8% continued after
Studio's revision). 014 is not one either: its hook is 31.6% (plateau, not under 30%) while its
body is 42%, so the fix is the edit, not the opening. 015 is not one either: its hook is 41.1%
while its body is 43% (0:10 of 0:25). 006 (29.9% continued, AVP 61%, 977 views) is the next
candidate if a fourth re-shoot is added.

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
   past the end: read it as how the body holds the people who stayed (009: 192%, 001: 64%).
3. **Subscribers and repository clicks** — links carry `?utm_source=shorts`.

A Short that failed to hold the first three seconds gets re-shot with a different opening frame and
re-uploaded a month later; that is cheaper than inventing a new topic.

Studio revises Shorts numbers after publishing: on 11 December 006, 008 and 009 read 144%, 144%
and 317% average view percentage; on 18 December the same pages read 61%, 52% and 192%. Always
date a snapshot and re-read the engagement page before booking a re-shoot or reporting a loop.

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
re-shoot hooks are prepared in `scripts/007-hooks.md`; the re-upload is booked in section 4 for 29 January 2027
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

Public counters on the channel's Shorts tab, 18 December 2026:

| Short | Views |
|---|---|
| 005 — Diffs in the feed | 1.1K |
| 003 — The number | 1K |
| 006 — Permission waits in the panel | 977 |
| 012 — Home screen | 951 |
| 001 — Permission from the phone | 884 |
| 010 — Three agents | 755 |
| 007 — Not phone-only | 750 |
| 004 — Voice input | 703 |
| 008 — Subagents (re-shoot) | 600 |
| 011 — Git | 445 |
| 008 — old cut | 419 |
| 009 — Admin terminal | 326 |
| 002 — English cut | 17 |
| 013 — Word menu | 2 |

Public counters and YouTube Studio analytics, 18 December 2026, ~13:40 MSK (28 days,
20 November – 17 December; per-video "since published"):

| Metric | Value |
|---|---|
| Views | 8,992 |
| Watch time | 14.4 hours |
| Subscribers | +5 net, 5 total |
| Monthly audience | 2,500 (unique viewers) |
| New / casual / regular viewers | 95.1% / 4.9% / 0% |
| Views in the last 48 hours | 47 |
| Watch time by device | phone 71.3%, computer 24.0%, TV 2.8%, tablet 1.9% |
| Top countries | Russia 50.6%, Ukraine 8.4%, Netherlands 4.2%, Germany 3.8%, Belarus 1.6% |
| Age | 25–34 48.2%, 35–44 34.6%, 45–54 9.6%, 18–24 6.6%, 55–64 0.9% |
| Gender / subtitles | men 100% / no subtitles 99.1%, Russian 0.6% |
| Traffic source | 28-day breakdown not shown ("not enough data"); last read 11 Dec: Shorts feed 90.7%, other YouTube pages 3.8%, search 1.9%, channel pages 0.6%; 013: 100% Shorts feed |

The audience is now slightly more concentrated in Russia than on 11 December (50.6% vs 47.3%) and
more mobile (71.3% of watch time vs 50.8%). New viewers are still almost the whole audience and
regular viewers are 0%: the channel is growing at the top of the funnel, not building a returning
audience yet.

Hook and body for every Short — Studio → Video analytics → Engagement, "since published",
18 December 2026. Rows are sorted by "Continued" (small-sample rows at the bottom). Continued and
swiped are measured on Shorts-feed impressions; AVP is the average view percentage, where anything
over 100% is a loop, not a watch past the end:

| Short | Length | Views | Continued | Swiped | Avg view | AVP | Likes |
|---|---|---|---|---|---|---|---|
| 012 — Home screen | 0:28 | 952 | **45.0%** | 55.0% | 0:11 | 40% | 2 |
| 001 — Permission from the phone | 0:22 | 884 | 42.7% | 57.3% | 0:14 | 64% | 5 |
| 011 — Git | 0:25 | 447 | 35.7% | 64.3% | 0:12 | 49% | 0 |
| 005 — Diffs in the feed | 0:22 | 1,141 | 34.2% | 65.8% | 0:10 | 48% | 3 |
| 003 — The number | 0:20 | 1,015 | 33.4% | 66.6% | 0:12 | 62% | 5 |
| 007 — Not phone-only | 0:22 | 750 | 33.1% | 66.9% | 0:12 | 55% | 1 |
| 009 — Admin terminal | 0:27 | 326 | 32.3% | 67.7% | 0:52 | **192%** | 0 |
| 010 — Three agents | 0:20 | 755 | 30.6% | 69.4% | 0:12 | 63% | 6 |
| 008 — Subagents | 0:23 | 600 | 30.3% | 69.7% | 0:12 | 52% | 1 |
| 006 — Permission waits in the panel | 0:21 | 977 | 29.9% | 70.1% | 0:12 | 61% | 3 |
| 004 — Voice input | 0:21 | 703 | 28.0% | 72.0% | 0:10 | 48% | 2 |
| 008 — old cut, taken down | 0:21 | 419 | 19.8% | 80.2% | 0:12 | 59% | 0 |
| 002 — English cut | 0:22 | 17 | 58.3%\* | 41.7% | 0:09 | — | 0 |
| 013 — Word menu | 0:25 | 2 | 100%\* | 0%\* | — | — | 0 |

\* Small samples: 002 has 17 views; 013 has 2 views and 1 unique viewer — not a sample.

**012 took the hook crown, and its body is the new bottleneck.** 45.0% continued against 42.7% on
001, and 952 views in the first three days — the fastest start on the channel. But AVP is 40%
(0:11 of 0:28, 0.45 loop), the lowest of any live Short with a real audience. The opening and topic
work; the edit is too long and the payoff arrives too late. Do not re-shoot the hook: shorten the
body to 20–22 s and show the green test result sooner.

**009 is still the body champion, and its opening is still the ceiling.** 192% AVP and 0:52 average
view on a 0:27 Short — 1.92 loops — with 1.7 hours of watch time from only 326 views. Its hook is
32.3%, below the channel's current best by 12.7 points; the re-shoot of the first beat (9a) is the
highest-payoff edit on the channel.

**The hook ceiling has moved, and the spread is still narrow.** 012 (45.0%), 001 (42.7%) and 011
(35.7%) lead; 004 (28.0%) and old 008 (19.8%) are the weak entries. Excluding the two small
samples, eight of the eleven live Shorts sit between 29.9% and 35.7%: the topic changes the views
several-fold, but the first frame and first sentence still decide whether people stay.

**The body is stronger than the 11 December table suggested, but unevenly.** Current AVP: 009 192%,
001 64%, 010 63%, 003 62%, 006 61%, old 008 59%, 007 55%, 008 52%, 011 49%, 004 and 005 48%, 012
40%. Studio revised the 006, 008 and 009 engagement figures after 11 December: they read 144%,
144% and 317% then, and 61%, 52% and 192% now. The 11 December numbers were early/revised; this
18 December snapshot is the current one. AVP >100% still means loop, not a watch past the end.

**The 008 re-shoot paid for itself.** The first cut held 19.8%, the re-shoot holds 30.3% (+53%
relative), with 419 → 600 views, and only the frame composition changed. A weak opening is fixable
without touching the topic — which is what the re-shoots in section 4 are betting on.

**013 has not been seeded.** Two views and one unique viewer after ~50 hours, 100% from the Shorts
feed. Do not judge its hook or body yet; pause the next upload, and if it is still in single-digit
views after 72 hours, re-upload it later as a new Short instead of deleting it.

**009 and 012 hold the watch-time budget.** Each accounts for 1.7 hours (11.6–11.8% of 14.4 total):
012 from 952 views in three days, 009 from 326 views and looped replay. 005 remains the most
viewed Short (1,141) but its body stays under one loop (48%).

**Subscribing still does not work; the number Short does.** +5 net subscribers on 8,992 views is
0.06%; 003 carries 4 subscribers in Studio's per-video column (80%), with one each from 004, 006
and 008 (the channel's net is +5). The repository link in the description with `?utm_source=shorts`
remains the bridge to measure, not the subscribe CTA.

Public counters on the channel's Shorts tab, 22 December 2026:

| Short | Views |
|---|---|
| 005 — Diffs in the feed | 1.1K |
| 003 — The number | 1K |
| 006 — Permission waits in the panel | 977 |
| 001 — Permission from the phone | 884 |
| 012 — Home screen | 824 |
| 010 — Three agents | 756 |
| 007 — Not phone-only | 750 |
| 004 — Voice input | 703 |
| 008 — Subagents (re-shoot) | 600 |
| 011 — Git | 446 |
| 008 — old cut | 419 |
| 009 — Admin terminal | 327 |
| 014 — Session by link | 240 |
| 002 — English cut | 18 |
| 013 — Word menu | 3 |

Public counters and YouTube Studio analytics, 22 December 2026, ~13:10 MSK (28 days,
24 November – 21 December; per-video "since published"):

| Metric | Value |
|---|---|
| Views | 9.1K |
| Watch time | 14.4 hours |
| Subscribers | +5 net, 5 total |
| Monthly audience | 2,500 (unique viewers) |
| New / casual / regular viewers | 95.7% / 4.3% / 0.0% |
| Views in the last 48 hours | 3 |
| Watch time by device | phone 73.0%, computer 22.2%, TV 2.8%, tablet 1.9% |
| Top countries | Russia 52.2%, Ukraine 8.3%, Netherlands 4.2%, Germany 3.8%, Belarus 1.6% |
| Age | 25–34 48.8%, 35–44 34.2%, 45–54 9.5%, 18–24 6.6%, 55–64 0.9% |
| Gender / subtitles | men 100% / no subtitles 99.4%, Russian 0.6% |
| Traffic source | 28-day breakdown not shown ("not enough data"); 014: Shorts feed 94%, other YouTube pages 4%, other 1% |

Hook and body for every Short — Studio → Video analytics → Engagement, "since published",
22 December 2026. Rows are sorted by "Continued" (small-sample rows at the bottom):

| Short | Length | Views | Continued | Swiped | Avg view | AVP | Likes | Subs |
|---|---|---|---|---|---|---|---|---|
| 001 — Permission from the phone | 0:22 | 884 | **42.7%** | 57.3% | 0:14 | 64% | 5 | 0 |
| 012 — Home screen | 0:28 | 824 | 37.8% | 62.2% | 0:11 | 40% | 2 | 0 |
| 011 — Git | 0:25 | 446 | 35.7% | 64.3% | 0:12 | 49% | 0 | 0 |
| 005 — Diffs in the feed | 0:22 | 1.1K | 34.2% | 65.8% | 0:10 | 48% | 3 | 0 |
| 003 — The number | 0:20 | 1.0K | 33.4% | 66.6% | 0:12 | 62% | 5 | +4 |
| 007 — Not phone-only | 0:22 | 750 | 33.1% | 66.9% | 0:12 | 55% | 1 | 0 |
| 009 — Admin terminal | 0:27 | 327 | 32.3% | 67.7% | 0:51 | **191%** | 0 | 0 |
| 014 — Session by link | 0:28 | 240 | 31.6% | 68.4% | 0:12 | 42% | 1 | 0 |
| 010 — Three agents | 0:20 | 756 | 30.6% | 69.4% | 0:12 | 63% | 6 | 0 |
| 008 — Subagents | 0:23 | 600 | 30.2% | 69.8% | 0:12 | 52% | 1 | +1 |
| 006 — Permission waits in the panel | 0:21 | 977 | 29.9% | 70.1% | 0:12 | 61% | 3 | +1 |
| 004 — Voice input | 0:21 | 703 | 28.0% | 72.0% | 0:10 | 48% | 2 | +1 |
| 008 — old cut, taken down | 0:21 | 419 | 19.8% | 80.2% | 0:12 | 59% | 0 | 0 |
| 002 — English cut | 0:22 | 18 | 58.3%\* | 41.7% | 0:09 | — | 0 | 0 |
| 013 — Word menu | 0:25 | 3 | 100%\* | 0%\* | 0:24 | — | 0 | 0 |

\* Small samples: 002 has 18 views; 013 has 3 views — not a sample.

**The channel stalled between snapshots.** Views moved only from 8,992 to 9.1K and watch time
stayed at 14.4 hours; subscriptions (+5), monthly audience (2,500) and the new/casual/regular
split (95.7% / 4.3% / 0%) are unchanged. Views in the last 48 hours fell from 47 to **3**. The
audience is slightly more concentrated in Russia (52.2% vs 50.6%) and more mobile (73.0% of watch
time vs 71.3%); regular viewers are still 0%: the channel grows at the top of the funnel only.

**014 did not fail the hook, but did not hold the body.** 240 views, 31.6% continued — the
plateau, and the best fresh hook after 001 — yet AVP is 42% (0:12 of 0:28, 0.43 loop), 0 views in
the last 48 hours, 79 unique viewers, 94% of traffic from the Shorts feed and 4% from other
YouTube pages. 98% of its viewers are new, 82% are in Russia. Same pattern as 012: 28 seconds and
a late payoff. The topic works; the body needs 20–22 s and an earlier result.

**Studio revised 012 down and it lost the hook crown.** On 18 December it read 45.0% continued,
952 views and 1.7 hours; on 22 December it reads 37.8%, 824 views and 1.3 hours (public counter
951 → 824). 001 is back on top with 42.7%, followed by 012 (37.8%) and 011 (35.7%). The 18
December claim that "012 took the hook crown" is historical and no longer current.

**The body champion is unchanged: 009 loops at 191%** (0:51 average view on 0:27) on only 327
views, with a 32.3% hook. 001 and 009 lead the watch-time budget at 1.7 hours each; 005 and 003
have 1.5 hours, 006 1.4 hours, and 014 only 0.3 hours from 240 views. 014 is not a re-shoot
candidate: its hook is on the plateau rather than under 30%, so the next edit fixes the body.

**The weak hooks are 004 (28.0%) and 006 (29.9%).** 004 remains the worst live hook and its body
also stays under one loop (AVP 48%), so it is a weaker re-shoot bet than 009. 006 is at 29.9% with
61% AVP and 977 views — the next candidate only if a fourth re-shoot is added.

**013 still has not been seeded.** After ~6 days it has 3 views and 1 unique viewer, all from the
Shorts feed. The 72-hour rule has passed: re-upload it later as a new Short rather than deleting
it. Do not judge its hook or body on this sample.

**Subscribing still does not work; per-video attribution is thin.** +5 net subscribers on 9.1K
views is 0.06%. Studio credits 003 with +4, 004, 006 and 008 with +1 each (gross +7, net +5 after
unsubscribes). The repository link with `?utm_source=shorts` remains the bridge to measure.
External promotion from section 5 (cross-post to Reels, TikTok, VK Clips, Telegram) and the Reddit
playbook (`posts/playbook.md`) is not tracked anywhere in the repo, so its contribution cannot be
read from these numbers.

Public counters on the channel's Shorts tab, 23 December 2026 (~13:57 MSK):

| Short | Views |
|---|---|
| 005 — Diffs in the feed | 1.1K |
| 003 — The number | 1K |
| 006 — Permission waits in the panel | 977 |
| 001 — Permission from the phone | 884 |
| 012 — Home screen | 824 |
| 010 — Three agents | 756 |
| 007 — Not phone-only | 750 |
| 004 — Voice input | 703 |
| 008 — Subagents (re-shoot) | 600 |
| 015 — PDF export | 482 |
| 011 — Git | 446 |
| 008 — old cut | 419 |
| 009 — Admin terminal | 327 |
| 014 — Session by link | 240 |
| 002 — English cut | 18 |
| 013 — Word menu | 3 |
| 016 — First request in Claude Code | 0 |

Public counters and YouTube Studio analytics, 23 December 2026, ~13:55 MSK (28 days,
25 November – 22 December; per-video "since published"):

| Metric | Value |
|---|---|
| Views | 9.5K |
| Watch time | 15.2 hours |
| Subscribers | +5 net, 5 total |
| Monthly audience | 2,500 (unique viewers) |
| New / casual / regular viewers | 95.7% / 4.3% / 0.0% |
| Views in the last 48 hours | 488 |
| Watch time by device | phone 72.4%, computer 22.9%, TV 2.7%, tablet 1.9% |
| Top countries | Russia 49.6%, Ukraine 7.8%, Netherlands 4.0%, Germany 3.6%, Belarus 1.5% |
| Age | 25–34 48.8%, 35–44 34.2%, 45–54 9.5%, 18–24 6.6%, 55–64 0.9% |
| Gender / subtitles | men 100% / no subtitles 94.4%, Russian 0.5% |
| Traffic source | 28-day breakdown not shown ("not enough data"); 015: Shorts feed 96%, other YouTube pages 2%, other 1% |

Hook and body for every Short — Studio → Video analytics → Engagement, "since published",
23 December 2026. Rows are sorted by "Continued" (small-sample rows at the bottom):

| Short | Length | Views | Continued | Swiped | Avg view | AVP | Likes | Subs |
|---|---|---|---|---|---|---|---|---|
| 001 — Permission from the phone | 0:22 | 884 | **42.7%** | 57.3% | 0:14 | 64% | 5 | 0 |
| 015 — PDF export | 0:25 | 485 | **41.1%** | 58.9% | 0:10 | 43%† | 0 | 0 |
| 012 — Home screen | 0:28 | 825 | 37.8% | 62.2% | 0:11 | 40% | 2 | 0 |
| 011 — Git | 0:25 | 446 | 35.7% | 64.3% | 0:12 | 49% | 0 | 0 |
| 005 — Diffs in the feed | 0:22 | 1.1K | 34.2% | 65.8% | 0:10 | 48% | 3 | 0 |
| 003 — The number | 0:20 | 1.0K | 33.4% | 66.6% | 0:12 | 62% | 5 | +4 |
| 007 — Not phone-only | 0:22 | 750 | 33.1% | 66.9% | 0:12 | 55% | 1 | 0 |
| 009 — Admin terminal | 0:27 | 327 | 32.3% | 67.7% | 0:51 | **191%** | 0 | 0 |
| 014 — Session by link | 0:28 | 240 | 31.6% | 68.4% | 0:12 | 42% | 1 | 0 |
| 010 — Three agents | 0:20 | 756 | 30.6% | 69.4% | 0:12 | 63% | 6 | 0 |
| 008 — Subagents | 0:23 | 600 | 30.2% | 69.8% | 0:12 | 52% | 1 | +1 |
| 006 — Permission waits in the panel | 0:21 | 977 | 29.9% | 70.1% | 0:12 | 61% | 3 | +1 |
| 004 — Voice input | 0:21 | 703 | 28.0% | 72.0% | 0:10 | 48% | 2 | +1 |
| 008 — old cut, taken down | 0:21 | 419 | 19.8% | 80.2% | 0:12 | 59% | 0 | 0 |
| 002 — English cut | 0:22 | 18 | 58.3%\* | 41.7% | 0:09 | — | 0 | 0 |
| 013 — Word menu | 0:25 | 3 | 100%\* | 0%\* | 0:24 | — | 0 | 0 |
| 016 — First request in Claude Code | 0:23 | 0 | — | — | — | — | 0 | 0 |

\* Small samples: 002 has 18 views; 013 has 3 views — not a sample. 016 was published at 13:52
on 23 December, ten minutes before this snapshot: 0 views, no data yet.

† Preliminary AVP: the engagement page's retention chart is still processing; the channel's
"latest video" card reads 43%.

**015 restarted distribution on its first day.** Channel views moved from 9.1K to 9.5K, watch
time from 14.4 to 15.2 hours and views in the last 48 hours from 3 to **488**; subscribers (+5)
and monthly audience (2,500) did not move. 015 alone took 485 views in ~24 hours (485 in the
last 48 hours), 96% from the Shorts feed, with the rest of the channel adding almost nothing
(012 +1, 011 +1). The previous Short, 014, stayed at 240 views with 0 in the last 48 hours.

**015 has the strongest opening since 001 — and the same weak body as 012 and 014.** 41.1%
continued sits just under 001 (42.7%) and above the revised 012 (37.8%). The hook and topic work;
the body does not: AVP 43% (preliminary), average view 0:10 of 0:25 (0.4 loop), 0 likes, 0
shares, 0 subscribers, 0.8 hours of watch time. Early first-day numbers can be revised and the
retention chart is still processing, but the pattern matches 012 and 014: 25–28 seconds with a
late payoff. Not a re-shoot candidate; shorten the body to 20–22 s and show the finished PDF
sooner.

**The audience did not change with the new views.** New viewers 95.7%, casual 4.3%, regular 0.0%;
Russia 49.6% (down from 52.2% on 22 December), Ukraine 7.8%, Netherlands 4.0%, Germany 3.6%,
Belarus 1.5%; phone 72.4% of watch time (down from 73.0%), computer 22.9%; men 100%; no subtitles
94.4%, Russian 0.5%. The new views are coming from the same cold Shorts-feed audience.

**Studio's 22 December revisions held.** 012 is 825 views / 37.8% / AVP 40% (no further
revision); 014 is 240 / 31.6% / 42%; 013 is still 3 views after ~7 days, all from the Shorts
feed — the 72-hour rule has long passed, so re-upload it later as a new Short rather than
deleting it. 016 got 0 views in its first ten minutes: too early to judge; do not upload
another Short into the same 24 hours.

**The body champion is still 009: 191% AVP** (0:51 on 0:27, 327 views, 32.3% hook). 001 and 009
lead watch time at 1.7 hours each; 005 and 003 have 1.5 hours, 006 1.4 hours, 015 0.8 hours from
one day. The weak hooks are unchanged: 004 (28.0%, AVP 48%, 703 views) and 006 (29.9%, AVP 61%,
977 views). 004 stays a weaker re-shoot bet than 009 because its body does not loop.

**Subscribing is still flat; 015 added 0 subscribers on 485 views.** +5 net subscribers on 9.5K
views is 0.05%; per-video attribution is unchanged (003 +4, 004, 006 and 008 +1 each). The
repository link with `?utm_source=shorts` remains the bridge to measure; external cross-posting
and the Reddit playbook are still not tracked in the repo.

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
