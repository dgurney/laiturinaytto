# Laiturinäyttö

Laiturinäyttö emulates Helsinki's old two-line metro platform signs for desktop and the web. The original Intel 8085 firmware drives the LCDs, and the GSP-AS85 speech firmware plays six bilingual announcements.

![Track 2 display showing a six-car train to Ruoholahti](docs/platform.png)

> [!NOTE]
> All code was written by AI. My part was driving the idea to completion.

## Getting started

### Desktop

You’ll need Rust 1.95+, a C compiler, and OpenGL. The binary includes the [ROMs](roms/README.md). Only live HSL departures need network access.

- **macOS** requires Xcode Command Line Tools. Install CMake (`brew install cmake`) to build the standalone app bundle, or SDL3 3.4+ and pkg-config (`brew install sdl3 pkgconf`) for the default Cargo build.
- **Linux** requires pkg-config and SDL3 3.4+ development files.
- **Windows** builds SDL3 from source with CMake.

On macOS or Linux, you can also build SDL3 from source with `cargo run --release --locked --features sdl3-from-source`. That option requires CMake and, on Linux, [SDL's build dependencies](https://wiki.libsdl.org/SDL3/README-linux#build-dependencies).

Run directly from a checkout.

```sh
cargo run --release --locked
```

On **macOS**, the bundle script creates `target/release/Laiturinäyttö.app` with statically linked SDL3 and an ad hoc signature. Open it in Finder or drag it to Applications.

```sh
./bundle-macos.sh
```

On **Linux**, the installer uses `cargo install` to install or update `~/.local/bin/laiturinaytto` and adds it to the application menu. It respects `CARGO_INSTALL_ROOT` and `XDG_DATA_HOME`.

```sh
./install.sh
```

### WebAssembly

With Rust 1.95+ and a POSIX shell, install the WebAssembly target and the version of `wasm-bindgen-cli` matching [Cargo.lock](Cargo.lock), then build the static site.

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
./bundle-web.sh
```

Serve `target/web/` at any path. All asset URLs are relative. No backend, URL rewrites, or special headers are needed. To try it locally, run `python3 -m http.server --directory target/web` and open [localhost:8000](http://localhost:8000/).

The sign fits the browser window and saves settings locally. Click or tap to enable sound, even during demo playback. Clipboard buttons require HTTPS or localhost.

Now playing, window controls, and command-line features require the desktop build.

## Controls and shortcuts

Click or tap the sign to open the controls. `F1` toggles them and `Esc` hides them. Click the clock to adjust it. On desktop, drag the housing to move the window.

| Key | Action |
| --- | --- |
| `Space` | Pause or resume the departure loop, smooth scroll, or demo |
| `N` | Next departure |
| `A` | Play current announcement |
| `B` | Blank or restore the LCDs |
| `+` / `-` | Resize window (desktop) |
| `F11` | Toggle fullscreen (desktop) |
| `Left` / `Right` | Seek 5 seconds during demo playback |

## Modes

Choose a mode in the controls or at launch. Command-line sessions use defaults and preserve your saved settings.

- **Departure loop** (default) cycles through your chosen stations and service messages. You can play announcements, draw directly on the display, or drop a PNG onto the sign to convert it to 120 × 16.
- **HSL departures** start at Kontula platform 2. Choose a station and platform under **Departures → HSL metro** on desktop or **Departures → HSL timetable** on the web. The track decal follows your selection. Choose a bilingual display (`--live`) or two departures in Finnish (`--live-two`).
- **Custom text** drives the original controller over its 600-baud modem for still text (`--text`), stepped top-row scrolling, and a two-minute countdown.
- **Smooth scroll** (`--scroll`) simulates a modified sign that moves both rows at 12 columns per second. It shares your draft with **Custom text**. **Stop** freezes the text, **Resume** continues from that position, and **Restart** applies your draft from the beginning.
- **Now playing** (`--now-playing`, macOS and Linux) shows the title and artist. The minutes panel shows elapsed time and duration when available. Under **Departures → Now playing → Player**, **Automatic** prefers a playing app and keeps the current one on a tie. Pick a player to follow it even when paused. If it disconnects, the sign stays blank until it returns.
- **[Original controller](#original-controller)** accepts station commands (`--packet`, `--modem-scroll`, `--modem-scroll-fine`, or `--modem-image`) and runs a self-test (`--diagnostics`). Use `--gsp` to talk directly to the speech unit.
- **Assembly 2013 demo** (`--demo FILE`) plays sooda’s *[next train takes no passengers](https://www.pouet.net/prod.php?which=61659)*. Drop the release ZIP onto the sign or [load `demo.hex` or a converted binary](roms/README.md#assembly-2013-demo).

Both text modes preserve your loop. **Return to service** resumes the loop, HSL feed, or media player after using a text mode or the modem. Use **Copy from** to recover text from older loops. Text-only loops fall back to the default service message.

**HSL data.** The first download is about 80–90 MB and runs in a background worker on the web. The app caches the metro timetable and refreshes it daily while selected. If a refresh fails, the cached dates still work. HSL’s GTFS and GTFS-RT feeds need no API key. Browsers can only show scheduled departures because the real-time feeds block cross-origin access.

## CLI and scripting

Run `laiturinaytto --help` for the full list of launch flags and `--stdin` commands. Direct display flags skip the 10.26-second boot sequence.

```sh
target/release/laiturinaytto --live "Itäkeskus 1"
target/release/laiturinaytto --live-two "Aalto-yliopisto 2"
target/release/laiturinaytto --clock 10:38 --show "23 2:30 4"
target/release/laiturinaytto --text "Hyvää päivää!|God dag!"
target/release/laiturinaytto --scroll "Seuraava juna ei ota matkustajia|Nästa tåg tar inga passagerare"
target/release/laiturinaytto --export-audio ./announcements
```

Pass `--stdin` to read one command per line. This example starts a countdown and plays the Vuosaari announcement after five seconds.

```sh
{
    echo 'clock 18:25'
    echo 'show 26 1:15 6'
    sleep 5
    echo 'say VS'
} | target/release/laiturinaytto --stdin
```

- `live [STOP]` and `live-two [STOP]` accept a station and platform (`Kontula 2`), stop code (`H0044`), or stop ID (`1473602`). Omit `STOP` for Kontula platform 2. Platform 1 is eastbound and 2 westbound. Only stops with departures are selectable.
- `now-playing [PLAYER]` follows a specific player. Omit `PLAYER` for automatic selection. The same names work with `--now-playing`.
  - On **macOS**, pass the app's bundle ID, such as `now-playing com.apple.Music`. Players must report playback to macOS. Laiturinäyttö uses `osascript` to read the private MediaRemote framework, which can change with macOS updates.
  - On **Linux**, pass an MPRIS name such as `now-playing audacious` or `now-playing org.mpris.MediaPlayer2.audacious`. The older `mpris` command and `--mpris` flag still work.
- `show NUMBER [MIN:SEC [TRAIN]]` selects a station (`11`–`26`, plus `01` for Ruoholahti) or a service message (`03`–`08`). Use `0` to hide the train, `1`–`3` for two cars (left, centre, and right), `4`–`5` for four cars (left and right), or `6` for six cars.
- `say CODE` plays `RL` (Ruoholahti), `KP` (Kamppi), `IK` (Itäkeskus), `MM` (Mellunmäki), `VS` (Vuosaari), or `S1` (no passengers).
- `frame BITS` takes 5,520 unpadded bits in three groups of 96, 96, and 48 columns (upper, lower, and auxiliary). In each group, send 12 upper bits per column right to left, then 11 lower bits per column left to right, least significant bit first.

## Original controller

### Serial console

Open **F1 → Display → Serial console** in a separate desktop window or over the sign on the web. Both ports are simulated. Choose **Examples**, edit the command, and press **Enter** or **Send**.

| Port | Try |
| --- | --- |
| **Modem** | In **Write text**, pick a row, type `Helsinki`, and press **Enter**. In **Departure**, choose a destination, minutes, train, and announcement. Click **Read status** or **Last departure** and look for **Modem reply** in the log. |
| **Speech** | Send `RL KP.` to play two announcements. Send `@E+.@A-.A` to open the [speech directory](docs/speech.md#using-the-directory), then `K` to list entries starting at KP. Click **Send Esc** before sending another phrase. |

**Modem** previews the [packet](docs/firmware.md) before you **Send** it at 600 baud. **Edit raw** opens the preview for editing. In **Raw packet**, enter the body without the `packet` prefix.

- **Clear rows** blanks a single row or the whole sign.
- **Store message** saves one row for this session and selects its ID for that row in **Departure**.
- **Departure** shows the latest stored text for each **Upper ID** and **Lower ID**. Choose them independently. Use `00` for a blank row. For example, `50` / `00` shows only the upper text stored under `50`.

**Speech** sends ASCII directly to the speech unit and shares a session with `--gsp`. The display stays unchanged. Spaces matter. **Send** adds no line ending. During playback, the console shows the time remaining and marks dropped input **Ignored (busy)**. Wait or click **Audio → Stop** before sending another command. **Host** marks direct traffic, including **Audio** previews and `say`.

The log keeps the last 512 lines even while closed. **Text** highlights commands and shows their details. For example, `1B00450DTapiolaan` appears as **D  Store message 50 · Upper row · “Tapiolaan”**. Hover over a decoded line to see the original bytes. **Copy all** includes both. **Hex** shows and copies just the direction and hexadecimal bytes.

### Controller tools in the F1 panel

| Tab | What to try |
| --- | --- |
| **Custom text** | **Show text** sends the top row, then the bottom row, and clears the minutes and train. **24 columns** and **6 columns** scroll only the top row. **2 min countdown** adds a timer and a six-car train. |
| **Pixels** | **Modem → Send** approximates a [picture with three text commands](docs/firmware.md#pictures-over-the-modem), and **Copy packets** puts them on the clipboard. The CLI equivalents are `--modem-image FILE.png` and `--encode-image FILE.png`. |
| **Display** | **Wait for modem** clears the sign at 600 baud and counts up above the LCDs until the firmware shows its [idle message](docs/firmware.md#changing-the-idle-screen) after about 2½–3 minutes. **Self-test** runs the hardware checks, and **Rear face** inspects the other output. |
| **Audio** | In the departure loop, **Auto announce** includes the phrase in the station command so the sign announces on update and repeats about every 30 simulated seconds. **Play all** reads the directory alphabetically, and **ROM cycle** plays each recording twice in storage order. |

### Raw packets and `--probe`

```sh
sign=target/release/laiturinaytto
"$sign" --packet '22000blTSTATIC LOWER ROW' --modem-scroll 'HELSINKI METRO   SKANDI TEST'
"$sign" --modem-scroll-fine 'Café Helsinki     metro'
"$sign" --diagnostics --side rear
```

Use `packet BODY` to write text (`T`), clear rows (`N`), recall a departure (`E`), or store a message (`D`). The emulator adds the address, framing, and checksum. To read a reply, select status (`S`) or the saved departure (`L`), then send `read`.

`--probe` runs without a window or sound device. This example starts a two-minute countdown, reads status, advances 61 simulated seconds, and retrieves the original departure.

```sh
target/release/laiturinaytto --probe <<'EOF'
packet 0200400E02062323MM30
packet 0200400S
read
wait 61
packet 0200400L
read
EOF
```

Expect `02004OO` and `0200400L02062323MM30`. The second reply still shows the original two minutes.

Try `--gsp 'IK KP MM.'` to queue three announcements. The [speech guide](docs/speech.md) covers direct commands, standalone boot programs, and replacement speech data.

## Emulation notes and references

- **Display controller** runs the original 8085 firmware at 3.072 MHz on [x80-core](https://crates.io/crates/x80-core). It models the 8155 timer (150 Hz), the 600-baud 7E1 station link, and both faces' shift registers and row latches.
- **Speech unit** connects over a second serial port (9,600 baud, 8N1) and runs its Hitachi firmware on [mc6801-core](https://crates.io/crates/mc6801-core), decoding the 8 kHz µ-law output. The [departure loop](docs/speech.md#departure-loop) sends speech codes over the modem to the display controller. Only `--export-audio` extracts clips directly from the five speech EPROMs.
- **Now playing** scrolls long titles and artist names in overlapping steps. While the timer runs, each line holds its opening words for 30 seconds between passes. Text and time share the 600-baud link. Sending `0:05` and `4:00` together takes about 1.13 seconds, so the timer can skip seconds, especially during scrolling.
- **Assembly 2013 demo** runs sooda's Teensy++ 2.0 firmware on [avr8rs](https://crates.io/crates/avr8rs) with SPI LCD output and PWM audio.

Hardware details, ROM dumps, and startup traces come from Konsta "sooda" Hölttä's [metro_station_display](https://github.com/sooda/metro_station_display) repository and write-ups on [LCD and fonts](http://sooda.dy.fi/2013/4/6/metronayton-fontit-ja-lcd-vayla/), [electrode mapping](http://sooda.dy.fi/2013/8/19/metro-station-display-reverse-engineering/), [startup capture](http://sooda.dy.fi/2013/3/3/lisaa-metronayttojen-ohjauksesta/), and the [speech unit](http://sooda.dy.fi/2013/7/22/metrolaituripuhekone-puhuu/).

The housing and clock are based on a [Vuosaari station photograph](https://www.toinenlinja.fi/fi/00957) and a photo of the surviving display at Ruoholahti. The track decal sits below the LCDs at the end opposite the clock. A [2010 photo of Hakaniemi](https://commons.wikimedia.org/wiki/File:Hakaniemen_metroasema_3.jpg) shows both layouts side by side, and a [Rautatientori close-up](https://www.toinenlinja.fi/fi/01526) shows the lettering.

The original metro signage used [Haas Helvetica](https://kaupunkiliikenne.fi/content/uploads/2026/01/Rautatientorin-metroasema-haastattelut-saavutettava.pdf#page=18). The [decal artwork](tools/decals.sh) uses [TeX Gyre Heros](https://ctan.org/pkg/tex-gyre-heros) with heavier strokes, adjusted spacing, and a smaller ring over the å. The LCD lettering comes from the original ROMs.

## Tests

```sh
cargo test --locked
```

Run the demo firmware and live HSL feed tests separately.

```sh
LAITURINAYTTO_DEMO=/path/to/demo.hex cargo test --release --locked demo:: -- --include-ignored
cargo test --release --locked hsl_feeds -- --ignored
```

## License

Code and documentation are licensed under the [MIT License](LICENSE). This excludes the [metro ROMs](roms/README.md) (firmware, fonts, symbols, and recordings), whose source gives no redistribution terms. The Assembly 2013 demo is distributed separately by sooda.

Timetables and live data © [HSL](https://www.hsl.fi/en/opendata), [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Data is filtered, combined, formatted, and rounded down to whole minutes.
