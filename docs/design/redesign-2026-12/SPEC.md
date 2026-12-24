# Hennery UI redesign, December 2026

Source designs:

- Canvas "Hennery: Settings, consent, Work": https://claude.ai/artifact/36CtVBkKJHNz16L8Zjx2eQ
- Design system "Hennery": https://claude.ai/artifact/3rGVJeBVwNm6inPjiMwt9F

Both are private claude.ai artifacts of Artur's account. The same files are in this folder:

- `boards/*.dc.html` - every screen as static HTML. Classes come from `boards/app.css`, `boards/hats.css` and `design-system/components/bundle.css`. Read them as a picture of the result, not as code to copy.
- `boards/canvas.json` - page and board titles, board sizes.
- `shots/*.jpg` - a screenshot of each board. The consent boards (`Main`, `ConsentDark`, `ConsentPhone`) are templates of the canvas runtime, so they have no local screenshot. Read their HTML.
- `design-system/` - README with principles, `tokens.json`, `components/*/README.md` and previews, `components/bundle.css`.

The design was made against release 0.17.0 (`web/`: React 19, Vite, Tailwind 4, tokens `--hn-*`, `--st-*`). It keeps the existing tokens and adds a few. It is not a new visual language.

## 1. Global shell (every page)

- **Chrome and page.** The app ground is a new token `--hn-chrome` (light `#eef0f5`, dark `#101113`). The rail sits on it. The content is one raised page: `--hn-bg`, radius `radius-xl`, `shadow-low`, 8 px margin on top, right and bottom. See `.ui-shell`, `.ui-page` in `bundle.css`.
- **Depth.** New shadow tokens: `shadow-low` (page, selected rail item, usage tiles), `shadow-card` (groups, ticket cards, session boxes - replaces their border), `shadow-dialog`. Dark mode adds a light inner top edge. Four levels only: chrome, page, group, floating. Primary button has a soft glow; secondary a small drop shadow.
- **Rail head.** The H mark (28 px, the favicon) and a visible search field "Jump to... ⌘K" side by side. The field opens the command palette. The word "hennery" is gone from the app chrome. Collapsed rail: mark, then a search icon.
- **One hat switch.** In the rail under the head: "All", then one letter per hat in its colour, the current hat with its full name, orange count of what waits in each hat. It is the only hat filter in the app; remove the duplicate hat chips above lists. From an open session it navigates to the list of the chosen hat. In Settings it is replaced by "Back". Collapsed rail: one button that opens a menu (`SessionsHatMenu`). Phone: under the page header.
- **Navigation items.** Needs you, Work, Sessions, New session, Settings. Selected item is a white raised tile on the chrome (`nav-item on raised`). Below: Recent and Pinned sessions with hat letter only when hats mix, and the ⌥1-5 hints.
- **Rail bottom.** Usage tiles (section 8), "2 of 3 hosts online", collapse button.
- **Where you are.** Lists and Settings pages have no title bar: the selected rail or menu item names the page. A breadcrumb (`crumb`, above the title) appears only one level below a list: open session (`Sessions / Acme / platform`), project rules (`Work / Project rules`), one item opened from a Settings page (MCP server, skill, hat name and folders). When the rail is collapsed the page name returns in the page header.
- **Dialogs.** `dlg`: title is the question, body says what stops and what stays, footer with Cancel then the action at the right edge, the action repeats the verb. Long forms put one sentence in the footer that says what the button will do. Background is dimmed and does not show through.
- **Phone.** Bottom tab bar (Needs you, Sessions, New, Work, More). `kbd` hints are hidden on touch.

## 2. Sign in and setup

Boards: `SignIn`, `SignInWait`, `SignInPhone`, `CollectorDown`, `Setup`, `SetupPasskey`, `SetupLink`, `NotFound`.
One centred card with the H mark on the chrome colour, theme switch at the bottom. `SignInWait`: lockout callout, passkey stays enabled. `NotFound`: inside the app shell, shows the bad path, "All sessions" and "Jump to...".

## 3. Needs you

Boards: `NeedsYou`, `NeedsYouEmpty`, `NeedsYouPhone`, `NeedsYouDark`.
Cards grouped "Waiting for your answer" and "Worth a look". Permission cards answer inline (Allow once / Always allow / Deny with digit hints 1-3, already supported by `AttentionPreview.tsx` and the 1-9 keys). Empty state says what runs and that a notification comes.

## 4. Session list

Boards: `Sessions`, `SessionsHat`, `SessionsPhone`, `SessionsFilters`, `SessionsSelect`, `SessionsFirst`, `SessionsCollapsed`, `SessionsHatMenu`, `SessionsDark`, `Palette`, `Shortcuts`.

- Tabs with counts (All, Needs you, Running, Background, Parked, Failed), search, sort, Filters popover (host, state, group by, only unread, hide closed). Counts must come from the server.
- "Needs you" box on top with the question itself in the row, orange edge.
- Then per hat (only in "All"), per project box `s-box`: project header in the hat's wash with path and count, rows `srow` with state icon, title + branch, what it does now, host, agent + model, last change. Unread rows have bold titles.
- Select mode: checkboxes and a floating bar "2 selected, Close sessions, Clear".
- First start: checklist "Two more steps to your first session" (set up done, connect a computer, start a session).
- Command palette and keyboard shortcuts dialogs.

## 5. One session

Boards: `SessionOpen`, `SessionDetails`, `SessionOpenPhone`, `SessionAsk`, `SessionForm`, `SessionAskPhone`, `SessionParked`, `SessionOffline`, `SessionFailed`, `SessionAskDark`, and deleted: `GoneToast`, `GoneLeft`, `GoneLink`, `GonePhone`.

- Header: breadcrumb, title, state badge, branch, host, agent. Right: Details (side panel with plan, context and cost, family, files, about) and the menu.
- Permission request and question forms sit in the transcript with the hat's accent.
- Parked: bar above the composer "Parked to free memory... Resume without a message", composer button "Resume and send".
- Host offline: badge "Not connected", yellow bar "studio is offline since 17:20", queued messages with Edit and remove, button "Add to queue".
- Failed to start: full-page explanation with numbered fix steps and "Start again" / "Use Claude instead".
- **Deleted session (today `Session.tsx` around line 486 shows "This session was deleted" + raw id for own deletes, remote deletes and any 404, and drops the unsent draft):**
  - Own delete with nothing left: go back to the list and show a toast "<title> was deleted." (`GoneToast`).
  - Something is left (agent transcript still on a host, kept branch or worktree, an unsent draft): full page "<title> was deleted" with a "What is left" list; the draft has Copy (`GoneLeft`). Keep the draft.
  - Unknown id or 404: separate page "No session at this address", "It was deleted, or the link is not complete", the id, "All sessions" and "Find a session" (`GoneLink`).

### 5.1 Conversation history (long sessions and long turns)

**Not in the redesign release.** This is a new feature with its own branch and release, together with the "Conversation history" group on the hat page (section 9) and points 10-12 of section 11. The redesign ships with the current history behaviour.

Boards: `History`, `HistoryOlder`, `HistoryLimit`, `HistoryLimitDark`, `HistoryPhone`, `HistoryStates`; setting: `SettingsHatHistory`, `SettingsHat`.

Today a session opens with its last 20 whole turns (up to 32 MiB), and a turn stops at 2,000 items: the start stays and the newest part, with the final answer, is lost. Replace both.

- An entry is one transcript item: a message, a tool call or a question. Items folded into "Ran 48 commands" count one by one.
- Open a session with its newest 100 entries, also when they are the middle of one long turn.
- Load the next 100 older entries on scroll, before the reader reaches the top. Keep the reader's place: the content on screen must not move. Show the skeleton only while a page is loading.
- "Load older entries" stays at the top as a real button, for the keyboard and screen readers. Failure: "Could not load older entries." with "Try again", and no automatic retry loop.
- When the message that started the turn is out of view, show it in the strip under the header, with the start time and the duration. A click goes to that message and loads what is between.
- When the reader is not at the end, new entries do not move the view. "Latest, 14 new entries" goes to the end.
- Limit of the hat, off by default. When it is on, automatic loading stops at that many newest entries of the turn and the card "Limit reached" shows in their place. "Load them anyway" lifts the limit for this turn in this view only. "Change the limit" opens the hat page. The limit never stops the agent, never deletes entries, and never hides the newest entries, the final answer or a question that waits.
- With the limit on and a running turn, new entries push the oldest ones out behind the card, but never entries that are on the reader's screen.
- `CutNote` with its link to raw JSON goes away for this case. Keep a clear message only for one item that is too large to show.

## 6. New session (from scratch, New like this, worktree)

Boards: `NewSession`, `NewWorktree`, `NewLike`, `NewPick`, `NewFail`, `NewWorktreeDark`, `NewPhone`.

- Order: message first (attachments), Project (folder picker with recent and other repositories on the host, `NewPick`) + Host, hat line "Acme - the hat comes from the folder", **Where it works**, Agent (segmented Claude/Codex, model, mode, effort, Change, usage ring of that account). Footer sentence says exactly what will happen, e.g. "Claude starts in a new worktree of platform on dev-box, from the latest main."
- **Where it works** is a choice card (`picks`):
  - In the folder - "Same files as you and other sessions there. On <branch> now." with a warning "1 session is working here" when true.
  - In a new worktree - "A separate copy on a new branch. Nothing it does touches your folder." When chosen, it opens under it:
    - Start from: Latest from origin (`main`), Where the folder is now (`<current branch>`), Another branch or commit.
    - A flow drawing `main 4f2c9d1 -> New branch, named by Hennery, in its own folder` (vertical on narrow widths).
    - Note: "Uncommitted changes stay in the folder. The agent will not see them." (only when the folder is dirty).
    - "Get the copy ready" (files to copy, command to run, 90 s limit, confirm-it-is-you), collapsed to a one-line summary with Change once saved for the project.
- **New like this** (`NewLike`, today `SessionMenu.tsx`, `useNewLikeThis.ts`, `POST /api/sessions/:id/new-like-this`): same dialog titled "New like this", a summary card "Same setup as <session>. The conversation is not copied." with project, host, agent, permissions and "Change setup"; the message field is optional ("You can also write this later"); Start from adds "Where that session is now" and "Where that session started" (use the recorded `base_commit`).
- **Prep failed** (`NewFail`): callout "The worktree is ready, but npm ci failed. The agent did not start. Your message is still here." with Run it again, Start without it, Remove the worktree; footer "The worktree is kept until you start or remove it".

## 7. Work

Boards: `Work`, `WorkAll`, `WorkRunning`, `WorkPhone`, `TicketHere`, `TicketDone`, `WorkEmpty`, `TicketPhone`, `WorkNew`, `WorkRules`, `RuleNew`, `WorkDark`.

- List + detail panel. List: tabs Active / Changed / Archive, quick add field, search, source filter chips (All, GitHub, Jira, Feed, Added here) with counts, groups (Needs you, In progress, Waiting, Queued, Finished).
- **Ticket card** (`tk`): first line is always the source (icon, Jira BILL-231, GitHub acme/platform#854, Feed host, "Added here") with "+1" when more sources are linked, then time; title with state icon; the next thing the operator must do (only when needed); hat dot (in "All"), project, priority, labels. Selected card has the accent edge.
- Detail: source strip on top in the hat's wash (all linked sources, "Ticket came from here", "Linked later", their status, Add source), state, id, title, meta; decision box with answer; tabs Overview / Activity / Scope and permissions; steps, done-when with evidence, next round, sub-tickets. Finished: results and "Accept and archive" / "Send back with a note".
- New ticket dialog, project rules page (`WorkRules`: how agents work, quick requests, sources with toggles, labels and milestones), new source dialog with first check preview.

## 8. Usage tiles and Usage page

Boards: `UsageOpen`, `UsageStates`, `UsageStatesDark`, `Usage`, `UsagePhone`, `UsageDark`.

- Rail: one small tile per **account** (not per hat), grouped by agent: ring (no centre dot) for the nearest limit, the number always written, hat letters of the hats that sign in with that account. Colours `use-1..4`: below 50 % green, from 50 % yellow, from 75 % orange, from 90 % red. Dashed ring = no data; faded ring + age in the tooltip = older than 1 h; a frame marks the account of the current hat. Hover/tap opens a popover with every limit and reset time.
- Settings > Usage: one card per account with all limits, alert when close, hats on that account; table "Which account each hat uses" per host.

## 9. Settings

Boards: `SettingsHat`, `SettingsHatHistory`, `SettingsHatDark`, `SettingsPhone`, `SettingsHatPhone`, `SettingsAccount`, `SettingsBrowser`, `SettingsLimits`, `SettingsApps`, `SettingsWorktrees`, `SettingsCollector`, `SettingsHosts`, `HostPair`, `HostRevoke`, `HostsPhone`, `SettingsMcp`, `McpOpen`, `McpPhone`, `SettingsSkills`, `SkillOpen`, `SettingsHooks`, `HatEdit`, `HatNew`, `HatPurge`, `StepUp`, and agents: `AgentAll`, `AgentHat`, `AgentCompare`, `AgentPhone`, `AgentCodex`, `AgentLocked`, `AgentHatDark`.

- One Settings area with a left menu: **You** (Account, This browser), **Agents** (Claude, Codex, Usage), **Hats** (one page per hat, New hat), **Connections** (Hosts, MCP servers, Skills and hooks, Connected apps), **System** (Session limits, Worktrees, Collector). Today's separate routes `/defaults`, `/hosts`, `/mcp`, `/skills`, `/hats` move under it; `/more` is the phone menu (list of the same items with one-line status).
- Every page: title, one sentence what it sets, groups (`ui-group`) of rows with a hint under each label.
- Hat page: working with other sessions, agents in this hat (link to the agent page), conversation history (`Limit entries per turn` off by default; on: 1,000 / 2,000 / 5,000 / Custom, see 5.1), notifications with a preview; "Name, colour and folders" sub-page with folder rules and "Try a folder".
- Agent page (Claude, Codex): tabs All hats / each hat / Compare; a chain Host > All hats > Each hat > Session showing what wins; "Set here" chips on own values; warnings for risky modes; "What a new session gets" table per host; "What hosts use on their own" table; locked variant when values for all hats cannot be set yet.
- Session limits: live sessions at once as presets 32 / 64 / 128 / custom; child-session limits.
- Hosts: table with version, default hat, sessions; pairing dialog with the one-time command; revoke dialog. MCP servers: over the network / on a host, sign-in state; one server page. Skills and hooks: tabs; hooks behind the existing feature flag.
- "Confirm it is you" step-up dialog before sensitive changes.

### 9.1 Agents on hosts (24 December 2026)

Boards: `GrokOff`, `GrokSetup`, `GrokSetupDark`, `GrokFail`, `GrokPhone`, `CodexOff`; the menu, the agent pages, `SettingsHosts`, `HostsPhone` and `SettingsPhone` changed with them.

Goal: the owner turns an agent on for a host in the web interface, and the host then downloads the version pinned in its own Hennery release. Grok gets the same pages and places as Claude and Codex.

- **Menu:** Grok sits after Codex, always. "Off" beside it while it is on for no host.
- **Agent page:** a new last tab, Hosts. An agent that is ready on no host shows only the Hosts section and what happens next, without tabs or settings.
- **Host row:** name, one line of state, a status, a switch. States: off, downloading (progress), sign in, ready, download failed (Try again), host offline, Hennery on the host too old. Offline and too old: the switch is disabled and the line says why.
- **Defaults:** Claude and Codex are on, Grok is off. An upgrade changes nothing for existing hosts. A Grok set with `--use-cli grok=<path>` stays on and keeps its own program; the row says so. A host started with explicit `--agent` commands has a fixed list: switches disabled, with that reason.
- **Turning on:** no host restart and no effect on running sessions. A failed download or a wrong checksum leaves the host as it was.
- **Turning off:** no new sessions, and no resume of parked ones, until it is on again. Running sessions go on. History and the sign-in stay. A dialog confirms it when sessions use the agent on that host.
- **What the collector sends:** the agent's name, on or off. Never a path, version, URL, checksum or command. The host accepts only agents in its own compiled manifest and takes everything else from there.
- **Sign-in:** always in a terminal on the host, with the agent's own sign-in. New command `hennery host login <agent>` starts it with the program and environment the host really uses, since that program is not on the user's PATH. Hennery never reads, sends or stores a password, token or code. "Check again" asks the host whether the agent is signed in; only yes, no or unknown leaves the host. Where an agent cannot tell, say "Sign-in not checked" and do not block it.
- **Everywhere else:** Grok beside Claude and Codex on hat pages, in New session (only on hosts where it is on), "Use X instead", Jump to, `loginSteps` and doctor.
- **Not known yet:** MCP servers for Grok outside the default hat, plan usage, skills. Where Grok cannot do it, the interface says so.

## 10. App access (OAuth consent)

Boards: `Main` (desktop), `ConsentDark`, `ConsentPhone` - canvas templates with sample data. Two columns: left the request, "What you are allowing" summary, warnings and Deny / Allow access; right "What Claude can do" (checkbox rows with High impact tag and live sessions at once), "Where" (hats, hosts, folder, include existing sessions), "For how long" (presets plus "Never", marked as risky). Phone: one column, summary and buttons last.

## 11. Backend and API work the design needs

1. Worktree preview (`crates/hennery-host/src/workspace.rs`): return the default branch name for `remote-default`, the current branch, and whether the folder has uncommitted changes. Today the UI only gets a 40-char hash and `branch` of HEAD.
2. Branch name: today always `hennery/<id>`. The design says "New branch, named by Hennery" - keep it, but return the name so the UI can show it after start.
3. Prep step: keep its output and exit code for the "failed" state; allow "Run it again", "Start without it" and "Remove the worktree" on the kept worktree (today a failed prep leaves the worktree and discards output).
4. New like this: accept an optional first prompt; return the source session's `base_commit` for "Where that session started".
5. Deleted session: distinguish "deleted, with leftovers" from "unknown id" in the API, list leftovers (transcript on host, kept branch/worktree); keep the unsent draft client-side.
6. Session list tab counts and Needs you counts per hat from the server.
7. Work: ticket `source` is already in the list; add linked-sources count (or the list), and a cross-hat ticket list for "All hats".
8. Usage per account: adapters already have `quota/status` and `auth/status`; needs the host flag `unstable_quota`, storage on the collector and an endpoint that returns accounts, limits, reset times, report time and hats per account.
9. Hosts API: agent versions and sign-in state per host (for "Codex is not signed in on studio" and the usage table).
10. History by entries: page the transcript by entries with an opaque cursor that can point inside a turn, not by whole turns (`crates/hennery-sessions/src/view.rs`). Remove the fold's stop at `GROUP_MAX_ITEMS` (`crates/hennery-view/src/cap.rs`, `fold.rs`): keep a bounded window of the newest entries in memory and read older ones from stored events. Page size also has a byte cap. Entry ids stay stable, a late change to an older entry is not lost, and waiting questions are always returned. A page must not need a replay of the full turn on every request.
11. History limit per hat: stored on the hat, returned with the session view, changed through the hat API. Validate the custom value on the server.
12. External clients: `session_read` over MCP must reach the end of a turn of any length, with the same cursor.

## 12. Out of scope

- The transcript itself (tool calls, diffs, terminal output) keeps today's rendering, only spacing and the new surfaces apply.
- No new product features beyond what the boards show.
