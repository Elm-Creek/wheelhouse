# Contributing to Wheelhouse

Thank you for taking the time. Bug reports, fixes and ideas are all welcome.

## Before you start

For anything larger than a small fix, open an issue first and say what you
have in mind. It saves you from building something that does not fit where
the project is going.

Wheelhouse's security rules are part of its design, not a layer on top. A
change is unlikely to be accepted if it lets an agent do something only the
person may do, puts a secret value in the log, or makes a daemon listen
beyond the private network and this machine. The
[security page](https://www.getwheelhouse.ai/security) explains the model.

## The contributor agreement

The first time you open a pull request, a check asks you to accept the
[Contributor Licence Agreement](CLA.md) by posting one comment. You do it
once and it covers your later contributions.

You keep the copyright in your work. The agreement gives Elm Creek a licence
to use it, including under terms other than the project's open source
licence. That is what lets the open source project and the paid products
built around it share one codebase.

## Building and testing

You need a current stable Rust toolchain. The desktop app also needs Node 22
and pnpm.

```sh
cargo build                 # the daemon and command line tools
cargo test                  # every test, including small three-machine fleets
cd apps && pnpm install && pnpm build:control   # the app's interface
```

The fleet tests start several daemons each on short timers. On a slow or busy
machine, run them a couple at a time and give them more patience:

```sh
WH_TEST_PATIENCE=6 cargo test -- --test-threads=2
```

## Style

- Match the code around your change. Do not run `cargo fmt` over the whole
  repository: the code is not in rustfmt's default style, and a reformat
  buries your change in thousands of unrelated lines.
- Comments say why, in plain words. Messages a person will read say what
  happened and what to do next.
- Add or extend a test for anything a test can show.

## Reporting a security problem

Please do not open a public issue for a vulnerability. Use the "Report a
vulnerability" button under the repository's Security tab, which reaches the
maintainer privately.
