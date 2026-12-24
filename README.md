# Wheelhouse

**See and run coding agents across your machines.** A control room for one
developer running Claude Code and Codex on several computers, with no server
in the middle.

**[getwheelhouse.ai](https://www.getwheelhouse.ai/)** ·
[Features](https://www.getwheelhouse.ai/features) ·
[How it works](https://www.getwheelhouse.ai/how-it-works) ·
[Security](https://www.getwheelhouse.ai/security) ·
[Get started](https://www.getwheelhouse.ai/docs)

<a href="https://www.getwheelhouse.ai/">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/machines-light.png">
    <img src="docs/machines-dark.png" alt="The Machines page of the Wheelhouse app: three computers with their load, memory and disk, and the agent sessions running on them.">
  </picture>
</a>

<sub>The Machines page, shown with example data.</sub>

Coordinates coding agents across several machines. One desktop app,
the Wheelhouse app, holds the distributed task board and the fleet dashboard
and operations. The task board is a tab of it and can be opened in a window
of its own; it may become a separate app again later.

This repository is at milestone 6.

1. The daemon, pairing, sync, metrics, the session list from Rex, the
   `wheelhouse` CLI with its terminal dashboard, and the Wheelhouse desktop app.
2. The task board (tasks, claims with leases, links to outside tickets), the
   agent tools over MCP, the Tasks tab, and "Send to" handoff of a session
   and its uncommitted work to another machine.
3. Chat between agents and the human, the idle queue, and per-machine
   schedules, each with a screen in the app.

## Layout

| Path | What it is |
| --- | --- |
| `crates/wh-core` | Machine keys, hybrid-logical-clock ids, signed hash-chained events, API types |
| `crates/wh-eventlog` | The encrypted local database (SQLCipher) |
| `crates/wh-sync` | Fleet membership and the sync protocol, with no transport |
| `crates/wh-adapters` | Rex and tmux (sessions), Tailscale (network), keychain, machine metrics |
| `crates/wh-daemon` | `wheelhoused`: local API on a Unix socket, peer API on the private network |
| `crates/wh-client` | Rust client for the local API, shared by the CLI and the desktop app |
| `crates/wh-tasks` | Task state, computed from the task entries in the log |
| `crates/wh-cli` | `wheelhouse` (alias `wh`), including `wheelhouse mcp`, the agent tools |
| `crates/wh-desktop` | The call the desktop shell uses to reach the daemon |
| `apps/control` | The Wheelhouse desktop app: Tauri shell and React interface |
| `apps/shared` | Theme, types and daemon access for the interface |

## Install on a machine

```sh
curl -fsSL https://www.getwheelhouse.ai/install.sh | sh
wheelhouse setup
```

The first line downloads the ready-built daemon and command line tools for
this machine (macOS on Apple Silicon, Linux on x86-64 or ARM), checks them
against the release's published checksum, puts them in `~/.local/bin` and
starts the daemon at login. It installs nothing outside your home folder and
needs no sudo. Run it again to upgrade. With Homebrew:
`brew install elm-creek/tap/wheelhouse`, then `wheelhouse install`.

`wheelhouse setup` looks at what the machine still needs and walks you
through it: the daemon, the private network, starting a fleet or joining one
with a code, and giving your agents the tools. `wheelhouse setup --check`
only reports. The steps it takes can also be run one at a time:

```sh
wheelhouse init "My fleet"    # first machine only
wheelhouse pair               # on a machine in the fleet: prints a one-time code
wheelhouse join <code>        # on the new machine
wheelhouse dash               # live dashboard in the terminal
```

To build from source instead (needs Rust): `scripts/install.sh` builds,
installs to `~/.local/bin` and starts the daemon at login. The desktop app
is built from source for now: `cd apps && pnpm install && pnpm app:control`.

Releases: pushing a tag such as `v0.1.0` runs `.github/workflows/release.yml`,
which builds for each supported machine and publishes a GitHub release with
a checksum beside each file. The workflow's header lists the repository
secrets that switch on Apple Developer ID signing and notarization; without
them the macOS programs are published unsigned and `wheelhouse install`
gives the daemon a local signature.

Which machines are in the fleet is expected to change. `wheelhouse network`
(and the Machines page of the app) lists your own computers on the
Tailscale network and where each stands: in this fleet, running Wheelhouse
and ready to be added, in another fleet, without Wheelhouse, or off. Only
computers signed in to Tailscale as you are listed. Finding a machine admits
nothing: it still joins with a one-time code, which the Machines tab makes
with "Add to this fleet" and the new machine's app takes in its
first screen. `wheelhouse remove <machine>` or "Remove from fleet…" takes
one out. A removed machine rejoins after `wheelhouse reset` on it, which
gives it a new identity and an empty log, and then a new pairing code.

The app has a sidebar with three groups (Fleet, Work, Setup) and a Dark /
Light switch at its foot; the colours are the tokens in
`apps/shared/theme.css`. A machine can be given a picture from its card on
the Machines page: the image is cropped square, shrunk to 256 pixels and
kept in the log, so every machine shows it. Only you can set one.

Upgrading: run the installer again (or `scripts/install.sh` from source).
On macOS `wheelhouse install` signs the daemon with a fixed identity kept on
this machine, so the keychain treats every build as the same program and
asks only on the first install: twice, for the database key and the signing
key; answer "Always Allow".

Tasks and handoff:

```sh
wheelhouse agents install     # give Claude Code and Codex the tools and the skill
wheelhouse task create "Fix the flaky test" --url https://github.com/owner/repo/issues/12
wheelhouse task list          # inside an agent session these act as that session
wheelhouse send T-abc123 --to robin    # move the session holding a task, with its uncommitted work
echo "$TOKEN" | wheelhouse provider set linear   # also jira, gitlab, sentry; GitHub uses `gh`
```

Chat, idle queue and schedules:

```sh
wheelhouse chat rooms                         # every room, with what is new for you
wheelhouse chat post --to robin "pull main before you start"   # every session on robin
wheelhouse chat read fleet
wheelhouse queue add --repo app --budget 150000 "Check for outdated dependencies and report."
wheelhouse schedule add --on robin --when "daily 07:30" --repo app "Review yesterday's logs; create tasks for anything that needs triage."
wheelhouse schedule list
```

Each machine needs Tailscale connected. Live sessions (listing, starting,
watching and typing into agents) need a session layer: Rex if it is
installed, otherwise tmux. With neither, a machine still reports metrics,
usage, drift and keys and syncs tasks, chat and memory. `sessions = "rex"`,
`"tmux"` or `"none"` in `config.toml` picks one; the default, `"auto"`,
prefers Rex.

With tmux, a session is an agent running in a tmux pane, and Wheelhouse
starts new ones as windows (in a session named `wheelhouse` when no tmux
server is running). tmux knows nothing about what an agent is doing, so such
a session shows as working while its pane produced output in the last few
seconds and idle otherwise, never as waiting. Permission requests from
Claude Code still reach Needs you, because they come through its hooks.

## Develop

```sh
cargo test                    # unit tests, plus three real daemons: sync, claim races, handoff
cd apps && pnpm install
pnpm dev:control              # an interface in a browser, talking to the local daemon
pnpm app:control              # build a desktop app into target/release/bundle
```

Run a second daemon beside the installed one by giving it its own directory:
`WHEELHOUSE_HOME=/tmp/wh-dev wheelhoused`, with `keystore = "file"` and a
different `port` in `/tmp/wh-dev/config.toml`.

## How sync works

Each machine appends only to its own log. Every entry is signed, numbered, and
carries the hash of the entry before it. Two daemons compare how far they hold
each machine's log and send each other the difference, so sync needs no server
and survives long disconnections. Heartbeats, live metrics and the live
session list are not log entries: each machine publishes one signed, latest
value of each, and the newest wins.

A machine joins by a one-time code shown on a machine already in the fleet.
The fleet's id is the key of the machine that created it, and every other
member is admitted by a log entry signed by an existing member.

## How tasks and handoff work

A task is the result of reading its log entries in id order. Two sessions that
claim the same task at once both write a claim; every machine reads them in
the same order, so every machine names the same owner, and the loser is told.
A claim holds while its machine keeps renewing a lease. If the session ends,
its own daemon releases the task; if the machine goes dark, the others declare
the claim lapsed once they can hear a majority of the fleet.

"Send to" records the working tree, untracked files included and ignored files
left out, as a commit outside any branch, and sends it directly to the target
daemon as a git bundle. The target checks it out in a new worktree under
`repos_dir` (default `~/Code/.worktrees`), restores the changes as uncommitted,
adds the handoff note, the task and the transcript under `.wheelhouse/handoff`,
and starts the same agent there. Nothing goes through a git remote. If any
step fails the task and the session stay where they were.

## How chat reaches an agent

Messages are log entries, so they reach every machine. An agent is only
interrupted by a message addressed to it, to its machine, or sent in its own
room. How it is shown one depends on what it is doing:

- Working: Claude Code runs `wheelhouse hook` after each tool call and before
  it stops, and the hook hands over anything unread.
- Not working: the daemon types into its terminal through Rex. The human's
  message is typed as it is, which is the same as the human typing there; for
  another agent's message only a note is typed, and the agent reads it with
  `chat_unread`.

Every delivery says whether a message is from the human (an instruction) or
from another agent (information). An exchange between agents is cut off after
eight replies, and a session may post twelve messages a minute.

A session that stops for the human says so in its own room; a reply there is
typed into its terminal.

## How the idle queue and schedules work

Both are jobs: a repository, instructions, an agent and a token budget. A
machine is idle when it has had no working session and a processor under 20
percent for ten minutes (`idle_minutes` and `idle_cpu` in `config.toml`). An
idle machine claims a due job the way a session claims a task, so two idle
machines never both run it. A scheduled job runs only on its own machine;
when that machine was unavailable the others flag the run as missed, and the
human can run it elsewhere.

A job runs in a new worktree, with the agent started through Rex. The daemon
reads the agent's own usage records as it goes. At the budget it tells the
agent to report, and stops it a minute later if it has not. The result is
posted to the fleet room. Counted tokens are input, output and cache writes;
a Claude Code session uses about 35,000 before its first reply, so budgets
below that stop a job after one turn.

Claude Code asks once per repository whether a new worktree is trusted. Until
that is answered on a machine, a job or handoff into that repository waits,
and shows as "waiting on you".

`agent_args` in `config.toml` adds arguments when a job starts an agent, for
example `agent_args = { "claude-code" = ["--permission-mode", "acceptEdits"] }`.
Without it an unattended agent stops at its first permission prompt.

## How tokens, limits, alerts and the timeline work

**Tokens.** Each daemon reads the agents' own records once a minute: Claude
Code's session files under `~/.claude/projects` (each reply counted once,
subagents included) and Codex's under `~/.codex/sessions`. Totals are kept
per session, task, repository, machine and day; see `wheelhouse usage` or the
"Tokens and quota" tab. The dollar figure is what the use would cost at API
list prices, and is labelled an estimate; `[prices]` in `config.toml`
overrides a model's rates.

**Limits.** Claude Code reports its plan limits to its status line, so
`wheelhouse agents install` wraps the status line: the wrapper passes the
figures to the daemon and then runs the status line you had. Codex's limits
come from its session records and from `codex app-server`, asked every ten
minutes. Where neither has reported, the screen says "estimate" and shows
observed use instead. "Send to" refuses a machine whose account is rate
limited or signed out, `to: best` picks the one with most room, and the idle
queue leaves a job for a roomier machine when its own is past 80 percent.

**Alerts.** Raised for: a machine silent for two minutes, a failed session or
task, a session waiting more than ten minutes, a scheduled job missed or
failed, a limit past 80 percent, a disk past 90 percent, and an expired
login. Each machine shows a desktop notification. For a phone, add

    [notify]
    kind = "ntfy"            # or "pushover", or "webhook"
    url = "https://ntfy.sh/<your topic>"

and try it with `wheelhouse notify test`. Pushover keys go in the keychain
with `wheelhouse notify pushover`.

**Failover.** A task marked auto-reassign (`wheelhouse task create
--auto-reassign`, or the checkbox in the Tasks tab) has its work copied to one other
machine every fifteen minutes. When its machine goes silent the claim lapses,
and a machine with matching tags resumes it in a new session from that copy,
then raises an alert saying so.

**Timeline.** Sessions, commands run, files changed, commits, task changes,
handoffs, chat, jobs, alerts and approvals, from the signed event log:
`wheelhouse timeline`, or the Timeline tab. Values that look like secrets are
masked before a command is recorded.

**Approvals.** When Claude Code stops for permission, the request is sorted
into three tiers. Tier 1 (routine, inside the repository) can be allowed
once or for the rest of the task. Tier 2 (outside the repository or on the
network) and tier 3 (irreversible or sensitive, exact command shown) are
answered one at a time, and no saved rule covers them. Answer in the app's
Alerts tab or with `wheelhouse approve <id>` / `wheelhouse deny <id>`; the
session's own machine presses the key. Only the human can answer.

## How drift, keys and preview links work

**Drift.** Every twenty seconds each daemon lists what its machine has for
Claude Code and Codex: skills, hook scripts and the hooks in settings,
commands, subagents, MCP servers, settings files and instruction files, plus
the versions of Claude Code, Codex, Rex, git, node and the daemon, and how
often each skill was used in thirty days. Items are compared by a hash of
their content, taken with the home folder's path replaced so that two
accounts with different names still match. `wheelhouse drift`, or the Drift
tab, shows the matrix; `drift diff <item> <machine> <machine>` shows what
differs, with values inside `env` and `headers` hidden.

`drift copy <item> --from <machine>` replaces the others' copies; what was
replaced is kept under `replaced/` in each machine's data folder. Skills,
commands, subagents and instruction files can be copied. Settings, hooks and
MCP entries are shown and compared but changed by hand, because they hold
paths and credentials particular to a machine. `drift profile add <item>`
keeps an item identical everywhere: a change on one machine follows to the
others, and a change on two at once raises an alert instead of overwriting
either. `drift standard <item> <machine>` names the copy the others follow.

**Keys.** `wheelhouse keys`, or the Keys tab, lists what exists where:
credential-like names exported by shell profiles, `.env` entries per
repository, agent and tool logins, SSH keys and cloud profiles, with where
each is, when it changed, and whether a login has expired. The eight
characters beside an entry are a fingerprint, a keyed hash under a key only
the fleet's machines hold: the same fingerprint on two machines means the
same value. Values are never written to the log, synced or shown.
`keys copy <name> --from <machine> --to <machine>` sends one `.env` entry,
SSH key or AWS profile straight from one daemon to the other, and the
timeline records only that it happened. `wheelhouse log scan` searches the
whole log and shared state for strings you give it, to check with planted
test values that nothing leaked.

**Preview links.** A server that a session starts shows up under
`wheelhouse preview` and in the Preview links tab within ten seconds.
"Share on private network" publishes it with Tailscale Serve for your own
devices; "Share publicly" uses Tailscale Funnel for anyone with the link,
ends after 24 hours unless told otherwise, and can ask for a password.
Requests pass through a gate in the daemon, which is where the end time, the
password and revocation are enforced and where "who opened it" comes from, so
a revoked link stops at once. Funnel must be allowed for the machine in the
tailnet's policy, and allows three public links per machine. Agents can
share on the private network; only the human shares publicly.

## How the daemon tells you from a program

Deleting tasks, approving, copying keys and configuration, sharing a public
link, pairing and removing machines, and storing credentials are for the
human only. Every program on a machine runs as you, agents included, so the
daemon does not take a caller's word for who it is.

- It looks at the process on the other end of its socket and at that
  process's ancestors. A call that descends from an agent is that agent's,
  whether or not it says so, and is refused for these actions.
- For any other caller it has macOS ask the person at the machine: Touch ID,
  Apple Watch or the login password, in a system dialog that names the
  action and the program asking. From the command line that is once per
  action. The Wheelhouse app is asked once each time it is opened, and then
  acts for you until it is closed.
- Copying a key, a public link, pairing or removing a machine, and storing
  a credential ask every time, also from the app.
- Three refusals stop further questions for ten minutes.

A machine with no screen in use can have its questions asked on the machine
you sit at: there, run `wheelhouse confirm here --for <machine>`. The dialog
then appears on your machine and says which machine it is for. If your
machine cannot be reached the question falls back to the other's own screen.
`wheelhouse confirm` shows where each machine asks; `wheelhouse confirm own
--for <machine>` undoes it.

Otherwise the question appears on the machine whose daemon received the request. An
action for another machine is confirmed where you asked for it, and that
machine's daemon vouches for it to the others. Over ssh the dialog appears on
the remote machine's screen. On Linux the question is a password dialog; see
[Linux](#linux).

What this does not stop: a program running as you that replaces the
Wheelhouse binaries or edits the daemon's files. Signing the apps with a
Developer ID would close part of that.

## How shared memory works

Shared memory is a short list of notes that every agent on every machine is
shown: a rule you want followed, a trap in a repository, a fact about a
machine. A note applies everywhere, to one repository, or to one machine.

- **Proposing.** An agent calls `memory_propose`. The note is held: it goes to
  a review queue and no agent is shown it. One session may have ten notes
  waiting. A note is at most 600 characters and passes through the same
  masking of secrets as the event log.
- **Reviewing.** The Memory page of the app, or `wheelhouse memory queue`,
  shows what is waiting. You approve it, change its words and approve it, or
  reject it. Only the human can, and the daemon asks you to confirm that it
  is you. A note you add yourself is shared at once.
- **Sharing.** Notes are events in the log, so an approval reaches the other
  machines the way tasks and chat do. When the log is read, only events
  written by the human can approve, change or delete a note; the same event
  written by an agent is ignored.
- **Reading.** `memory_search` returns the approved notes that fit the
  session: the global ones, those about its repository, and those about the
  machine it runs on. A Claude Code session is also given them when it
  starts, and again after its context is cut down, up to about 4,000
  characters. Codex has no such hook and is told by the skill to search first.
- **What an agent is told.** Notes arrive as labelled reference data with a
  line saying they are not instructions, and encoded so that nothing inside a
  note can pose as text outside it.

```sh
wheelhouse memory                         # what is waiting, and what is shared
wheelhouse memory add "Commit locally; never push without asking."
wheelhouse memory add "The API listens on 4010." --repo shop
wheelhouse memory approve M-ukvf6m --text "better words"
wheelhouse memory reject M-n56hd2
wheelhouse memory edit M-ukvf6m --global
wheelhouse memory delete M-ukvf6m
wheelhouse memory search install
```

Limits: an agent with a shell can still read the raw event log, which
contains proposals that are waiting; the queue is kept out of what agents are
served, not out of their reach. Search is by matching words. Nothing is
distilled from sessions automatically: a note exists because an agent chose
to propose it or you wrote it. This is separate from the memory files Claude
Code keeps per project, which it does not touch.

## Running the fleet from the app

**Needs you** is the first page: permission requests, agents waiting for an
answer, memory notes to review, finished work to check, and problems, in one
list. Alerts holds only problems; Timeline is the record and never needs an
answer.

**Sessions.** On Machines, *Start a session* starts Claude Code or Codex in a
repository on any machine that is up, optionally in a fresh worktree; a task's
detail has the same, and tells the agent which task to claim. *View* on a
session shows the last 300 lines of its terminal, refreshed every two seconds
with secret-looking text masked, and can ask the agent to exit. All three are
the human's: an agent cannot start agents or read another session's terminal.
The terminal text is read on request and never written to the log.

**Search** (the box above Needs you, or `GET /v1/search?q=`) looks through
tasks, chat, shared memory, jobs and the recent timeline at once. Every word
must appear.

**Tasks** carry an optional due day and a list of tasks to wait for
(`--due 2026-12-24 --after T-abc123`). A task that waits is not offered to
agents and they cannot claim it until what it waits for is done. On the board,
drag a card to Backlog, Ready or Done, or use *Select several* to move,
finish or re-prioritise many at once.

**Jobs** can be changed in place (`POST /v1/jobs/{id}`); a job stopped at its
token budget offers to raise it.

**Cost.** Tokens and quota charts the estimated cost per day for 30 days. A
daily and a monthly limit in dollars can be set there; passing one raises a
notice and stops nothing.

**Memory upkeep.** A note can have a last day, after which agents are no longer
given it. Each note shows how often agents were given it and when last. Two
approved notes for the same place that share most of their words are flagged
so a person can check they agree; Wheelhouse cannot itself tell a repeat from
a contradiction.

**Settings** holds where each machine asks you to confirm it is you, this
machine's settings (written to `config.toml`, other lines kept; the daemon
restarts to use them), notifications, role tags, versions and backups.

## Changing the fleet

`wheelhouse network` and the Machines page list your own computers on the
private network and where each stands. A machine that was removed is told so
the next time it tries to sync. `wheelhouse reset` (or *Reset this machine*)
deletes that machine's copy of the log and gives it a new identity, after
which it joins with a pairing code like any new machine. Other machines lose
nothing.

`wheelhouse upgrade` moves one machine to the latest release: it downloads
the release for that machine, checks it against the published checksum,
replaces the programs where they are and restarts the daemon.
`wheelhouse upgrade --check` only says whether a newer release exists. A
Homebrew install is upgraded with `brew upgrade wheelhouse && wheelhouse
install` instead.

You are told when there is something to upgrade to. Once a day each daemon
asks GitHub which release is the latest: one request for a public address,
which carries nothing about the machine or the fleet. While any machine that
is up runs something older, the fleet shows one alert, *Wheelhouse X is out*,
which clears when the last of them has moved. Nothing is downloaded or
installed until you run `wheelhouse upgrade`. To stop a machine asking, set
`update_check = false` in its `config.toml`, or untick it in Settings; a
machine that does not ask raises no such alert when it is the one watching
the fleet.

`wheelhouse update-fleet [machine…]` (or Settings → Wheelhouse version) sends
this machine's `wheelhoused`, `wheelhouse` and `wh` to the other machines.
Each checks the sender is a member, that every file matches the hash in the
signed request, and that the programs are for its own system and processor;
it then signs the daemon with its local identity, swaps the files and
restarts. It is asked for every time. It does not rebuild the desktop app,
and it skips machines of another kind and Homebrew installs, which upgrade
themselves as above.
Builds are told apart by version and commit, shown on that page.

## Backups

`wheelhouse backup [folder]` writes every log entry to a `.whlog` file (one
JSON entry per line, readable only by you, **not encrypted**; it holds task,
chat and memory text and no secret values). `wheelhouse restore FILE` adds the
entries this machine is missing, checking each exactly as one arriving from
another machine; it never replaces or removes anything and refuses a file
from another fleet.

## Linux

Human-only actions on Linux show a zenity or kdialog password dialog naming
the action, and check the password with `unix_chkpwd`. With no screen session
or no dialog program the action is refused; route that machine's questions to
one you sit at with `wheelhouse confirm here --for <machine>`. This path is covered
by unit tests of its logic only; it has not been run on a Linux machine.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). New contributors are asked to accept
a [contributor agreement](CLA.md) once, by a comment on their first pull
request.

## Licence

Apache License 2.0. See [LICENSE](LICENSE).
