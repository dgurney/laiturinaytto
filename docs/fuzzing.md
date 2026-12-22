# Input fuzzing

The deterministic mutation tests in [fuzz_tests.rs](../src/machine/fuzz_tests.rs) exercise the command parser, all six modem command families (`T`, `E`, `N`, `D`, `S`, `L`) and reads, raw station packets, and GSP-AS85 serial commands without a window or sound device.

```sh
FUZZ_CASES=10000 cargo test --locked machine::fuzz_tests -- --ignored --nocapture
```

These are fixed-seed mutation campaigns, not coverage-guided fuzzing. `FUZZ_CASES` sets the case count for each randomised modem campaign (default 2,000). The ordinary `cargo test` suite already runs the unmutated seed corpus and every regression test below.

All addresses are hexadecimal. Firmware findings describe the bundled ROMs under emulation and have not been tested on physical hardware; ROM bytes are unchanged.

## Campaigns

| Campaign | Inputs | Checks |
| --- | --- | --- |
| Modem (stateless / stateful) | `FUZZ_CASES` ASCII mutations filtered by `Packet::parse`; stateful enables speech and retains EEPROM edits across 32-case sessions | Each accepted packet finishes within 8 million instructions; a follow-up text write/read returns an exact match |
| Raw modem (fresh / stateful) | At least `FUZZ_CASES` 7-bit packets each (all six commands, service memory initialisation, unknown commands, short/oversized frames, embedded framing bytes); speech connected | Same budget, a read after every write, no speech resets, and exact recovery replies; stateful sessions retain up to 256 writes |
| Header & field sweep | Every 7-bit value in each header and fixed departure field, plus lengths 0–512 across header, timeout, and receive-buffer boundaries (19,744 cases) | Same raw execution, read, and recovery checks |
| Message bank | 200 long appends across alternating rows and repeated keys, recalls, and `0000400D` reinitialisation | Keeps accepting commands past a full bank; resets its end pointer to `C010` |
| Speech | 10,000 7-bit mutations, 4 inputs per session | No host panic; unit still plays `IK.` after any handled reset |
| Command parser | 100,000 Unicode and control-character mutations | No host panic |

The raw campaigns bypass the UI parser—including its memory-initialisation restriction—and send bytes through the timed modem rather than injecting them into RAM. Every seed runs unmodified first, and simulated time advances 31 seconds every 32 cases (190 seconds at 256-case boundaries) to exercise countdowns, speech, and idle redraws. Together with the stateless accepted-packet campaign, both connected and unplugged speech configurations are covered.

Each modem transfer has an eight-million-instruction budget. An unexpected timeout or host panic fails the run and prints the failing packet or session history; a speech reset prints the inputs since the last fresh unit. Reply framing errors are permitted because the ROM transmitter stops on `ETB` (including an `ETB` checksum), but the controller must still recover cleanly for the next exchange.

During raw runs, the two investigated controller ROM faults below are identified from live CPU and memory state, counted, and cleared by replacing the disposable machine so testing can continue. Any other failure aborts the run.

## Findings

### Emulator fixes

Both issues were fixed in the emulator, with regressions in [firmware_tests.rs](../src/machine/firmware_tests.rs) and [ports.rs](../src/machine/ports.rs):

- **Endless retries on oversized frames.** Frames exceeding the ROM's 126-byte body capacity could retry indefinitely after a receive timeout or a return to address polling. Both paths now finish cancelling without resending the impossible frame, and regressions verify that a subsequent write/read succeeds.
- **Unbounded LCD shift buffers.** Malformed renderer inputs can keep clocking bits without latching. Both chains now act as 1,280-bit shift registers (matching four 320-bit drivers) and retain their contents across latches, avoiding unbounded growth and short-transfer under-indexing.

### Controller firmware (`ULAM-H0G`)

Regressions live in [fuzz_tests.rs](../src/machine/fuzz_tests.rs):

- **Row-zero table underflow.** `T` and single-row `N` accept a row whose low nibble is `0`. The renderer checks the upper bound, then decrements zero at `5725` before indexing the row table. Lookups at `5749` read `043E` or `043F` instead of row data, so code bytes are interpreted as layout parameters: rear rendering picks out-of-range layout 17 (`40BE`), and front rendering can pick layout 1 with an invalid extent. Tests verify the lookup addresses, ROM bytes, and that changing the row to `1` completes. One rear case stayed busy past two billion instructions; this is recorded as excessive firmware runtime, **not a proven infinite loop**.
- **Short text after an overflowing frame corrupts memory.** Send `120000mT` plus 126 `i`s, then the six-byte body `}3000'`, then `1B00450DHello`. The rejected first frame leaves a stale `T` in the receive buffer; the short frame neither replaces it nor supplies an `ETX` after the payload start. The copy at `0B54–0B61` runs past the buffer; `0B5A` writes `i` to `C004`, setting the bank pointer to `6969` in read-only program ROM. The later `D` attempts to write there and loops forever on `CMP M; JNZ 02E9` (`02E9–02EC`) because ROM cannot change. Tests verify the overwrite, unchanged memory, and repeating wait directly rather than relying on an instruction limit.

### Speech firmware (GSP-AS85)

Regressions live in [gsp.rs](../src/speech/gsp.rs) and verify clean playback after reset, with findings checked against ROM bytes, registers, stack contents, and queue state:

- **Full phrase queue.** Send 21 space-separated `IK` tokens with a trailing dot (20 work). `F533–F534` pushes two descriptor bytes onto the stack, and when the queue is full `F539` branches straight to `RTS` (`F556`) without popping them. `RTS` jumps to `1B02` (the reversed descriptor) and hits an illegal instruction. This is a ROM stack bug, not the emulator's instruction limit.
- **Replay after a missing fallback.** With `@F+.XX.@R.`, Helsinki's speech bank has a null fallback pointer at `003B`, yet `F924–F92D` records one queued phrase before checking it. Initial playback is silent, but `@R.` trusts the saved count, loads descriptor zero at `F8B1`, and keeps generating samples until the emulator's instruction limit resets the unit.

## Recorded runs (22 December 2026)

- **Expanded suite (`FUZZ_CASES=10000`):** 10,000 fresh raw cases (4 verified ROM faults), 10,000 stateful raw cases (13 verified ROM faults), 19,744 field/length cases (25 verified ROM faults), 200 message-bank appends, both accepted-packet modem campaigns, 100,000 command-parser mutations, and 10,000 speech mutations—no unexpected timeouts or host panics.
- **Earlier accepted-packet & speech runs:** 21,549 accepted packets out of 100,000 stateless candidates and 2,139 out of 10,000 stateful candidates (every follow-up reply verified); 100,000 parser inputs with no panics; 10,000 speech inputs producing 16 handled resets (15 full queue, 1 missing-fallback replay).

## Not covered

These campaigns do not cover malformed PNG/ZIP files, live network feeds, OS media-player messages, or every possible command sequence.
