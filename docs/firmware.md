# What the original Helsinki controller can do

You can put your own text beside a live countdown, scroll one row, or draw a picture with three text commands. The Helsinki sign's Intel 8085 controller does all the drawing with its original `ULAM-H0G` firmware (27.10.94).

The controller accepts six commands over the station modem. `T` writes text, `N` clears rows, `E` recalls a departure, and `D` stores a message. `S` and `L` select what the next read returns.

| I want to… | Try |
| --- | --- |
| Keep the train, minutes, and speech with my own text | [Custom text with a live countdown](#custom-text-with-a-live-countdown) |
| Scroll text, draw a bar, or light a single column | [Motion and drawing](#motion-and-drawing) |
| Send a picture over the original modem interface | [Pictures over the modem](#pictures-over-the-modem) |
| Read controller status or the last departure | [Reading the controller](#reading-the-controller) |
| Change the idle screen or store reusable text | [The message bank](#the-message-bank) |
| Run the service technician's built-in test | [The switch test](#the-switch-test) |
| Trigger announcements or explore the speech unit | [The GSP-AS85 guide](speech.md) |
| Build a station-side sender | [The station link](#the-station-link) |

These experiments ran the [bundled ROMs](../roms/README.md) in the emulator. **All timings are simulated.** No physical sign was connected. For the hardware, see Konsta Hölttä's [original sender](https://github.com/sooda/metro_station_display/blob/e4ba2bc1bb4d9f6c5910b436d58ae7573ee4ccf2/metro.py) and [board notes](http://sooda.dy.fi/2013/8/19/metro-station-display-reverse-engineering/). Memory and port addresses are hexadecimal.

## Running experiments

From the repository root, build once and open the [self-test](#the-switch-test). The examples use Bash.

```sh
cargo build --release --locked
sign=target/release/laiturinaytto
"$sign" --diagnostics
```

Close the window to continue. Each launch starts with a fresh message bank and uses a simulated serial link.

- Open **F1 → Display → Serial console → Modem**. Choose **Write text**, **Departure**, **Clear rows**, or **Store message** to build a packet. Watch the preview change as you edit the fields. **Send** transmits the packet and **Edit raw** lets you change individual bytes.
- To try the commands below, choose **Raw packet**. For each `packet` line, send just the body after the space. For `read`, click **Read**. The console shares its controller with `--packet`, `--read`, and `--stdin`.
- `--probe` runs the same ROMs without a window or sound device. It reads one instruction per line and exits at the end of input.

Try a two-minute departure to Mellunmäki. Read its status, let a minute pass, then ask for the last departure.

```sh
"$sign" --probe <<'EOF'
packet 0200400E02062323MM30
packet 0200400S
read
wait 61
packet 0200400L
read
EOF
```

Look for `reply 02004OO` and `reply 0200400L02062323MM30`. The countdown now shows one minute, but the reply still contains the original `02`.

- Each `+` timestamp counts simulated seconds from the start of the instruction, or from the start of each packet for scrolling and images. Use `wait` to follow redraws and announcements over time.
- Arrows show bytes the 8085 read or wrote, timed from the first byte of each burst. Modem bytes appear in hex, speech commands as escaped text. `audio` marks speech output.

### Reading the display trace

Each face (`front` or `rear`) has three chains of 24-column LCD modules. The `upper` and `lower` rows each span four modules (96 columns). The `aux` chain spans two stacked modules (48 columns), with minutes above the train.

A chain updates when the controller latches its data. Each trace line shows the face, chain, and number of lit segments (electrodes). The strip shows how many are lit per column. A space means zero, `.` means 1–5, `+` means 6–12, `*` means 13–22, and `#` means all 23. For exact `frame` data, use `bits front` or `bits rear`.

## Custom text with a live countdown

For still text, **F1 → Custom text → Show text** and `--text "Top|Bottom"` send two front-face `T` writes, then `3200400N` to clear the minutes and train. An empty row still gets a write. On a previously used link, the app repeats the sequence once because the ROM can [acknowledge a write without drawing it](#why-a-command-can-appear-to-fail).

After that, the app sends the status command `0200400S` every 120 seconds. This prevents the [idle screen](#changing-the-idle-screen) without redrawing the text. Another modem command stops the automatic status requests.

In **F1 → Custom text**, enter two lines and click **2 min countdown**. The sign draws left-aligned text in the automatic font beside a six-car train. The button keeps speech off.

This command runs the same five writes with the Mellunmäki announcement enabled. Replace `MM30` with `0000` for silence. See [departures](#departures-and-clearing) to change the time or train.

```sh
"$sign" --packet 0200400E02060000MM30 --packet 3300400N \
  --packet '120000lTUpper' --packet '220000lTLower' --packet 0200400S00
```

To trace the redraws and announcements, run the sequence in `--probe`.

```sh
"$sign" --probe <<'EOF'
packet 0200400E02060000MM30
packet 3300400N
packet 120000lTUpper
packet 220000lTLower
packet 0200400S00
wait 31
wait 31
wait 61
packet 0200400S
read
EOF
```

### Why the rear clear matters

1. `0200400E02060000MM30` starts the departure with two blank rows (keys `00` and `00`).
2. A direct switch from departure mode (`E`, or `Z` after expiry) to text (`T`) clears all six chains (`0B3E–0B48`). `3300400N` changes the mode to `N` by clearing **only the rear auxiliary pair**. The front stays lit. Use `3200400N` to clear the front pair instead.
3. The two `T` writes replace the front rows. Stop here to freeze the minutes and train. For a live timer, end with [automatic or normal left-aligned text](#text-fields) (`0l` or `nl`). The next redraw inherits the last font and alignment. Fixed-width `bl` can distort the train.
4. `0200400S00` resumes the minute updates and half-minute announcements. The timer checks for the two bytes `00` after the command in the latest receive buffer (`0816–082E`). Even outside departure mode, that pair makes it reuse the saved minutes, symbol, and speech command. The new text survives the countdown. Blinking stays off.
5. Send `0200400S` to pause updates while you edit the text. The minutes stay frozen, but the timer keeps ticking. Send `0200400S00` to resume. The next update follows the original schedule, so it may come in less than a minute.

**Speech can repeat past zero.** A positive-minute `E` normally stops announcing at zero. `S00`, `L00`, `N00`, a `T` line starting with `00`, or an initial zero-minute `E` can all leave `00` in the buffer. Set up a departure first and send plain `S` when finished. See [speech timing](speech.md#what-the-station-can-ask-for).

## Motion and drawing

Under **F1 → Custom text**, choose **24 columns** for five capitals per step or **6 columns** for one mixed-case letter. Both buttons write the bottom line once, then scroll the top. On the command line, set the bottom row separately.

```sh
"$sign" --packet '22000blTSTATIC LOWER ROW' --modem-scroll 'HELSINKI METRO   SKANDI TEST'
"$sign" --modem-scroll-fine 'Café Helsinki     metro'
echo 'modem-scroll HELSINKI METRO   SKANDI TEST' | "$sign" --probe
```

Both options send repeated `T` writes to the upper front row over the emulated modem. Another station write or read stops the cycle. `--probe` prints one pass.

**24-column steps.** `--modem-scroll` sends `12000blT` with 20 fixed cells, five per module. The fifth cell loses a column. A one-cell shift would distort letters at the seams. Shifting a whole module preserves the other 72 columns. Sending 140 full windows took 186.29 seconds, about **1.33 seconds per step** or 18 columns per second in jumps.

**6-column steps.** `--modem-scroll-fine` fits 16 letters, four per module. Each write shifts one letter and preserves 90 columns. The sender uses spaces, control bytes, and tabs to keep letters on this grid. It picks the shorter valid encoding from fonts `0` and `s`. Tests cover all 9,216 adjacent pairs of printable seven-bit characters and DEL.

All 27 writes for `Café Helsinki     metro` appeared on screen, averaging 1.63 seconds each. Six passes of `HELSINKI METRO   SKANDI TEST` averaged 1.77 seconds per request. The LCD latched 191 of 192 writes. See [why a draw can be skipped](#where-time-goes).

The station protocol has no scroll command, pixel upload, or page flip. Transmission and rendering set the pace, independently of LCD refresh.

**F1 → Smooth scroll** (`--scroll`) uses the ROM to draw the letters. The app then moves each nonempty row directly at 12 columns per second. This simulates what a replacement controller could display. The [Assembly 2013 demo](../roms/README.md#assembly-2013-demo) runs actual Teensy firmware. Both bypass the station protocol, as do `frame` and direct pixel editing.

### Text fields

Read `12000blTABC` as row `1`, face `2`, filler `000`, font `b`, alignment `l`, command `T`, and text `ABC`. For `T`, the controller skips the version check on those three filler bytes.

| Value | Meaning |
| --- | --- |
| Row `1`, `2`, `3` | Upper 96 columns, lower 96 columns, or the two 24-column auxiliary modules as one 48-column chain |
| Face `1`, `2`, `3` | Both faces, front only, or rear only. `T` and single-row `N` write the rear first when both are selected |
| Font `0` or unrecognised | Automatic. Tries all four proportional layouts before falling back to fixed cells |
| Font `n` | Tries layouts 2 and 4, then fixed cells |
| Font `s` | Tries layouts 3 and 4, then fixed cells. Useful for extra spacing |
| Font `b` | Goes straight to fixed cells, five per module. ASCII `a`–`z` become capitals |
| Alignment `l`, `r`, `m` | Left, right, and fine centring. Any unrecognised value selects left |
| Alignment `z` | Centres in whole module steps. Fixed cells use the same centring as `m` |

Use lowercase selectors. The renderer can move a character (glyph) to the next module if it won't fit. With `X`, `z` and `m` light the same pixels. With `TEST`, `z` starts at column 24 and `m` at 41.

The controller translates selectors into flags at `0B68–0BA1`. At `580A–58B3` it tries layout bits 1, 2, 4, and 8 in order, then falls back to fixed cells at `4F0F`.

Use `--side rear` at launch or `side rear` and `side front` in `--stdin`. On real signs, [adapter jumpers](http://sooda.dy.fi/2013/8/19/metro-station-display-reverse-engineering/) can route one output to both faces.

### Bytes that act like drawing tools

These four writes place a block at column 72, fill the first module, fill the lower auxiliary module, and draw two touching hashes.

```sh
printf 'packet 12000blT\t\t\t\x7f\n' | "$sign" --probe
printf 'packet 12000blT\x7f\x7f\x7f\x7f\x7f\n' | "$sign" --probe
printf 'packet 32000blT\t\x7f\x7f\x7f\x7f\x7f\n' | "$sign" --probe
printf 'packet 120000lT#\x1a#\n' | "$sign" --probe
```

- **TAB** (`09`) jumps to the next module. Three leading tabs start at column 72. On row 3, one tab reaches the lower auxiliary module. A tab at a boundary can skip another module.
- **DEL** (`7F`, delete) fills all 23 electrodes in each occupied column. One DEL spans 3 columns in font `0`, 4 in `n`, and 5 in `b`. In `b`, five fill a module and 20 fill a row. Alternate DEL and space for a 20-cell meter. The text editor accepts `█` as DEL.
- **SUB** (`1A`, substitute) changes spacing. In automatic layout, `#`, SUB, `#` makes the hashes touch. In `s`, a leading SUB advances one column. The order of spaces and SUBs matters.
- **EM** (`19`, end of medium) inserts a gap between `F` and `,`, which normally touch in automatic layout. It needs a nonzero right mask on the preceding glyph. Lowercase `k`, `r`, and `x` lack one.
- **`/-`** disappears in `TEST/-ING`, giving the same pixels as `TESTING` in automatic left alignment (`4249` and `50CC`). Fixed centring still counts both bytes.

The receiver masks station characters to seven bits. In raw packets, `[ \ ] ^ { | } ~` stand for `Ä Ö Å Ü ä ö å ü` respectively, and a backtick (`60`) gives `é`. The text editor maps these automatically. Only the internal `E` path can use train glyphs `B5–B8`.

The ROM gives `é` the same outer columns as `e` but different spacing masks (`001` on both sides instead of `110`). For proportional text, the app inserts EM or SUB where needed to match the spacing of `e`. In font `s` it can only add a gap. Fixed cells need no correction. Raw packets keep the spacing you supply.

Compare the original and corrected versions of Cécile Corbel on the two rows.

```sh
printf 'packet 120000lT C\x60cile Corbel\npacket 220000lT C\x60\x19cile Corbel\n' | "$sign" --probe
```

### Positioning a single column

In font `s`, send `x / 24` tabs, `x % 4` SUBs, and `(x % 24) / 4` spaces in that order, using integer division. Add `.` for a dot or `I` for a tall mark. This works at every column from 0 to 95.

```bash
x=71
{
    printf 'packet 12000slT'
    for ((i=0; i<x/24; i++)); do printf '\t'; done
    for ((i=0; i<x%4; i++)); do printf '\x1a'; done
    printf '%*sI\n' "$((x%24/4))" ''
} | "$sign" --probe
```

Each write replaces a **whole chain**. To fill a module with a stripe, join 24 `I` characters with 23 SUBs in automatic layout. Start a fresh run at each module boundary. A joiner across a seam can change the layout.

### Pictures over the modem

In **F1 → Pixels**, draw, drop a PNG, or use the current display. **Modem → Send** sends three `T` writes to the front face. Watch each chain update separately. **Copy packets** copies the three lines for reuse. Patterns built from ROM glyphs can match exactly. Other pictures lose detail.

The command line accepts a black-on-white PNG and resizes it to 120 × 16, with the auxiliary pair on the right. Try the window first, then trace the same packets.

```sh
"$sign" --modem-image picture.png
"$sign" --encode-image picture.png | "$sign" --probe
```

`--encode-image` emits raw control bytes for `--stdin` or `--probe`. Preserve spaces and tabs. To see escaped text, run `echo 'modem-image picture.png' | "$sign" --probe`. The encoder never sends `D`. An earlier `E` can cause an initial clear.

Try this pattern without a file. It lights columns 0–23 and 72–81 above, 0–44 below, and the lower auxiliary module. The three writes took **3.68 simulated seconds** from a fresh start and matched the PNG version electrode for electrode.

```bash
{
    printf 'packet 12000blT\x7f\x7f\x7f\x7f\x7f\t\t\x7f\x7f\n'
    printf 'packet 220000lT\x7f'
    printf '\x1a\x7f%.0s' {1..7}
    printf '\t\x7f'
    printf '\x1a\x7f%.0s' {1..6}
    printf '\npacket 32000blT\t\x7f\x7f\x7f\x7f\x7f\n'
} | "$sign" --probe
```

#### How the encoder works

The [encoder](../src/machine/artwork.rs) finds each glyph at `6800` hex plus 24 decimal bytes per character code. Each glyph has four header bytes, five upper words, and five lower words. Words are little-endian (low byte first). The LCD uses 12 upper and 11 lower bits per column.

In the first left-aligned layouts, upper masks `4000`, `2000`, and `1000` select columns for fonts `0`, `n`, and `b` respectively. The low nibble (bottom four bits) of header byte 3 gives the narrow width, counting from byte 0.

At `42A2–42F7` the renderer compares neighbouring edge masks in byte 1. If bits 5–3 of the previous glyph overlap bits 2–0 of the next, it normally adds a gap.

The encoder tries glyphs and spacing controls at every usable position, including shorter ways to leave space for later modules. It also tries fixed cells. Within 72 text bytes per chain, it minimises differing electrodes, then byte count. The ROM draws the result.

## Departures and clearing

An `E` packet recalls text, sets the countdown and train, and can trigger speech. Here is how to read `0200400E02062323MM30`.

| Bytes | Example | What the 8085 uses |
| --- | --- | --- |
| 1–2 | `02` | First byte retained. Second byte selects the initial auxiliary output face |
| 3–5 | `004` | Expected message-bank version |
| 6–7 | `00` | Retained filler |
| 8 | `E` | Recall a departure |
| 9–10 | `02` | Whole minutes. `00` hides the minutes |
| 11–12 | `06` | Blink flag and train symbol |
| 13–14 | `23` | Upper-row key in group `1B` |
| 15–16 | `23` | Lower-row key in group `2B`, independently selectable |
| 17–18 | `MM` | Two speech characters. A leading `0` suppresses speech |
| 19–20 | `30` | Saved and readable, with no effect on the speech box or repeat interval |

Both text rows always go to the front (`0CCB` and `0D09`). The face byte controls the initial auxiliary display (`0D9E`) and blinking (`05EE`). Minute updates always go to the front (`0883`). With face `3` and two minutes, the rear still shows two when the front changes to one.

- **Train symbols.** Choose `0` for none, `1–3` for two cars (left, centre, right), `4–5` for four cars (left, right), or `6` for six cars. Prefix with `0` for steady or `1` for blinking. The train toggles every 1.367 seconds. The minutes stay lit.
- **Literal minutes.** The sign prints both characters after `0:` unless both low nibbles are zero. `0200400EAB0600000000` starts at `0:AB`. At the first decrement, `A` and `B` become 1 and 2, yielding `0:11`. Send `3300400N` to hold the literal field (`0D36–0D5F` and `0856–0883`).
- **Clearing.** `1200400N` clears the upper front row and `3300400N` the rear auxiliary pair. Row `0` clears all three chains on **both faces** even with face `2` or `3`. A blank `T` still renders and shifts a full row.
- **Saved departure.** The copy at `BE2F` survives a countdown, a clear, or manual text. The timer uses a separate field at `BE0A`.

## Reading the controller

In the modem console, **Read status** and **Last departure** each send the selector and request the reply. In **Text** view the **Modem reply** line explains the status codes or departure fields. Hover over the line to see the bytes.

For manual control, write `S` or `L` to select a reply, then issue `read`. Multiple `--packet` and `--read` flags share a session. The window prints replies to standard output.

```sh
"$sign" --packet 0200400E02062323MM30 --packet 0200400S --read \
        --packet 0200400L --read
```

| Last write | Body returned by `read` |
| --- | --- |
| `0200400S` | First two header bytes, actual bank version, controller status, and speech status (for example `02004OO`) |
| `0200400L` | First seven header bytes, `L`, and the original **last E payload** (for example `0200400L02062323MM30` even after a decrement, or ten zeros before the first `E`) |
| `E`, `T`, or `D`, without a selector | Previous body with its opcode replaced by `L` |
| `N`, without a selector | First seven bytes, `L`, and twelve zeros |

The routine at `0651–0777` builds replies from saved commands and status. It cannot read the LCD pixels. `O` is a capital letter. Status bytes below `40h` get an `F` prefix. A successful read sets controller status to `O` at `07E1`, so check for errors before another exchange.

| Field | Value | Meaning |
| --- | --- | --- |
| Controller | `O` / `F0` | OK / initial value after boot |
| Controller | `F1` | Unknown operation or failed row check |
| Controller | `F2` | Inactivity fallback drew message `01` |
| Controller | `F3` | Version mismatch before acknowledgement. Executing `E` at the end of the transmission normally replaces it with `O` |
| Controller | `F4` | Message write reached the end sentinel |
| Speech | `O` / `F0` | Handshake succeeded / no response during startup |
| Speech | `F6` | No colon received in the runtime handshake |

Immediately after boot, `S` followed by `read` gives `02004F0O` with a speech unit or `02004F0F0` without one. A bare `read` before any write starts with two NUL bytes (`00`).

The emulator starts with the speech unit connected. It shows `Test: SPA 2` once and enters service after 10.26 seconds. With the unit disconnected, the sign also shows `Test: SPA 1` and `Test: SPA 0`. Compare the two sequences with [`boot` and `boot no-speech`](speech.md#detecting-the-unit-at-startup).

## The message bank

`D` appends a record. In `1B004UPDUpper line`, `1B` selects the upper row, `004` is the version, `UP` is the key, and `Upper line` is the text. The lower row (`2B`) has its own keys.

**On hardware, `D` writes to the EEPROM**, the sign's persistent memory. Each write uses space and a write cycle. The emulator keeps edits in RAM.

```sh
"$sign" --probe <<'EOF'
packet 0200400E0000HIOK0000
packet 1B004HIDHello
packet 2B004OKDWorld
packet 0200400E0000HIOK0000
packet 1B004HIDUpdated
packet 0200400E0000HIOK0000
EOF
```

The rows show `HI` / `OK`, then `Hello` / `World`, then `Updated` / `World`. A missing key displays its two characters. `00` forces a blank.

The backwards scan at `0356` finds the newest match first. The original 52 records form 26 pairs. Four use key `08`, covering a depot visit, Kamppi, and two Rautatientori revisions. The emulator's departure list also offers the older pairs.

### Memory layout

| Address | Contents |
| --- | --- |
| `C000` | Checksum, the exclusive OR (XOR) of `C001–C006` |
| `C001–C003` | Version string |
| `C004` | Little-endian end pointer, initially the `02` delimiter at `C411` |
| `C00A–C00F` | Signature `MHELS` followed by `17` |
| `C010–DFFF` | Records with shared delimiters. The first `17` end marker is at `DFFE` |

The bank spans `C000–DFFF`. The original leaves 7,149 bytes before the end marker. Each append costs five bytes plus the text.

The routine at `0C15–0C72` writes the row, key, text, end pointer, version, and checksum **before the second acknowledgement (ACK 1)**. Retrying an accepted `D` adds a duplicate. An `E` version mismatch sets `F3` at `0A60` but still reaches the drawing code.

**Memory initialisation erases the bank.** A `D` with zeros at positions 1, 2, 6, and 7 selects this service function (`0BE8–0C12`). At end of transmission (EOT), `0A9E` jumps to `0471`. The sign displays `Check: Init. Memory`, wipes the bank, sets version `000` and end pointer `C010`, and clears both faces.

The emulator's packet parser blocks this command. To inspect it on a disposable copy, run `cargo test --locked memory_initialisation_runs_only_on_a_disposable_bank`.

### Changing the idle screen

Update key `01` on each row. After six half-minute events without a completed exchange, the ROM clears both faces and displays the newest `1B01` and `2B01` on the front (`08BB`).

This takes about 180.4 seconds after a fresh `E`. After power-up and an initial `T`, it took about 151 seconds because `BEC9` starts at ASCII `0`. Send `0200400S` every 120 seconds to reset inactivity at `059A` without redrawing or restarting the countdown. A read also counts as contact.

## The station link

The [board and port notes](http://sooda.dy.fi/2013/4/6/metronayton-fontit-ja-lcd-vayla/) identify two Intel 8251 serial controllers (UARTs).

| Link | Ports | Speed | Format |
| --- | --- | --- | --- |
| Station modem | `10/11` | 600 baud | 7E1 (seven data bits, even parity, one stop bit) |
| Speech unit | `20/21` | 9,600 baud | 8N1 (eight data bits, no parity, one stop bit) |

The 8085 masks station bytes to seven bits at `0213` and `0246`.

These exchanges use sign address `00`. Bytes are in hex. The address itself is two ASCII characters.

```text
write
station     30 31 05
controller  7F 7F 10 30 7F 7F
station     02 <body> 03 <BCC>
controller  7F 7F 10 31 7F 7F
station     04

read
station     30 30 05
controller  7F 7F 02 <body> 03 <BCC> 7F 7F
station     10 31
controller  7F 7F 04 7F 7F
```

| Bytes | Meaning |
| --- | --- |
| `05` | Enquiry (ENQ) |
| `10 30` / `10 31` | Acknowledgements ACK 0 and ACK 1 |
| `15` | Negative acknowledgement (NAK) |
| `02` / `03` | Start and end of text (STX and ETX) |
| `<BCC>` | Block check character. XOR the body bytes and `03`, excluding STX |
| `04` | End of transmission (EOT) |
| `7F 7F` | Padding. The emulator waits for both bytes before changing direction |

On a bad checksum or a receive buffer filled before ETX, the controller sends NAK and waits for another STX (`0A41–0A4F`). The simulated station sends EOT to cancel the rejected write. It also sends EOT if the controller answers an enquiry embedded in a raw frame. Only an explicit `read` queues a reply.

The routine at `0579–059A` reads the address switches on port `41`. Bits 6–4 give the first character (`'0' + 0…7`). Bits 3–1 give the second, `30h | (switches & 0Eh)`. The even read characters are `0 2 4 6 8 : < >`. Set the low bit for a write. Bit 0 of the switches enables incoming BCC checks. Bit 7 selects diagnostics.

The original sender also padded station frames and paused between writes. On a real modem, allow time for turnaround, retries, and EEPROM writes.

### Where time goes

At 600 baud, each byte takes 16.67 ms. Even an empty `T` costs 27 bytes including both acknowledgements and EOT, or 450 ms on the wire. Delay loops at `0192`, `0268`, `0931`, and `09E7` add time. Shifting bits at `51E6` takes about 150 ms for 96 columns or 75 ms for 48.

**Wait for rendering to finish.** The renderer reads and discards incoming bytes at `413D`. An early enquiry can disappear.

| Operation from an idle sign | Approximate elapsed time | Benefit |
| --- | ---: | --- |
| `12000blTA` / `32000blTA` | 0.961 s / 0.886 s | Half-length auxiliary chain |
| `120000mTX` / `120000zTX` | 1.349 s / 0.971 s | Identical electrodes for this string |
| 15 spaces and DEL / 3 tabs and DEL in `bl` | 1.252 s / 1.013 s | Same block at column 72 |
| Two `T` writes for `HI` and `OK` / one `E` with those absent keys | 1.982 s / 1.585 s | One request updates both rows (`E` also replaces the auxiliary pair) |
| 20 fixed DELs | 1.326 s | All 2,208 electrodes on one main row |
| `0200400S` without a read | 0.761 s | Keepalive contact without a display update |
| `0200400E02062323MM30` with a ready speech box | 2.386 s | Two text rows, train, minutes, and speech trigger |

#### Why a command can appear to fail

1. **Receive timeout.** `0944` allows 128 bytes including STX and ETX, leaving 118 text bytes after the eight-byte header. But `0253` abandons a frame on the second 8155 timer tick. One period is 205/150 s or 82 character times. At 73 text bytes, STX to ETX spans one period. Tests at different start times first hit the timeout at 74. **Aim for 72 text bytes or fewer.** The emulator cancels unanswered frames with EOT and retries at a different timer phase. It also retries missed enquiries.
2. **Acknowledged but never drawn.** The dispatcher (`09BE–09E4`) accepts `T`, `E`, `N`, `D`, `S`, and `L`. It sends ACK 1 before execution at `0A7D`. If a tick raises `BEC9` to 6 while waiting for EOT, `0A2D` abandons the wait. `--probe` reports this. Reading back the command cannot prove the display changed.
3. **Missing checksum.** The transmitter at `026E` stops at `17h` (ETB, end of transmission block), even if that's the BCC. Try `12000blTe` followed by `read`. The probe flags the incomplete reply, cancels, and continues. For `S` or `L`, changing an echoed header byte changes the BCC.
4. **Separate updates.** Each chain latches independently. Both-face text requires two renders. Even one `E` updates the upper row, lower row, and auxiliary pair in sequence.

## The switch test

Choose **F1 → Display → Self-test** or launch with `--diagnostics`. Toggle **Rear face** or pass `--side rear` to see the other output. **Return to service** exits. The separate `test` command in `--stdin` lights every segment and holds the image.

The emulator raises port `41` bit 7 on the first idle modem poll after boot. `05B3` branches to `0E87`, reads the switch again, and runs this sequence on an isolated controller instance.

| Simulated seconds | LCD activity |
| ---: | --- |
| 0.242–2.072 | Labels `3R`, `3V`, `2R`, `2V`, `1R`, and `1V` with the station address and `SKANDI.FNT` where it fits |
| 11.912–12.985 | Lights every electrode using 99 copies of glyph `7F` |
| 23.001 | Upper front row changes to `WD-Test:0` |
| 23.971 | CPU enters a tight loop at `0F1A`, waiting for the hardware watchdog timer to reset it |

The emulator holds the last images because the physical watchdog period is unknown. The jump at `0F1E` has no normal path from `0F1A`. Only the physical switch triggers this test. None of the six modem commands does.

## What else is in the dumps

The [controller photograph](http://sooda.dy.fi/2013/2/23/metrolaiturinayttojen-softa/files/edest.jpg) identifies the ib datentechnik EMC 85-28 card. Two small programmable ROMs in the [board inventory](http://sooda.dy.fi/2013/2/23/metrolaiturinayttojen-softa/) appear to select devices by pulling outputs low. The bytes and I/O instructions support this interpretation. Confirming the wiring needs a schematic or continuity check.

| Dump | Evidence |
| --- | --- |
| `program.bin` | Reset and station protocol through `0F20`, followed by `FF` across `0F21–3FFF`. The renderer starts at `4000`, with character tests and arithmetic support through `5C2C`, followed by `FF` across `5C2D–67FF`. `6800–7FFF` holds 256 SKANDI font entries of 24 bytes each |
| `eeprom32.bin` | First eight entries are `FE FE FE FE FD FD FB F7`, with the remaining entries `FF`. If the top three address bits index this table, it selects 32 KiB of program ROM, the RAM region, the 8 KiB text bank, and the top 8 KiB |
| `eeprom512.bin` | Indices `110–111`, `120–121`, `130–133`, and `140–145` select one output each for the station 8251, speech 8251, 8255, and 8155. Entry `0FF` shares the same `DF` output as the 8155 I/O range, and boot code at `03F9` clears 256 bytes at `FF00–FFFF`. Entries `0F7–0FE`, `170`, and `1F0–1FF` also select outputs, though no station operation uses port `70` |

The [8085 disassembly](https://github.com/sooda/metro_station_display/blob/e4ba2bc1bb4d9f6c5910b436d58ae7573ee4ccf2/program.lst) matches `program.bin`. Tracing the direct branches from reset reaches one command parser, one switch test, and the display routines. The division-by-zero, underflow, and overflow strings near `5BDC` belong to the arithmetic support routines. There is no hidden second station application, wall-clock command, or independent animation program in that code path.

Run `cargo test --locked firmware_tests` to [check the packet recipes](../src/machine/firmware_tests.rs) against latched LCD bits. The [probe](../src/machine/probe.rs) records port traffic, timing, and speech events. See also the [speech guide](speech.md) and [ROM overview](../roms/README.md).
