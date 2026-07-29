# RETIRED — do not build, do not edit

This tree was WO-037's **isolated copy** of `frust-desk`, used to build the
Frust UI foundation without touching the shipped Desk while WO-035's load work
was in flight.

**WO-042 reconciled it into the real tree.** `src/frust_ui.rs` and
`src/frust_ui.css` now live in `D:\Dev\rust\frust-desk\src\`, are wired into the
live `main.rs`, and have **evolved past the copies here** (public component
set, `kind`/`href`/`name`/`value` on `fui_button`, `required`/`list` on
`fui_input`, the spacing scale, the app chrome, and the three behaviour layers).
Nothing here is current. Treat every file in this tree as history.

## Why the directory still exists

`frust-desk` and `frust-kernel` are **not under version control** — only
`topcoat` is. So this repo's two commits are the *only* versioned record of the
UI foundation's introduction:

- `d876c87` — baseline: copy of `frust-desk` at WO-037 start
- `b873906` — WO-037: the Frust UI foundation

Deleting the directory would delete that history to reclaim disk that was
almost entirely build output. `target/` (1.01 GB) **has been removed**; what
remains is 1.7 MB of source plus `.git`.

The risk the WO's "retire it" clause exists to close is **two live Desks that
can drift apart**. That risk is closed by this file: the tree is marked dead,
its content is superseded, and the only reason to open it is to read history.
If the real tree is ever put under git, this repo has no further purpose and
should be deleted outright.

— WO-042, 2026-07-29
