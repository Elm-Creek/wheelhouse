# Wheelhouse

Coordinates coding agents across several machines. Two apps share one core:
Wheelhouse Control (fleet dashboard and operations) and Wheelhouse Tasks
(distributed task board).

This repository is at milestone 2. Milestone 1: the daemon, pairing, sync,
metrics, the session list from Rex, the `wheelhouse` CLI with its terminal
dashboard, and the Wheelhouse Control desktop app. Milestone 2: the task board
(tasks, claims with leases, links to outside tickets), the agent tools over
MCP, the Wheelhouse Tasks desktop app, and "Send to" handoff of a session and
its uncommitted work to another machine.

## Layout

| Path | What it is |
| --- | --- |
| `crates/wh-core` | Machine keys, hybrid-logical-clock ids, signed hash-chained events, API types |
| `crates/wh-eventlog` | The encrypted local database (SQLCipher) |
| `crates/wh-sync` | Fleet membership and the sync protocol, with no transport |
| `crates/wh-adapters` | Rex (sessions), Tailscale (network), keychain, machine metrics |
| `crates/wh-daemon` | `wheelhoused`: local API on a Unix socket, peer API on the private network |
| `crates/wh-client` | Rust client for the local API, shared by the CLI and the desktop app |
| `crates/wh-tasks` | Task state, computed from the task entries in the log |
| `crates/wh-cli` | `wheelhouse` (alias `wh`), including `wheelhouse mcp`, the agent tools |
| `crates/wh-desktop` | The one call both desktop shells use to reach the daemon |
| `apps/control` | Wheelhouse Control: Tauri shell and React interface |
| `apps/tasks` | Wheelhouse Tasks: Tauri shell and React interface |
| `apps/shared` | Theme, types and daemon access shared by both interfaces |

## Install on a machine

```sh
scripts/install.sh            # builds, installs to ~/.local/bin, starts the daemon at login
wheelhouse init "My fleet"    # first machine only
wheelhouse pair               # on a machine in the fleet: prints a one-time code
wheelhouse join <code>        # on the new machine
wheelhouse dash               # live dashboard in the terminal
```

Upgrading: run `scripts/install.sh` again. On macOS the new daemon is a
different program as far as the keychain is concerned, so it waits until you
answer two keychain prompts with "Always Allow" (its database key and its
signing key). Signing the build with a fixed identity would remove this.

Tasks and handoff:

```sh
wheelhouse agents install     # give Claude Code and Codex the tools and the skill
wheelhouse task create "Fix the flaky test" --url https://github.com/owner/repo/issues/12
wheelhouse task list          # inside an agent session these act as that session
wheelhouse send T-abc123 --to robin    # move the session holding a task, with its uncommitted work
echo "$TOKEN" | wheelhouse provider set linear   # also jira, gitlab, sentry; GitHub uses `gh`
```

Each machine needs Tailscale connected. Rex is optional; without it a machine
reports metrics but no sessions.

## Develop

```sh
cargo test                    # unit tests, plus three real daemons: sync, claim races, handoff
cd apps && pnpm install
pnpm dev:control              # an interface in a browser, talking to the local daemon
pnpm dev:tasks
pnpm app:control              # build a desktop app into target/release/bundle
pnpm app:tasks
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
