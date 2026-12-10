# Wheelhouse

Coordinates coding agents across several machines. Two apps share one core:
Wheelhouse Control (fleet dashboard and operations) and Wheelhouse Tasks
(distributed task board).

This repository is at milestone 1: the daemon, pairing, sync, metrics, the
session list from Rex, the `wheelhouse` CLI with its terminal dashboard, and
the Wheelhouse Control desktop app.

## Layout

| Path | What it is |
| --- | --- |
| `crates/wh-core` | Machine keys, hybrid-logical-clock ids, signed hash-chained events, API types |
| `crates/wh-eventlog` | The encrypted local database (SQLCipher) |
| `crates/wh-sync` | Fleet membership and the sync protocol, with no transport |
| `crates/wh-adapters` | Rex (sessions), Tailscale (network), keychain, machine metrics |
| `crates/wh-daemon` | `wheelhoused`: local API on a Unix socket, peer API on the private network |
| `crates/wh-client` | Rust client for the local API, shared by the CLI and the desktop app |
| `crates/wh-cli` | `wheelhouse` (alias `wh`) |
| `apps/control` | Wheelhouse Control: Tauri shell and React interface |

## Install on a machine

```sh
scripts/install.sh            # builds, installs to ~/.local/bin, starts the daemon at login
wheelhouse init "My fleet"    # first machine only
wheelhouse pair               # on a machine in the fleet: prints a one-time code
wheelhouse join <code>        # on the new machine
wheelhouse dash               # live dashboard in the terminal
```

Each machine needs Tailscale connected. Rex is optional; without it a machine
reports metrics but no sessions.

## Develop

```sh
cargo test                    # unit tests, plus three real daemons syncing through a partition
cd apps/control && pnpm install
pnpm dev                      # interface in a browser, talking to the local daemon
pnpm tauri dev                # the desktop app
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
