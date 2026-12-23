# The GSP-AS85 announcement machine

**The station can trigger announcements through the display.** The sign's Intel 8085 talks to the modem on one serial port and the optional GSP-AS85 on [another at 9,600 baud](firmware.md#the-station-link). It forwards only two characters from an [`E` departure](firmware.md#departures-and-clearing). For example, `MM30` sends `MM` for Mellunmäki.

Use the emulator's direct link to [queue and replay phrases](#direct-serial-commands), hear the directory, or try [two standalone programs](#two-standalone-boot-programs). The Helsinki chips hold six recordings. The original processor can [play more with replacement data](#what-replacement-speech-data-could-do).

All addresses are hexadecimal. Timings come from emulation.

## Try it

Open **F1 → Audio**. **Play all** plays the directory alphabetically. **ROM cycle** plays each recording twice in storage order. **Stop** ends playback. Starting a new sound interrupts the previous one.

Build with `cargo build --release --locked`. Run these examples one at a time to queue three phrases, play the directory from `S`, select Mellunmäki, and run one automatic cycle.

```sh
sign=target/release/laiturinaytto
"$sign" --gsp 'IK KP MM.'
"$sign" --gsp '@A+.S'
"$sign" --gsp 'select 4'
"$sign" --gsp cycle
```

Use `--probe` to see replies and sample counts without a window or sound device. It runs each command to completion without waiting for real-time playback. The `gsp` lines share a serial session. Only `select` and `cycle` start fresh units. The display controller has its own separate speech unit.

```sh
"$sign" --probe <<'EOF'
gsp @E+.@A-.A
gsp K
gsp esc
gsp @L7.KP @L2.RL.
gsp @R.
gsp @S/.RL/KP.
gsp @I.
gsp select 4
gsp cycle
EOF
```

Look for `KP@7 RL@2`. That means Kamppi at level 7 followed by Ruoholahti at level 2. `@R.` repeats both at the same levels.

The firmware sets the level on separate output pins. The audio samples stay identical. The app uses its volume slider because the analogue attenuation curve is unknown.

## Departure loop

Enable **Audio → Auto announce** to include the recording code in each supported departure. The station sends an `E` command to the running sign over the modem. The sign draws the departure, contacts the speech unit, and handles repeats on its own timer. This replaces the old “seconds before arrival” setting.

For spoken departures, the sign counts down the whole minutes in the command. The loop sends `S` to keep the sign awake. Changing the train to blinking in the last minute requires a new `E`, which starts another speech handshake. Turn off **Blink** to watch the original countdown uninterrupted.

**Announce** and **A** resend the current departure with speech enabled. With **Auto announce** off, the station follows it with a silent departure to prevent repeats. Allow time for transmission and drawing. The speech unit can miss a request while busy.

Open **F1 → Display → Serial console** to watch the exchange. For Mellunmäki, look for **Departure**, **Echo on**, **Speech prompt**, and **Play Mellunmäki**. Hover over those lines to see the modem packet containing `MM30`, the echo command `@E+.`, the `:` prompt, and the play command `.MM.`. The individual **Audio** buttons and `say` let you preview a phrase directly over the speech unit’s serial link without changing the displayed departure.

## What the station can ask for

This two-minute departure triggers five Mellunmäki announcements. Look for `audio MM` and the final status `02004OO`.

```sh
"$sign" --probe <<'EOF'
packet 0200400E02062323MM30
wait 125
packet 0200400S
read
EOF
```

### How the countdown triggers speech

1. **Check the connection.** If the sign detected a unit at startup and the first speech character isn't `0`, it sends `@E+.` and waits for `:` (`0DE1–0E4E`).
2. **Play the phrase.** On receiving `:`, the 8085 copies `MM` from `BE40–BE41` into `.MM.` at `BE2A`. The first burst on port `20` is `@E+..MM.`. The trailing `30` stays in the saved departure. It has no effect on timing.
3. **Repeat every 30.07 seconds.** The timer resends `.MM.` every 22 periods (`082E–084B`), just before the minute changes on every second repeat. A two-minute departure plays at roughly 0, 30, 60, 90, and 120 seconds. A one-minute departure plays at 0, 30, and 60.

A positive countdown stops announcing at zero. Starting at `00` or sending [`S00` later](firmware.md#custom-text-with-a-live-countdown) can keep announcements going until another command or the idle screen intervenes.

**Status `O` confirms the exchange.** Even an unknown phrase can return `O`. If no `:` arrives, the sign records `F6` and pulses bit 5 of port `43`. The pulse's physical effect is unknown.

The microcontroller (MCU) masks serial reception during playback at `F890`. The emulator treats it as busy for the duration of the audio. Two departures in quick succession can produce `02004OF6`. Overlapping transmissions haven't been measured on hardware.

### Detecting the unit at startup

At `04ED–0569` the sign sends `@I.` and `@E-.`, then probes with `@E+.`. A carriage return confirms the connection and the sign disables echo again. After three unanswered probes, it records `F0`.

Each `boot` starts a fresh sign with the original text bank. Compare the simulated startup times and replies.

```sh
"$sign" --probe <<'EOF'
boot no-speech
packet 0200400S
read
boot
packet 0200400S
read
EOF
```

| Probe command | Startup | Status reply |
| --- | ---: | --- |
| `boot no-speech` | 14.91 s | `02004F0F0` |
| `boot` | 10.26 s | `02004F0O` |

### Which commands fit in two characters?

`@I` reinitialises the unit. `@S` takes the trailing dot as its argument. `@A+` and `@L4` need three characters.

`@R` fits, but the sign sends `@E+..@R.`. The empty command before `@R` clears the sequence it would replay. The display ROM also contains an unused `@R.` string at `018E`.

## Direct serial commands

In **F1 → Display → Serial console**, choose **Speech** and enter the commands below without the `gsp` prefix. Press **Enter** or **Send** to transmit exactly what you typed. The console and `--gsp` share one speech unit, separate from the one attached to the display.

Use uppercase codes. Separate words with a space, carriage return (CR), or line feed (LF). End the last word with `.`, `,`, `!`, `?`, `;`, or `:` to start playback. `RL KP.` plays two phrases in order. Even one extra space matters. `RL .` gives silence on the Helsinki unit.

The speech firmware disables serial input during playback. The console and `gsp` commands in the running app observe the same busy period, timed from the number of samples at 8 kHz. Send `RL KP.` to play both announcements. With `RL.KP.`, the first dot starts playback and the unit ignores `KP.`. The log marks dropped bytes **Ignored (busy)**. This includes Escape and reset commands. The unit never queues them for later. Wait for the countdown to finish or use **Audio → Stop** to end playback and accept input immediately.

Try **Speech → Examples → 20 × IK** to fill the queue with Itäkeskus announcements. Playback lasts about 109 seconds. Use **Audio → Stop** to cut it short. Once the unit is ready, **21 × IK** triggers the ROM bug. The console logs the reset, and you can send `IK.` immediately to hear the unit respond again. If you’re in the directory, click **Send Esc** first.

The queue at `00D5–00FC` holds **20 two-byte slots**. The routine at `F52D` stores a level for each slot starting at `00C0`. Twenty copies of `S1` produced 871,800 audio bytes. A 21st phrase hits a ROM stack bug, and replaying a missing fallback (`@F+.XX.@R.`) causes runaway playback. In both cases, the emulator stops execution and resets the unit; see [input fuzzing](fuzzing.md) for reproductions and traces.

| Input | MCU vector | Observed action |
| --- | --- | --- |
| `@E-.` / `@E+.` | `F000` / `F003` | Disable or enable echo. Enabling sends `\r\n:` in emulated serial mode |
| `@I.` | `F006` | Reset via `F100`. Clear the queue, echo, and custom separator |
| `@S/.` | `F009` | Make `/` an extra word separator so `RL/KP.` plays both. `@S.` resets it to a space |
| `@L-.` / `@L+.` | `F00C` / `F00F` | Decrease or increase level, clamped to 0–7 |
| `@L0.` through `@L7.` | `F027–F03C` | Set the level directly. The three attenuation bits are `(7 − level) × 8`, and reset selects 7 |
| `@R.` | `F012` | Replay the last saved sequence, including its per-word levels |
| `@A+.` / `@A-.` | `F015` / `F018` | Enter the audible or silent directory |
| `@L.` / `@P.` | `F01B` / `F01E` | Both routines return immediately. The parser sees `@L.` as incomplete and clears replay. `@P.` preserves it |
| `@F+.` / `@F-.` | `F021` / `F024` | Enable or disable the fallback recording (bit 0 at `006A`). On an unknown word, `F919` checks the pointer at `003B`. Helsinki's zero pointer means silence either way |

### Using the directory

In `@E+.@A-.A`, `@E+.` enables echo, `@A-.` opens the silent directory with a version banner and prompt, and the final `A` is a keypress. The `>` prompt means the unit is still in **Directory mode**. It treats each character in `RL KP.` as a separate key and prints more listings. Click **Send Esc** to return to the `:` prompt, then send `RL KP.` to play both phrases.

- Press an initial to list entries from that letter onwards. The search at `FBF7` skips `@` commands. `A` lists `IK KP MM RL S1 VS`, `K` starts at `KP`, and `S` gives `S1 VS`.
- `+` turns sound on and `-` silences it. `/` changes the formatting of multi-word entries, which the Helsinki bank lacks.
- On the command line, use `gsp esc` to leave the directory.

## Two standalone boot programs

At reset, the MCU reads port 5 (`F197`). If the top three bits are clear, it disables serial input and branches to `F1DB`. The settings below describe logical inputs. The photographs don't establish which pins were accessible on the board.

| Mode | Entry | Behaviour |
| --- | --- | --- |
| Bit 1 clear (`gsp select N`) | `F202` | Waits for an active-low byte at `B000`, delays to debounce, samples again, and plays the indexed phrase (`FF` is idle) |
| Bit 1 set (`gsp cycle`) | `F237` | Walks descriptors in four-byte steps, checks the mode pins after the sentinel, and loops if unchanged. The emulator stops after one pass |

| Selection | Input byte | Phrase | Main data offset | Main samples |
| ---: | --- | --- | --- | ---: |
| 1 | `FE` | `RL` Ruoholahti | `08A60` | 39,188 |
| 2 | `FD` | `KP` Kamppi | `12476` | 35,344 |
| 3 | `FC` | `IK` Itäkeskus | `1AF88` | 40,956 |
| 4 | `FB` | `MM` Mellunmäki | `25086` | 35,954 |
| 5 | `FA` | `VS` Vuosaari | `2DDFA` | 37,680 |
| 6 | `F9` | `S1` No passengers | `3722C` | 41,090 |

Any nonzero setting of the top three bits selects serial mode. At `F1A7–F2C5` the MCU picks a timer constant from `03 07 0F 1F 3F 7F FF` at EPROM `0030`. Bit 1 selects the standard receiver (`F825`) or XON/XOFF software flow control (`F786`). The emulator uses `22` for normal serial operation and tests `20` separately. The original jumper settings are unknown.

## Where the sound comes from

The [teardown](http://sooda.dy.fi/2013/7/21/metrolaiturinayttojen-puhekone/) shows the serial cable on an equipped sign. Some signs lacked the unit. The [AS85-PCM board](http://sooda.dy.fi/2013/7/21/metrolaiturinayttojen-puhekone/files/kortti.jpg) carries five erasable memory chips (EPROMs) and a Hitachi HD637A01X0P labelled `AS 85 – 2.14`. The 16-bit sum of the 4,096 MCU ROM bytes is `8866`, matching the label.

[Konsta Hölttä's 2013 report](http://sooda.dy.fi/2013/7/22/metrolaituripuhekone-puhuu/) listed the commands and six recordings. The results here come from [running the MCU ROM](../src/speech/gsp.rs) and tracing the [instruction listing](https://github.com/sooda/metro_station_display/blob/e4ba2bc1bb4d9f6c5910b436d58ae7573ee4ccf2/gspbox/mcurom_threading.lst).

### EPROM layout

Count offsets from the start of the [five EPROM dumps](../roms/README.md) joined in order. The header reads `Metro Helsinki, 6 Ansagen`. Playback skips the first 256 bytes of each 32 KiB page.

| Offset | Contents |
| --- | --- |
| `0100` | Index by command or phrase initial |
| `0116–01BA` | 21 commands |
| `01BB–0208` | Six phrase entries |
| `020B–023A` | Two four-byte records (descriptors) per phrase, pointing to silence and speech |
| `023F–7FFF` | Unused, filled with zeros |
| `414AE` | Final recording ends with `FE FE` |
| `414B0` onwards | Unused, filled with `FF` |

### Why each recording plays twice in ROM cycle

Each phrase starts with shared silence at `08100`. Its second descriptor points to the main clip. The audio chip (codec) receives 50 `FF` bytes, 2,398 more `FF` bytes, one `FE`, 50 `FF` bytes, the clip, and a final `FE`. That's **2,500 extra samples** per phrase. Station commands and direct serial commands play the complete stream. `--export-audio` extracts only the main clips.

The alphabetical directory plays each phrase once (245,212 samples). The standalone cycle starts at every descriptor. It plays the full phrase, then starts again at the main clip, skipping the shared silence. One cycle produces 475,730 samples, about 59.47 seconds at 8 kHz.

### Emulation limits

[mc6801-core](https://crates.io/crates/mc6801-core/0.2.0) runs the HD637A01 firmware with [Hitachi instruction extensions](https://ftpmirror.your.org/pub/misc/bitsavers/components/hitachi/_dataSheets/HD63701X0P_Data_Sheet_1985.pdf). The emulator runs from each serial byte to the next sleep instruction, supplies IRQ1 when `F8DA` requests a sample, and captures writes at `A000`.

The serial port and audio clock run independently. Tests cover command behaviour and sample order. Analogue output, time between phrases, and overlapping physical transmissions remain unmeasured.

Run `cargo test --locked speech::` to check every main sample against the independent EPROM decoder, verify the header and end markers, and test both standalone boot programs and the direct serial language.

## What replacement speech data could do

The [experiment](../src/speech/gsp.rs) changes in-memory copies of EPROMs 1 and 5, keeping both processors' firmware intact. **These results require replacement speech data.** The modem cannot rewrite these chips. `D` only changes the sign's text bank.

| Change in the test EPROMs | Result from the original MCU |
| --- | --- |
| Give `V2` four linked descriptors | `@E+..V2.` plays Ruoholahti and Kamppi under one station key. All 79,532 codec bytes match `RL KP.` and `@R.` replays both |
| Point `V3` at spare space on chips 1 and 5 | `@E+..V3.` and parallel selection 7 (`F8`) play the same 91,916 new samples. The six original phrases still match byte for byte |
| Set the error pointer at `003B` to the new address of `S1` | `@F+.XX.` plays the no-passengers recording. `@F-.XX.` stays silent |

Run the test to reproduce all three results.

```sh
cargo test --locked replacement_data_can_add_a_station_key_a_recording_and_a_fallback
```

### Linking recordings

The test moves the word list to `0240` and the parallel selection table to `0300`. Its start and end pointers are at `0039` and `003D`. Each three-byte index entry has an initial and a big-endian address (high byte first).

In each Helsinki word entry, `04` ends the name. Two 16-bit numbers give storage and directory order. A pointer with its high bit set selects the recording descriptor. `00 00 FF FF` closes the entry.

At `FA7F` the MCU checks the **next** descriptor. It continues if the first byte's low three bits are `7`, except for the `FF` end marker. The four `V2` descriptors (`80 00 81 00`, `87 00 8A 60`, `87 00 81 00`, and `87 01 24 76`) reuse existing silence and audio.

### How much more audio fits?

`V3` adds **11.49 seconds at 8 kHz** across two spare areas, using descriptors `80 00 81 00`, `87 00 03 40`, and `87 04 14 B0`.

- `00340–07FFD` holds 31,934 samples.
- `414B0–4FFFD` holds 59,982 samples after skipping `48000–480FF`.

Each segment ends with `FE FE` and avoids `FE` in the sample data. The join emits one `FE` and 50 `FF` bytes. Split at a natural pause in speech to hide the gap. These tests used no physical replacement chips.

### Four playback routines

At `FAAD–FADC`, the top two bits of the first descriptor byte select the routine. Masking off the other six bits gives `80` throughout the Helsinki bank. The tests gave all four routines the same input (`22 33 AA 44 55 66 FE 77`) in a copy of EPROM 1. The three routines that stop at a marker send it to the codec.

| Masked value | Routine | Lead-in | Last byte sent to the codec |
| --- | --- | --- | --- |
| `00` | `F937` | None | All eight bytes pass through until a timer input capture ends playback |
| `40` | `F958` | 50 × `AA` | `55` |
| `80` | `F9C0` | 50 × `FF` | `FE` |
| `C0` | `FA23` | 50 × `BA` | `AA` |

Mode `00` enables timer 1 input capture at `FAC5`. The [Hitachi data sheet](https://ftpmirror.your.org/pub/misc/bitsavers/components/hitachi/_dataSheets/HD63701X0P_Data_Sheet_1985.pdf#page=11) identifies vector `FFF6` and enable bit 4 at `0008`. Triggering the interrupt after sample eight sends the MCU to `F9EA` and back to the selector without a ninth sample.

The tests verify the bytes sent to the codec. The board's external trigger and the audio encoding for modes `00`, `40`, and `C0` remain unknown.
