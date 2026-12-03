# r/ClaudeAI — post draft

**Title:** I got tired of babysitting Claude Code in a terminal, so I put it in a browser tab

---

I run Claude Code locally all day, and the thing that kept annoying me wasn't the model — it was
being chained to the machine. The agent stops for a permission, or asks a question, and if you're
not at that keyboard the turn just sits there. Ten minutes. An hour. Until you come back.

So I built a panel around it. It's a small Rust server in Docker plus an agent on your machine: the
agent connects out over WebSocket, so there are no open ports, no VPN, no exposed terminal.

You get the session feed in a browser tab, on any device. Permission requests arrive as cards with
the actual command or diff in them, and you answer from your phone. Same for questions with options.

A few things that turned out to be more interesting than expected:

- **Permissions.** Claude Code's `PermissionRequest` hook is what makes this work without patching
  anything. The hook posts the request and waits; if the panel isn't watching, it times out after 45
  seconds and the prompt falls back to the terminal exactly as before. That timeout is the whole
  reason the thing can be optional rather than all-or-nothing.
- **Feeds.** Claude Code gives you JSONL transcripts, opencode gives you a local HTTP API, Codex
  gives you `codex app-server` over JSON-RPC. Three completely different models of "what a session
  is", glued behind one view.
- **Diffs.** `structuredPatch` from `toolUseResult` is enough to render a real coloured diff inline,
  instead of a wall of JSON with a file path on top.
- **Voice.** I dictate tasks from my phone. GigaAM v3 runs on the agent's machine, so the audio never
  leaves it — a 300 MB model, about a second per 10 seconds of speech.

It's small on purpose: the server sits at ~0.7 MB of resident memory, the image is 1.7 MB, the agent
about 6 MB. The frontend is plain JavaScript with no build step, because a WASM build would have
doubled the image for no benefit.

It also develops the way it is used: the repo has a `CLAUDE.md` and a `.claude/skills` folder, so
most of this was written in the same loop the panel is meant to watch.

Honest limitations, because there are several:

- Typing into a live terminal is Windows-only (it drives the console). Everything else — feeds,
  permissions, files, Git — is cross-platform.
- The UI is Russian only. No i18n yet; that's the next thing if anyone outside RU actually uses it.
- It's a side project. Auth is a token in the config, not a user system.

Landing page with a walkthrough: https://agarkoff.github.io/aipanel/
Repo: https://github.com/agarkoff/aipanel

I made a 20-second demo of the permission flow if you'd rather watch than read:
https://youtube.com/shorts/vhxQs2rlpnw

Curious whether other people hit the same "agent is waiting and I'm not there" problem, or if I'm
the only one who leaves sessions hanging overnight.
