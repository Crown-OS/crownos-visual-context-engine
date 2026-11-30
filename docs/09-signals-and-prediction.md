# 09 — Signals, Prediction and the Two Consumers

Status: **RESEARCH, 2026-11-29. Decisions added 2026-11-30 (§29.1).** Nothing in this file is built yet.
Scope: what the VCE must give to the Suja suggestions work and the agent workspace v1 work, what the VCE can learn from each app and from the compositor, how to predict the next action, and the privacy rules for each new signal.

This file adds to [01-research.md](01-research.md) and [03-memory.md](03-memory.md). It does not repeat them. Tags are the same as in the [README](README.md#how-to-read-this): **[V]** verified, **[R]** reported, **[A]** assumption.

Inputs:
- `suja/docs/suggestions-plan.md` (Suja suggestions and agent tasks, milestones S0 to S6).
- `content/agent-workspace-v1/IMPLEMENTATION_PLAN.md` (agent workspace, milestones M0 to M6).
- A code audit of this repo, crownpositor, crownos-protocols, crownos-computer-use and crownui on 2026-11-29.
- Web research on per-app signals, next-action prediction, proactive assistants, local screen models, memory extraction and privacy attacks.

---

## 20. What the two consumers need

### 20.1 Suja suggestions

Suja shows at most three pills when the user taps Super. A pill starts an agent task. Suja asks the VCE for one call, `context_pack(budget_tokens)`, in less than 30 ms.

| Need | VCE capability | State today |
|---|---|---|
| Focus: app, title, document, project, workspace | Working memory | Built, but `DocKey::File` is never produced, so the editor file is not known [V] |
| Redacted screen text of the focused window | `text_lines` of the open segment | Built for a11y and OCR. The secret filter drops the whole observation, so key names are lost [V] |
| Recent actions (15 min) | An action ring | Not built. Input is summed into the segment and the sequence is lost [V] |
| `predicted_next` top 5 with probabilities | A sequence model | Not built |
| Related memories | Hybrid search | Keyword only. No vector index [V] |
| Preferences (picked and dismissed pills) | `preferences` table, `remember` | Table does not exist. `remember` is a stub [V] |
| Interaction events (Alt+Tab, keybinds, workspace switch) | `crownos_context_v1` v3 | Not in the protocol [V] |
| Never a secret value | Redaction | Partial. See §21.2 |

### 20.2 Agent workspace v1

The agent workspace plan does not call the VCE. But it changes what the VCE sees:

- Each agent gets a hidden output `AGENT-<n>` with its own windows. These windows reach context clients today, with `placement.output = AGENT-n` [V].
- Takeover moves agent windows to a user workspace. The VCE sees only a placement change and a focus change [V].
- Each agent names its task with `begin_task(title)`. That is a good episode boundary, but no event brings it to the VCE.
- Agent focus changes through window-control look like user focus changes [V].

Result: if the VCE does nothing, agent work goes into the user's memories, and the sequence model learns agent behaviour as user behaviour. §23 gives the fix.

---

## 21. The VCE today: audit results

### 21.1 Bugs to fix before new work

| # | Bug | Where | Effect |
|---|---|---|---|
| B1 | Segment and episode ids start at 1 after each restart | `crown-contextd/src/shared.rs:23` uses `Engine::default()`; `context-store/src/queries.rs:149` upserts `ON CONFLICT(id)` | New segments write over old rows. Old `t_start`, `app_id` and text lines stay, so rows mix two sessions [V] |
| B2 | `forget --app` with an unknown app deletes the whole range | `queries.rs:503-535`: unknown key gives `NULL`, and `?3 IS NULL` matches all rows | Data loss [V] |
| B3 | `forget --app` misses event rows | `pipeline.rs:187-190` keys events by lowercased `app_id`; the `apps` table uses the desktop-file key | Titles stay after forget [V] |
| B4 | Working memory is saved but never restored | `load_working_memory`, `with_next_ids` have no callers | Context is empty after restart [V] |
| B5 | `pause(seconds)` never resumes, and the closing segment is not written | `api.rs:398-419` | Lost data, stuck pause [V] |
| B6 | `remember` writes the asserted value in clear text to `audit` | `api.rs:352-371` | Privacy leak [V] |
| B7 | Window titles are not scanned for secrets | `pipeline.rs:435-443` checks only `Text` and `Frame` | A token in a terminal title is stored [V] |
| B8 | The compositor never sends `selection` or `session=idle` | `crownpositor/protocols/src/crownos_context/mod.rs:327-345` has no caller | The Copy capture trigger and the idle path are dead [V] |
| B9 | Injected input counts as user input, also on the lock screen | `crownpositor/compositor/src/input/mod.rs:25-28` counts before the lock check; `input/injected.rs` feeds `process_input_event` | Agent typing and lock-screen keys go to the last focused window [V] |
| B10 | ~~No retention~~ Wrong: `crown-contextd/src/retention.rs` forgets everything older than `retention_days` once an hour (commit 99bc3c6). The audit missed it | — |

### 21.2 Secret filter gaps

Status 2026-11-30: commit 99bc3c6 fixed the name rule, added the prefixes below except `sk_live_` and database URLs, and keeps `NAME=<secret>` lines instead of dropping the observation. V0 adds span redaction of window titles. What follows is the state before 99bc3c6.

`context-policy/src/secrets.rs:46-91` had 8 rules. A match dropped the observation.

- `\b` does not match between `_` and a letter. So `OPENAI_API_KEY=…`, `GITHUB_TOKEN=…` and `NVIDIA_NIM_API_KEY=…` do not match the keyword rule [V].
- `sk-[A-Za-z0-9]{20,}` does not match `sk-proj-…` or `sk-ant-…` [V].
- No rules for `nvapi-`, `hf_`, `xox[bp]-`, `AIza`, `glpat-`, `github_pat_`, `sk_live_`, or database URLs with a password [V].
- No entropy rule, although docs/02 says "regex+entropy" [V].
- Default exclusions `bitwarden` and `1password` are exact globs and can miss `com.bitwarden.desktop` [A].

### 21.3 Where the docs and the code disagree

- README says `context-capture` is "not started". It is a full pipeline.
- README says "forget with cascade" and "heartbeat merge". `cascade` is ignored and `merge_heartbeat` has no caller.
- docs/03 §9.2 lists `projects`, `procedures`, `preferences` and `vec_*`. These tables do not exist.
- docs/07 lists `context_pack`, `procedures`, `preferences`, `subscribe` and others. None is in `context-protocol`.
- docs/02 says the engine reads `/proc/<pid>/fd` and cwd. No code does this.

---

## 22. Signal catalogue

### 22.1 Cost and trust tiers

| Tier | Method | Cost | Example |
|---|---|---|---|
| T0 | Title, app_id, URL rule | Near zero | `· Pull Request #412 · owner/repo · GitHub` |
| T1 | a11y role or state, process state, file state, D-Bus | One read on focus change | `ROLE_ALERT`, `git status`, MPRIS |
| T2 | OCR text rule on changed tiles | 30–150 ms GPU | `error[E0382]`, `<<<<<<<` |
| T3 | Small VLM or element detector | 0.5–3 s | Canvas apps, apps with no a11y |

Rule: go to the next tier only when the lower tier gives nothing and the window has had focus for 2 s or more [A].

### 22.2 Compositor signals

The compositor already sends window geometry, state bits, focus, session lock and input counts. The table lists what it knows but does not send. All are cheap. None carries typed text.

| Signal | Source in crownpositor | Use | Risk |
|---|---|---|---|
| Keybind action name | `State::handle_action` (`state/actions.rs:34`) is one choke point | `keybind(close_window)` actions | Low. For `Spawn(argv)` send the basename only |
| Alt+Tab, overview, launcher, dock activation | `state/windowcontrol.rs`, `state/overview.rs`, `handlers/crownos_app_icons.rs` | How the user moves between windows | Low |
| Workspace switch, window moved to workspace | `shell/workspace_scope/mod.rs`, `actions.rs:93,97` | `switch_workspace` actions | Low |
| Focus cause (click, keybind, Alt+Tab, activation, dock, window-control) | Focus setters in `input/mouse/mod.rs`, `actions.rs`, `handlers/xdg_activation.rs`, `handlers/crownos_window_control.rs` | Separates user focus from agent focus (§23) | Low |
| Close cause (keybind, client exit, window-control) | `actions.rs:68`, `crownos_window_control.rs:41-47` | "Closed the error dialog" vs "app crashed" | Low |
| xdg-activation provenance (app A opened app B) | `handlers/xdg_activation.rs:25-45` | "Link from chat opened the browser" | Medium. Links apps |
| Clipboard: source window, MIME types, target of the next paste | `handlers/selection.rs:33` (hook exists, no override) | Copy-from-X, paste-into-Y pairs (§22.3) | Medium. Never content |
| Idle and idle-inhibit | `state/lock_screen/idle.rs:30`, `handlers/idle_inhibit.rs` | Session boundaries, "watching video" | Low |
| Screencast or screenshot active | `handlers/crownos_screencast.rs`, `image_copy_capture.rs` | "In a call, sharing screen": hold the pills | Medium |
| text-input-v3 content purpose | `state/text_input_purposes.rs` | Field kind: url, email, terminal, password, pin | Low. Never preedit |
| Tiling, snap, split | `layout/tiling.rs`, `shell/snap.rs` | Layout habits, a weak signal | Low |
| Layer surfaces (launcher, notifications) | `handlers/layer_shell.rs` | Launcher open time | Low |

Proposal: `crownos_context_v1` version 3 adds **two** things, not one:

```
event interaction(kind: uint, detail: string, origin: uint, time: uint)
  kind:   workspace_switched | window_switched | keybind_action | overview_opened
          | launcher_opened | dock_activated | window_moved_to_workspace | window_closed
          | clipboard_set | clipboard_pasted
  detail: action name, switch method, or MIME class. Never text or key names.
  origin: user | agent | injector | window_control | client
arg origin on focus and input_activity (new in v3)
```

The `interaction` event is the one in the Suja plan §2.3. The `origin` argument is new. §23 explains why it is necessary.

### 22.3 What "what the user types" can mean

Wayland gives global input only to the compositor. The compositor already sends counts in 2 s buckets, with no key identity (01 §2.4).

**Safe derived features** [A]:

| Feature | From | Use |
|---|---|---|
| Activity mode: writing, editing, navigating, commanding, reading | Ratios of text, edit, nav, chord and scroll counts per bucket | Segmentation, "stuck" signal (long editing plus failing builds) |
| Field kind being typed into | a11y focus role (`ENTRY`, `TERMINAL`, `DOCUMENT_TEXT`) and text-input-v3 purpose | "Typing a URL", "typing in a terminal" |
| IME composition on or off | Preedit events, as a boolean | Do not interrupt during composition |
| Copy-from-X, paste-into-Y | Clipboard source window + next paste target | `(API-keys page → editor .env)` means keys are being filled. `(terminal → chat)` means an error is being shared |
| Typing minutes per app per hour | Sum of buckets | Preference memory |

**Features that must not be stored**, and why:

- **Per-key or per-digraph timing.** About 1 bit per key pair leaks. This made password search 50 times faster (Song, Wagner, Tian, USENIX Security 2001) [R].
- **Typing rhythm over time.** TypeNet identifies a person from 50 keystrokes at about 2.2 % EER, also at 100 000 users ([arXiv 2101.05570](https://arxiv.org/abs/2101.05570)) [R]. Hold-time variance separates early Parkinson's at AUC 0.81 (Giancardo 2016) [R]. Typing features classify emotion at about 80 % [R].
- **A persisted series of 2 s buckets.** It gives speed, pause distribution and error rate, which are the same identity and mood features [A].

**Rules:**
1. 2 s buckets live only in the RAM action ring (15 min). They are never written to disk.
2. A segment stores `active_us`, the total text count, and the edit ratio quantised to 4 levels.
3. Action symbols (§24) have 1 s time resolution. A `type_burst` symbol has no length and no speed.
4. The context pack gives only a category: `typing | reading | idle | pointer`.
5. Text counts are zero while the field purpose is password or pin, while the session is locked, and while the window is sensitive. This includes injected input (B9).

### 22.4 What the screen shows: states worth knowing

| Screen state | Pill it enables | Cheapest detector | Next tier |
|---|---|---|---|
| Failed build or test | "Explain and fix" | Shell hook: exit ≠ 0 and command head in `cargo`, `npm`, `pytest`, `make` | OCR `error[E`, `FAILED`, `npm ERR!` |
| Merge conflict | "Resolve the conflict" | `git status --porcelain=v2`: `u` lines | OCR `<<<<<<<` |
| `.env` with empty secret keys | "Fill keys from Secrets" | Title gives a `.env` file, then a names-only file parse (§22.6) | OCR rule `^[A-Z0-9_]+=\s*$` |
| API-keys dashboard | "Save the key to Secrets" | URL rule table | OCR "API keys", "Create new secret key". Mark the window sensitive |
| Login page | "Fill login" | a11y `PASSWORD_TEXT`, text-input purpose `password` | OCR "Sign in" |
| 2FA prompt | "Get the code" | text-input purpose `digits`/`pin`, extension `one-time-code` | OCR "verification code" |
| PR page | "Summarise the PR", "Check CI" | Title `· Pull Request #n ·`, URL `/pull/n` [V, checked 2026-11-29] | — |
| CI run failed | "Open the failed job" | URL `/actions/runs/`, notification | OCR ✗ marks |
| Error dialog | "Explain this error" | a11y `ALERT` or `DIALOG` role + text | OCR on a small modal |
| Form with empty required fields | "Fill the form" | a11y `ENTRY` with `REQUIRED` and empty text | VLM. OCR cannot see an empty field |
| Video, meeting, game | No pills | MPRIS `Playing`, PipeWire camera/mic in use, `wp_content_type_v1`, fullscreen | — |

Text rules at T0 to T2 cover most of these states [A]. A VLM is needed only for apps with no a11y and little text.

**Classifier** [A]: a multi-label logistic head over hashed title tokens, URL path n-grams, top OCR lines, an a11y role histogram, app_id and the segment embedding. Rules give the first labels. Pill feedback (§26) gives more. It runs in microseconds. A VLM fallback uses an enum grammar `{"state": <enum>, "confidence": 0..1}` (about 10 output tokens) with the image long edge at 1024 px or less.

### 22.5 Per-app sources

Cost: Z near zero, L one read, M a file copy or OCR, H VLM.

**Code editors**

| App | Best source | Fallback | Notes |
|---|---|---|---|
| VS Code | Title `${dirty}${activeEditorShort} - ${rootName} - ${appName}` (user can change it, read `settings.json` `window.title`) ([docs](https://code.visualstudio.com/docs/reference/variables-reference)) [R] | The accessibility tree (§22.7) | AT-SPI gives no editor text on Linux in basic mode (eval/results/a11y-cost-2026-11-23.md) [V]. Full renderer accessibility and `editor.accessibilitySupport: "on"` are not measured yet (spike §29.2). No VS Code extension (decision 4) |
| Zed | Title (`window_title_format` from v1.20) [R] | The accessibility tree | Upstream AT-SPI not confirmed |
| JetBrains | Title | The accessibility tree | AT-SPI not reliable under WLToolkit [unverified]. The built-in MCP server is not used (decision 4) |
| Neovim | Terminal signals + `nvim` child in `/proc` | `nvim --server <sock> --remote-expr` | — |

Root path from the title: the title gives only the folder **name**. Resolve it to a path through `/proc/<pid>/cwd` of the editor's child processes (language servers, terminals and git run in the root) [A]. The VCE does not read app-private state files such as `state.vscdb` (decision 4). This produces `DocKey::File`.

**Terminals**

OSC 7 (cwd) and OSC 133 (prompt and command marks with exit status) go to the terminal, not to the VCE. Only kitty (`kitten @ ls`: `cwd`, `last_reported_cmdline`, `last_cmd_exit_status`) and wezterm (`wezterm cli list`) give them back [R]. foot, ghostty and Alacritty give no read API [R].

Decision: a **CrownOS shell hook**, the same for all terminals, **on by default** (decision 2). bash `PROMPT_COMMAND`, zsh `precmd`/`preexec`, fish `fish_preexec`/`fish_postexec` send `{cwd, command head, exit, duration}` to a VCE socket [A]. Rules for it:
- Send `argv[0]` and the subcommand only (`cargo test`, `git push`). Run the secret scanner on the rest and drop it.
- Skip commands that start with a space (`HISTCONTROL=ignorespace`) and fish private mode.
- A `sudo` or `ssh` foreground marks the context as lower trust. Password prompts zero the text counts.

Fallbacks: kitty and wezterm APIs, Atuin `history.db` (has exit and duration), the existing `/proc` `tpgid` walk for cwd, tmux `list-panes`. VTE terminals give AT-SPI text.

**Browsers**

- The user's own Chromium profile cannot be read over CDP. From Chrome 136, `--remote-debugging-*` is ignored on the default profile ([Chrome blog](https://developer.chrome.com/blog/remote-debugging-port)) [R]. Firefox removed CDP [R]. CDP stays for the agent browser profile in computer-use.
- Decision: a **CrownOS browser extension** (decision 3). It talks to the VCE through native messaging and sends the URL, the incognito flag, the page kind and the kinds of focused fields (password, one-time code). It never sends page text or field values. Page text comes from the accessibility tree, as for other apps.
- Without the extension: title (Z) and AT-SPI `DocURL` when a11y is on (L). The VCE does not copy the `History` or `places.sqlite` files.
- Store the host and a path class. Remove query strings (`code=`, `state=`, tokens).
- Page kinds come from a **rule table in data, not code**: PR, issue, CI run, API-keys page, docs host, video, login.

**Chat and mail.** Slack and Discord are Electron, so they have a11y only when it is on before launch. The best source is crownotify notifications (app, summary, body). Keep a short TTL and an opt-out per app. Never read a draft. Do not read Thunderbird's mail index by default.

**Office and documents.** LibreOffice gives a full AT-SPI tree. Recent files: `registrymodifications.xcu` PickList and `recently-used.xbel`. Okular keeps the last page in `~/.local/share/okular/docdata/`. Obsidian keeps open tabs in `<vault>/.obsidian/workspace.json`.

**Design and media.** Figma on Linux is a browser tab. Never use Figma's cloud MCP for passive context. Blender has no AT-SPI. Its recent files are in `recent-files.txt`, and `/proc` shows `blender -b` renders. GIMP and Inkscape give a11y for menus and dialogs, not the canvas. Kdenlive renders through `melt` children. Long renders that finish are a good pill trigger ("open the output").

**File managers.** Nautilus (GTK4) and Dolphin (Qt6) give the path bar and selection over AT-SPI. Watch `~/Downloads` with inotify: a new `.zip` or `.pdf` is a good trigger.

**Media and calls.** MPRIS gives play state and the title. A PipeWire camera or mic node in use means a call. In both cases, show no pills and capture no frames. Store a category, not track names.

**Games.** `wp_content_type_v1 = game` + fullscreen, or `SteamAppId` in `/proc/<pid>/environ`. Pause capture and OCR. Free the GPU budget.

**Sensitive apps.** Use a static veto list by app_id: KeePassXC, Bitwarden, 1Password, Seahorse, KWalletManager, crownos-secrets-manager, the polkit agent, pinentry. Also `chrome://password-manager` and `about:logins`. Store only "sensitive app, N seconds". For settings apps, store the panel name only.

### 22.7 One reader for all apps: the accessibility tree

Decision 4: the VCE has no per-app integrations except the shell hook and the browser extension. It reads every other app through its accessibility tree, in the same way as Vercel's agent-browser ([repo](https://github.com/vercel-labs/agent-browser), [snapshots](https://agent-browser.dev/snapshots)) [R] and crownos-computer-use (`@s3:e7` refs) [V]:

- One snapshot per read: a compact list of nodes with role, name, value and state. Non-interactive containers are removed. Each interactive node has a short ref that is valid only for that snapshot.
- The VCE stores no refs. It uses the snapshot for text lines, screen states (§22.4) and redaction boxes. Computer use uses the same kind of snapshot to act.
- Changes to the collector today (`context-collect/src/a11y/`):
  - Read names for buttons, menu items and other interactive roles, not only for labels (`node.rs:34-45`).
  - Read the `Value` interface, for empty-field and form states.
  - Read `REQUIRED`, `EDITABLE`, `CHECKED` and `FOCUSED` states.
  - Keep the password stop (`read.rs:53-54`).
- One snapshot builder for the VCE and computer use, in a shared crate, so both see the same tree. Computer use calls `Component.GetExtents`. That raises Chromium's accessibility mode and its cost, so the shared builder asks for extents only when an agent or the redaction pipeline needs boxes [A].
- Electron apps (VS Code, Slack, Discord) give a tree only when accessibility is on before they start. The session accessibility setting turns it on (`crownpositor/compositor/src/state/session_accessibility.rs`) [V]. The cost and the text it gives for VS Code are spike §29.2.
- OCR stays the fallback for apps with no tree (Blender, games, canvas areas).
- System-wide sources are not app integrations, and they stay: notifications, MPRIS, PipeWire, `recently-used.xbel`, `/proc` and `git status` in a known repo root.

**CrownUI apps.** Each crownui app has an MCP socket with `ui_tree` (`crownui/mcp/src/endpoint.rs`) [V]. The VCE does not read it yet (`structured_text.rs:1-2`) [V]. This is the best source for CrownOS apps: full tree, roles and secret-input flags at no OCR cost.

### 22.6 The `.env` example, end to end

1. T0: the VS Code title gives `.env` and the folder name.
2. T1: the root path comes from `/proc` (§22.5).
3. T1: the VCE reads `<root>/.env` once, line by line. It keeps `KEY` and `empty | set` and drops every value at parse time. It does not embed the file and does not store the lines.
4. The semantic writer stores facts: `project uses env OPENAI_API_KEY (empty)`.
5. The context pack gives `screen_state: env_file_with_empty_secrets` and the names.
6. Suja checks the names against the secrets manager `list` and makes the pills.

No value reaches OCR, the store or a model. This is cheaper and safer than OCR [A]. Decision 1: the VCE may read the focused file for **key names only**. The reader:
- opens only the focused document, and only when its name matches `.env*`, `*.pem`, `id_*`, `*.key` or `credentials*`;
- keeps for each line the name before `=` or `:` and a flag `empty | set`, and drops the value in the same step, before the line leaves the reader;
- keeps nothing for a `*.pem`, `id_*` or `*.key` file except "key file open";
- stores no line, makes no embedding, and sends nothing to a model;
- has a test that fails if any value byte from a fixture reaches the store, the pack or a log.

---

## 23. Agent and user actions

### 23.1 What happens today [V]

| Path | Counted in `input_activity` | Reported as focus | Identity in the event |
|---|---|---|---|
| Agent cursor (`agent-N` wl_seat) | No. Driven input does not go through `process_input_event` | No. `focus_changed` returns for other seats | None |
| Input injector (fallback when the cursor is gone) | **Yes, as user input** | Yes | None |
| Window-control requests from agents (focus, move, close) | — | **Yes, as user focus** | None |
| Windows on `AGENT-n` and `HEADLESS-1` | — | Window events reach the VCE with the output name | Output name only |

The VCE ignores `placement.output`. Agent windows open segments and can be captured.

### 23.2 What is needed

1. **Compositor:** the `origin` argument on focus, `input_activity` and `interaction` (§22.2). Count injected input apart from device input. Set the agent-workspace flag for `AGENT-n` as well as `HEADLESS-1`. Keep a window property `agent_owner` that stays after takeover, so the VCE can tell "the agent opened this" from "the user opened this".
2. **Protocol:** a `task` event on the context manager with the agent name, the task tag from `begin_task` and start or end. It needs scope Metadata.
3. **VCE:**
   - Observations with `origin != user`, or on an `AGENT-*` or `HEADLESS-1` output, go into **agent episodes**. They never go into user segments, the action ring or the sequence model.
   - Agent episodes are still useful. They answer "what did the agent do in the last hour" and let Suja show a pill like "review what the agent changed" after a takeover.
   - After a takeover, the windows become the user's. The first user action on them starts a normal segment.
   - Until the compositor sends `origin`, the VCE skips windows on `AGENT-*` and `HEADLESS-1` outputs.

---

## 24. Next-action prediction

### 24.1 Action vocabulary

Actions are a closed set of symbols, as in the Suja plan §2.2: `focus(app)`, `open(doc_kind)`, `switch_workspace`, `switch_window(via)`, `keybind(action)`, `copy`, `paste_burst`, `type_burst`, `run_in_terminal(command_head)`, `visit(site)`, `suja_task(kind)`. Additions from this research:

- `screen_state(kind)` from §22.4, for example `screen_state(build_failed)`.
- `command_result(head, ok|failed)` from the shell hook.
- `file_event(download_landed | render_done)`.
- `agent_task(started | finished | taken_over)` from §23 (context only).

Rules:
- Each symbol is interned as a `u16` at two levels: `focus(firefox)` and `focus(*)`.
- Repeats of the same symbol collapse into one.
- `copy`, `paste_burst`, `type_burst` and `screen_state` are **context** symbols. They are never shown as pills.
- Sensitive sites and apps (health, finance, religion, job search) become `visit(sensitive)` and `focus(sensitive)`.

### 24.2 Why not a plain n-gram

- With little data for one person, a fixed order-3 n-gram mostly sees contexts it has not seen before. Variable-order Markov models that blend orders (PPM-C, CTW) did best in a six-predictor comparison (Begleiter, El-Yaniv, Yona, JAIR 2004) [R].
- A first-order table with exponential decay (IPAM) got about 40 % top-1 and 75 % top-5 on Unix commands (Davison and Hirsh 1998) [R].
- PPM for app launches gets about 81 % Recall@5 without training (Parate et al. 2013) [R].
- Deep models (MISApp: 84 % Acc@1 on LSapp) need data from many users, so they do not help one user in week one [R].
- Time of day helps mostly at the start of a session, where there is no sequence yet [R].

### 24.3 Recommended model: `ppm-mix` [A]

A new crate `context-predict`. A mixture of six small experts:

| Expert | Predicts from | Why |
|---|---|---|
| E1 PPM-C, orders 0–3 | The action stream | Main sequence model |
| E2 | Project + last action | Different projects, different habits |
| E3 | Hour bucket (6) × weekday or weekend, session-start flag | First action of a session |
| E4 | Recency: Σ exp(−age/τ) over the last 50 actions, τ = 10 | Wins in the first days |
| E5 | Prefix of a mined procedure (§24.4) | Long known routines |
| E6 | Uniform, ε = 10⁻³ | No zero probability |

- **Mixing:** Fixed Share (Herbster and Warmuth 1998). `w ← w · p(observed)`, normalise, then mix 1 % back to uniform. It recovers fast after a change of project. Keep two weight sets: session start and in session.
- **Calibration:** one temperature, fitted each night on the last 2000 predictions. Track ECE over 10 bins. Alert above 0.05.
- **Decay:** forward decay on active time, not wall time. Half-life 14 days for E1, E2 and E5, and 30 days for E3.
- **Priors:** a small table of known successors (`git commit` → `git push`) with pseudo-count 0.5. They decay out.
- **Data:** an open-addressing table keyed by a u64 context hash, at most 32 768 contexts. Each context has 12 Space-Saving slots `{symbol u16, mass f32}`. About 160 bytes per context, so about 5 MB in all. An update touches about 6 contexts, in less than 1 µs. A prediction merges at most 72 candidates in 1–2 µs.
- **Storage:** a snapshot as one blob next to `working_memory` every 60 s, in SQLCipher.

### 24.4 Procedures

Each night, on AC power and when idle, run PrefixSpan on episodes (or 30-minute windows when segmentation is weak):

- `min_support = max(3, 1 % of sequences)`, seen on 2 or more days.
- `max_gap = 3 symbols or 5 min`. `max_len = 6`.
- Keep closed patterns only (BIDE+ style), so a pattern and its sub-patterns are not all shown.
- Drop patterns made only of context symbols.
- Next-step confidence = `support(prefix + x) / support(prefix)`.
- The small LLM names a pattern only when it becomes `offered`.

This needs the action sequence on disk. Store **action symbols** with 1 s resolution in a new `actions` table. Never store input buckets (§22.3).

### 24.5 Evaluation

- Replay the user's own log in time order. Predict, then learn from the true next action.
- Report log-loss, Hit@1, Hit@3, Hit@5, MRR and ECE. Compare with most-recent, most-frequent and order-1 Markov.
- Targets after two weeks of data: Hit@5 60–80 %, Hit@3 50–65 % [A].
- Add a small per-user GRU only if `ppm-mix` does not improve after eight weeks.
- `eval/` gets a scripted day with repeated sequences (Suja plan S1) and agent episodes mixed in. The test passes only if agent actions do not change the predictions.

---

## 25. Memory additions

### 25.1 Semantic writer

- **Extractors:** deterministic rules first (paths, repos, URLs, issue keys, env var names, emails as hashes). Then GLiNER2 (205 M parameters, Apache, CPU, schema-driven NER) on each segment ([arXiv 2507.18546](https://arxiv.org/abs/2507.18546)) [R]. The small LLM writes facts only at segment close, in the existing daily call budget.
- **Closed predicates.** Small models make near-copies of predicates when the schema is open. A closed enum stops this. Each predicate is *functional* (`status`, `version`, `assigned_to`: a new value closes the old one) or *multi-valued* (`mentions`, `works_on`).
- **Entity resolution,** as in Graphiti's `dedup_helpers.py` [V]: exact normalised name, then an entropy gate (short or low-entropy names go to the LLM), then MinHash over 3-gram shingles (32 permutations, bands of 4) with Jaccard ≥ 0.9. Add an embedding cosine check (≥ 0.92, same kind) before the LLM step.
- **Importance:** ACT-R base-level activation `B = ln(n) − 0.5 · ln(t_since_last)` from `mention_count`, `first_seen` and `last_seen`. The retrieval prior is `importance × σ(B)`. Prune facts when `B` is low and confidence is below 0.3.

### 25.2 Vectors

- sqlite-vec int8 is about as slow as float32 at 100 000 vectors (about 39 ms). Bit vectors are about 2 ms [R]. The 10–20 ms estimate in 03 §9.1 is too low [A].
- Store a 256-bit column (32 bytes) for the first scan, then rescore the top 200 with int8. At 10⁶ segments that is 32 MB of bits and about 20 ms on disk [A].
- Start fusion with RRF, k = 60. When there are about 200 labelled retrieval clicks, fit a weighted sum per query kind (Bruch et al., TOIS 2023) [R].

### 25.3 The context pack in 30 ms

`context_pack` never runs a new vector scan:

- On each focus or segment change, a background job runs hybrid retrieval (FTS5 top 100, vectors top 100, entity neighbours). It writes the result to a RAM `related_cache` keyed by `(doc_key, project)`.
- `context_pack` reads working memory, the action ring, `ppm-mix` top 5, the cache and the newest text lines of the open segment. All of this is in RAM or the warm page cache.

### 25.4 Preferences

Suja writes feedback through `remember` (scope MemoryWrite). The VCE keeps a Beta(α, β) per `(action, context key)` with a 30-day half-life (03 §8.2):

| Event | Update |
|---|---|
| Picked | α += 1 |
| Dismissed | β += 1, and hide this pair for 24 h |
| Shown, not picked | β += 0.25 |
| Picked, then the task was cancelled or undone | β += 2 |
| Three dismissals | Hide until the project or app changes |

---

## 26. Ranking and latency (shared with Suja)

- No shipping product publishes acceptance rates. Every product is user-invoked (Click to Do, Dia, Apple) or narrow and precise (Magic Cue). ChatGPT Pulse, a broad push product, is being retired [R].
- ProAgentBench (2026, real desktop data): timing is easier to predict than intent (64 % vs 37 %). A 5-minute history window is best. Knowledge-graph memory raises intent accuracy from 0.31 to 0.40. Chain-of-thought hurts small models ([arXiv 2602.04482](https://arxiv.org/abs/2602.04482)) [R].
- A field study of proactive help in an IDE found 52 % engagement at commit boundaries and 31 % mid-task ([arXiv 2601.10253](https://arxiv.org/abs/2601.10253)) [R].

A Super tap is a request from the user, so interruption cost is near zero. Precision and latency matter most.

**Latency problem.** A 2B Q4 model on a CPU-only machine (tier T1) decodes about 10–20 tokens per second and prefills about 100–300 tokens per second [A]. 60 output tokens plus a 1000-token pack takes several seconds, more than the 700 ms in Suja plan §2.6. Proposal:

1. The VCE gives ranked candidates: `ppm-mix` top k, procedures and screen-state rules, each with a calibrated probability and the expert that made it.
2. Suja shows pills from these candidates in less than 50 ms.
3. The LLM only re-ranks and labels, with output like `{"pick": [2, 0, 4]}` (about 8 tokens) and a warm system-prompt KV cache. On GPU tiers it can also write new labels.
4. Score: `P_cal(action | context) × U(kind) × preference_mean`. Show a pill only above a threshold. Zero to two pills is fine. Thompson sampling only for slot 3, to explore.
5. Log each impression: pills, probabilities, source expert, pick, and the real next action within 120 s. This gives Hit@3 even when nothing is picked.

---

## 27. Privacy and prompt injection

### 27.1 New risks

- **Blur and pixelation can be undone** (Hill et al. PoPETs 2016, Unredacter 2022) [R]. Redaction must be a solid fill or text removal.
- **App-use sequences are a profile.** 30 days of phone logs predict Big Five traits at r ≈ 0.37–0.40 (Stachl et al., PNAS 2020) [R]. So procedures, preferences and `ppm-mix` snapshots need the same protection as raw text.
- **Memory is a lasting injection channel.** MINJA plants records in agent memory through normal use with 98 % injection success. AgentPoison works with less than 0.1 % poisoned data [R]. A web page can plant a "fact" that Suja later acts on.
- **Screen text attacks agents.** Pop-ups mislead VLM agents at 86 %. Prompts that say "ignore pop-ups" do not help [R].

### 27.2 Rules

1. **Storage.** As in §22.3. Profile data stays in SQLCipher and never goes to LAN or cloud endpoints.
2. **Trust label on each pack item:**
   - `trusted`: compositor metadata, action symbols, counts, VCE scores.
   - `untrusted_screen`: a11y, OCR and VLM text, window titles, URLs, notifications, clipboard metadata.
   - `derived_untrusted`: summaries and facts made from untrusted text. The label carries through each model step.
3. **Rendering.** Untrusted text goes in one delimited block with a random per-pack marker between words (spotlighting cut attack success from more than 50 % to less than 2 % in tests, [arXiv 2403.14720](https://arxiv.org/abs/2403.14720)) [R]. Escape tag-like text. Never put untrusted text in the instruction part.
4. **Action selector.** The pill grammar allows only the closed action enum and references (`entity_id`, `segment_id`, candidate index), never free text commands. The task planner gets trusted fields and references. A separate quarantined call reads untrusted text (CaMeL and FIDES patterns, [arXiv 2503.18813](https://arxiv.org/abs/2503.18813)) [R].
5. **Memory hygiene.** A fact from `untrusted_screen` cannot become a preference, a confirmed procedure or a user fact without behaviour: the user acted on it on two or more days. Facts with imperative or instruction-like objects are put in quarantine and never go into a pack.
6. **One redaction library.** The detectors move to `crownos-redact` (Suja plan §2.10), and the VCE uses the same filter as computer use and Suja.

---

## 28. Proposed VCE milestones

The VCE parts of Suja S0, S1 and S1b, with the bugs in §21 first. Each milestone ends with tests and a commit.

| Milestone | Work | Done when |
|---|---|---|
| **V0 Fixes** | B1–B7 and B10: ids continue after restart, restore working memory, fix both `forget` bugs, `pause` resume, `remember` without values, scan titles, enforce `retention_days` | Restart test keeps old rows. `forget --app unknown` deletes nothing. Retention test prunes |
| **V1 Redaction** | Redact spans and keep the line. Name rule without `\b`. New prefixes. Entropy rule. Path rule for `.env*`, `*.pem`, `id_*`, `*.key`, `credentials*`. Tests in `context-policy/tests/` | A `.env` with real-format fake keys is stored as names only |
| **V2 Agent separation** | Skip or tag windows on `AGENT-*` and `HEADLESS-1`. Agent episodes. Read `origin` when v3 exists | A replay with agent windows leaves user segments unchanged |
| **V3 Actions** | Bind protocol v3, `Interaction` observation, action ring, `actions` table with 1 s symbols, shell hook socket and the hook scripts for bash, zsh and fish (on by default through the CrownOS shell defaults in crownos-iso), `DocKey::File` from editor titles and `/proc` | `crown-context tail` shows actions and command results for a scripted session |
| **V3b Tree reader and key names** | The agent-browser style snapshot (§22.7): names of interactive roles, `Value`, states. One shared snapshot builder with computer use. The names-only reader for the focused `.env` (§22.6). The VS Code spike (§29.2) | A `.env` fixture gives names and `empty | set` only. A GTK4, Qt and Electron app each give a snapshot in a nested crownpositor |
| **V3c Browser extension** | A CrownOS extension for Chromium-based browsers and Firefox, with a native messaging host that sends URL, incognito, page kind and focused field kinds to the VCE. Packaged with the VCE | The PR page, API-keys page and login page fixtures give the right page kind. No page text crosses the native messaging pipe |
| **V4 Prediction** | `context-predict` with `ppm-mix`, snapshot, nightly calibration, `predict_next(k)`. Replay eval | The scripted day puts the repeated step first. Update < 1 µs |
| **V5 Memories** | Semantic writer, closed predicates, entity resolution, `procedures` and `preferences` tables, nightly PrefixSpan, real `remember` | Facts and procedures appear after the scripted day |
| **V6 Retrieval and pack** | sqlite-vec bit + int8, RRF, `related_cache`, `context_pack` with trust labels, screen-state rules | `context_pack` < 30 ms at p95 with 10⁵ segments |
| **V7 Shared redaction** | Move to `crownos-redact` when it is on `main` in crownos-secrets-manager | Same test corpus passes in the VCE, computer use and Suja |

Dependencies outside this repo:
- crownos-protocols v3 (`interaction`, `origin`, `task`), then crownpositor (B8, B9, emit points in §22.2). V3 needs both.
- The agent workspace work is changing crownpositor now. Add the v3 emit points after its M1 and M2 merge, to avoid conflicts in the same files.
- `crownos-redact` in crownos-secrets-manager for V7.

---

## 29. Decisions, open questions and spikes

### 29.1 Decisions (user, 2026-11-30)

| # | Question | Decision |
|---|---|---|
| 1 | May the VCE read the focused `.env`? | Yes, for key names only (§22.6) |
| 2 | Shell hook | On by default (§22.5) |
| 3 | Browser extension | Yes (§22.5) |
| 4 | VS Code extension | No. Other apps are read through the accessibility tree, as in Vercel's agent-browser (§22.7) |

### 29.2 Spikes and open questions

1. **VS Code through the tree.** Start VS Code with accessibility on (session setting, then `editor.accessibilitySupport: "on"`). Measure what text and diagnostics the tree gives, and the CPU and memory cost. If the tree gives no editor text, editor text stays with OCR.
2. **Spikes to run in a nested crownpositor:** Zed and JetBrains AT-SPI, Chromium `DocURL` per version, ghostty and Alacritty query APIs, Slack, Discord and Gmail title formats, whether Smithay shows the paste target of a client-to-client offer.
3. **Model licences:** Ferret-UI Lite, UI-TARS-2 and grounders built on Qwen2.5-VL-3B (Qwen Research licence) before any of them is chosen.
4. **sqlite-vec:** benchmark bit + int8 rescore on the target hardware.

---

## 30. Implementation status (2026-11-30)

Branch `signals-research` of this repo. Each milestone is one or more commits.

| Milestone | State | Notes |
|---|---|---|
| V0 Fixes | Done | B1–B7. B10 was wrong: retention already worked (99bc3c6). B8 and B9 are fixed in crownpositor branch `context-v3` |
| V1 Redaction | Done | Lines keep their words without the value; names only in key files; private key blocks go whole |
| V2 Agent separation | Done | Windows on `AGENT-*` and `HEADLESS-1` give no segment, text or action; window events stay in the log |
| V3 Actions | Done | Action ring, `actions` table, shell hook (fish on by default), `DocKey::File`, protocol v3 interactions with origin, agent tasks |
| V3b Tree reader and key names | Partly | Control and field lines, names-only key file reader. Not done: one snapshot builder shared with computer use (that repo is on the agent workspace branch now), the VS Code spike |
| V3c Browser extension | Done | Extension, native host, page kinds. Not done: a Firefox smoke test, store publishing |
| V4 Prediction | Done | `context-predict` (ppm-mix, PrefixSpan with closure), `predict_next`, snapshot and restore, nightly consolidation |
| V5 Memories | Partly | Entities, facts, preferences, notes, procedures. Not done: GLiNER2 or small-model extraction, fuzzy entity matching |
| V6 Retrieval and pack | Done | `context_pack` with trust labels and a token budget, embedding of closed segments, related memories by RRF. Vectors are searched in Rust (`context-vectors`), not with sqlite-vec |
| V7 Shared redaction | Done | `crownos-redact` and the vault matcher before storage |

**Open: model files.** `models/registry.ron` still has placeholder paths and empty sha256 values until the model bake-off (08 Phase 0), and no package step fetches the models. Until that is done, OCR, captions and segment embeddings do not run on a real install: the engine uses accessibility text, key file names and keyword retrieval. crownos-computer-use waits for the same pp-ocrv6 files for its own OCR.

Merge order (each library on `main` before what uses it):
1. crownos-protocols `context-v3`, after the agent workspace branch merges, rebased on it.
2. crownpositor `context-v3`.
3. crownos-secrets-manager `redact`.
4. This repo, `signals-research`.

Deviations from the design in this file:
- **Vector search.** §25.2 proposed sqlite-vec. A Hamming scan over 256-bit codes in memory, with int8 rescoring from the store, is fast enough at 10⁵ segments and needs no C extension in the SQLCipher build.
- **The vault matcher when locked.** §27.1 rule 6 and Suja plan §2.10 say fail closed. That rule is for what goes to agents. Before storage, the engine uses the vault when it is unlocked and the detectors always, so it keeps observing while the vault is locked.
- **ppm-mix.** The context-predict crate documents the changes to §24.3: no inherited mass in Space-Saving slots, an escape prior for long contexts, sampled calibration.
