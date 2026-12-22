# Input fuzzing

The deterministic mutation tests in [fuzz_tests.rs](../src/machine/fuzz_tests.rs) exercise the command parser, accepted station packets, and GSP-AS85 serial commands without a window or sound device.

```sh
FUZZ_CASES=100000 cargo test --locked machine::fuzz_tests -- --ignored --nocapture
```

Seeds are fixed in the tests; these are mutation campaigns, not coverage-guided fuzzing. `FUZZ_CASES` sets the candidate count for each modem campaign (default 2,000). A modem failure prints the case number and packet; a speech reset prints the commands sent since the last fresh unit.

| Campaign | Inputs | Checks |
| --- | --- | --- |
| Modem (stateless) | `FUZZ_CASES` ASCII mutations | Each accepted packet finishes within 8 million instructions, and a follow-up text write and read return an exact match |
| Modem (stateful) | `FUZZ_CASES` ASCII mutations, speech connected | Same budget and reply check, retaining EEPROM edits across packets |
| Speech | 10,000 ASCII mutations, 4 inputs per session | No host panic; after any handled reset, the unit still plays a known recording |
| Command parser | 100,000 Unicode and control-character mutations | No host panic |

## Findings, 22 December 2026

Both modem runs verified every follow-up reply: 21,549 accepted packets out of 100,000 stateless candidates, and 2,139 out of 10,000 stateful candidates with speech connected. None of those runs, 100,000 command-parser inputs, or 10,000 speech inputs caused a host panic. Speech produced 16 handled resets: 15 from a full queue and one from replaying a missing fallback. Every fault trace matched one of two defects in the GSP-AS85 ROM:

- **Full phrase queue:** send 21 space-separated copies of `IK` with a trailing dot (20 work). At `F533–F534`, the ROM pushes the two descriptor bytes onto the stack. When the queue is full, `F539` branches straight to `RTS` at `F556` without popping them. `RTS` jumps to `1B02` (the reversed descriptor) and hits an illegal instruction. This is a ROM stack bug, not the emulator's instruction limit.
- **Replay after a missing fallback:** send `@F+.XX.@R.`. Helsinki's speech bank has a null fallback pointer at `003B`, yet `F924–F92D` records one queued phrase before checking it. The initial playback is silent, but `@R.` trusts the saved count, loads descriptor zero at `F8B1`, and keeps producing samples until the emulator's existing instruction limit resets the unit. This is a missing null check on the ROM's replay path.

Both defects have regression tests in [gsp.rs](../src/speech/gsp.rs) that also verify clean playback after reset. Firmware and runtime behaviour are unchanged. All findings were verified against ROM bytes, CPU registers, stack contents, and queue state, and have not been tested on physical hardware.

These campaigns do not cover malformed PNG/ZIP files, live network feeds, OS media-player messages, or every possible command sequence.
