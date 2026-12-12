# Operator goal and working mode (2026-12-12)

Standing instruction from the operator. It overrides earlier working-mode rulings
("no commits until the end", "ask before deciding"). Product rules in `AGENTS.md`
still apply unless amended below and recorded in `DECISIONS.md`.

## Working mode

- Work fully autonomously. Do not stop and do not ask questions; choose the best
  option, record the choice in `DECISIONS.md`, and continue until everything is done.
- Commit each step. Push, cut a release, and keep the tree green after each step.
- Do not touch production containers on team1. Runtime evidence is produced only
  in isolated fixtures there.

## What "fully working Hydra" means (operator's UI walkthrough)

1. **Service.** Open the UI, add a service, configure the traffic to capture and
   pick a decoder from a plain dropdown (no typed search in it).
2. **Relay (optional).** Relaying is a choice in the same traffic-configuration
   dropdown: traffic goes to another VM with flag values replaced by fakes.
3. **Streams.** The Streams page shows live streams; streams that contain a flag
   are highlighted, and the flag inside them is highlighted too.
4. **Filters.** Pick a service and configure a regex rule or a Python program that
   blocks traffic.
5. **Farm.** Add teams and their services, upload or paste exploits, test-run an
   exploit against all teams, and have exploits added to the Farm run
   automatically on a configured interval. Flags are collected from the output by
   one flag regex shared by all of Hydra and queued for submission; submission
   uses an adapter or a custom script.
6. **Finish.** When all of this works from the UI: commit and push, generate a
   release, run independent UI/UX reviewers, and apply their advice. The operator
   must not need to know how Hydra works internally: simple screens, plain
   messages, a short error code on every failure.

## Rulings made under this instruction

- **Exploits are supplied by the operator.** Hydra runs what is uploaded or pasted
  against teams the operator added. The separate `reports/exploitgen (2).md`
  proposal (generating exploits from captured traffic) is not implemented.
- **Relay is a new product surface.** It is an explicit operator product change
  to the 2026-12-12 "no forwarding" amendment, scoped to: the operator's own
  service traffic, an operator-named destination, flag-pattern substitution with
  fake values, bounded state, and no arbitrary-host execution or packet
  injection. Recorded in `DECISIONS.md` when implemented.
- **Flagged streams.** Guard forwards every byte it observes to Core, so the flag
  pattern from configuration marks and protects streams in Core (see
  `docs/superpowers/specs/2026-12-12-report-remediation-and-traffic-design.md` §4).
