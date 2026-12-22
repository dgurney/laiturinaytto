# Laiturinäyttö

Emulator of Helsinki's old two-line metro platform signs for desktop and web. The original Intel 8085 firmware drives the LCDs, and the GSP-AS85 speech firmware plays six bilingual announcements.

![Track 2 display showing a six-car train to Ruoholahti](docs/platform.png)

> [!NOTE]
> All code was written by AI, my part was driving the idea to completion.

## WebAssembly

With Rust 1.95+ and a POSIX shell, install the WebAssembly target and the version of `wasm-bindgen-cli` matching [Cargo.lock](Cargo.lock). Then build the static site.

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
./bundle-web.sh
```

Serve the contents of `target/web/` together at the site root or in any subdirectory. All assets use relative URLs. The build needs no backend, URL rewrites, or special headers. For a local test, run `python3 -m http.server --directory target/web` and open [localhost:8000](http://localhost:8000/).

Click or tap the sign to open the controls and enable sound. The sign fits the browser window, and settings are saved in local storage. Drop a PNG or the [Assembly demo](roms/README.md#assembly-2013-demo) onto the sign to load it locally. If the demo starts silently, click or tap the sign to enable sound at the current playback position. Clipboard buttons require HTTPS or localhost.

Select **Departures → HSL timetable** to show scheduled departures. Choose a station, platform, and either the bilingual or two-departure layout. The first use downloads HSL's regional timetable (about 80–90 MB) in a background worker. The browser caches just the metro timetable and refreshes it daily while selected. If a refresh fails, the sign keeps using the cached schedule for the dates it covers.

The web version cannot show live delays or cancellations because HSL's real-time feeds block cross-origin access. Now playing, desktop window controls, and command-line features are also desktop-only.

## Running on desktop

Requires Rust 1.95+, a C compiler, and OpenGL. The binary includes the [ROMs](roms/README.md). Only live HSL departures need network access.

- **macOS** requires Xcode Command Line Tools. Install CMake (`brew install cmake`) to build the app bundle, or SDL3 3.4+ and pkg-config (`brew install sdl3 pkgconf`) for the default Cargo build.
- **Linux** requires pkg-config and SDL3 3.4+ development files.
- **Windows** builds SDL3 from source with CMake.

On macOS or Linux, you can also build SDL3 from source with `cargo run --release --locked --features sdl3-from-source`. This requires CMake and, on Linux, [SDL's build dependencies](https://wiki.libsdl.org/SDL3/README-linux#build-dependencies).

On **macOS**, build a standalone app for your Mac.

```sh
./bundle-macos.sh
```

Open `target/release/Laiturinäyttö.app` in Finder or drag it to Applications. The script links SDL3 statically and signs the bundle ad hoc for local use.

On **Linux**, run this script to install or update Laiturinäyttö.

```sh
./install.sh
```

The script uses `cargo install` to put `laiturinaytto` in `~/.local/bin` and adds **Laiturinäyttö** to your application menu. It respects `CARGO_INSTALL_ROOT` and `XDG_DATA_HOME`.

You can also run the app from the checkout without installing it.

```sh
cargo run --release --locked
```

Click the sign or press `F1` for controls. Press `Esc` to hide them. Click the clock to adjust it, or drag the housing to move the window.

| Key | Action |
| --- | --- |
| `Space` | Pause/resume the departure loop, smooth scroll, or demo |
| `N` | Next departure |
| `A` | Play current announcement |
| `B` | Blank/restore LCDs |
| `+` / `-` | Resize window |
| `F11` | Toggle fullscreen |
| `Left` / `Right` | Seek 5s during demo playback |

## Modes

Press `F1` to choose a mode or pass a flag at launch. Command-line sessions use defaults and preserve your saved settings.

- **Departure loop** (default) cycles through your chosen stations and service messages. You can also play announcements, draw directly on the display, or drop a PNG onto the sign to convert it to 120 × 16.
- **[Original controller](#original-controller)** accepts station commands (`--packet`, `--modem-scroll`, or `--modem-image`) and runs the built-in self-test (`--diagnostics`).
- **Custom text** uses the original controller and its 600-baud modem for still text (`--text`), stepped scrolling, and a two-minute countdown.
- **Smooth scroll** (`--scroll`) simulates a modified sign that moves both rows at 12 columns per second. It shares your draft with **Custom text**. **Stop** freezes the text, **Resume** continues from that position, and **Restart** applies your draft from the beginning.
- **Live HSL departures** default to Kontula platform 2. Under **Departures → HSL metro**, choose a station and a departure platform. The track decal follows your selection. Choose a bilingual display (`--live`) or two departures in Finnish (`--live-two`). HSL's GTFS and GTFS-RT feeds need no API key. The app downloads about 88 MB on first use and caches the whole metro timetable daily.
- **Now playing** (`--now-playing`, macOS and Linux) shows the title and artist, with elapsed time and duration on the minutes panel when available. Under **Departures → Now playing → Player**, **Automatic** prefers a playing app over a paused one and keeps the current app on a tie. Choose a specific player to follow it even when paused. If it disconnects, the sign stays blank until the same player returns.
- **Assembly 2013 demo** (`--demo FILE`) plays sooda's *[next train takes no passengers](https://www.pouet.net/prod.php?which=61659)*. Drop the release ZIP onto the sign or [load the ZIP, `demo.hex`, or converted binary](roms/README.md#assembly-2013-demo).

Both text modes leave the departure loop untouched. **Return to service** resumes the selected loop, HSL feed, or media player, even after switching between text modes. Text saved in older loops is available under **Copy from**. If the old loop contained only text, the app uses the default service message.

## CLI and scripting

Run with `--help` for all flags and `--stdin` commands. Direct display flags skip the 10.26-second boot sequence.

```sh
target/release/laiturinaytto --live "Itäkeskus 1"
target/release/laiturinaytto --live-two "Aalto-yliopisto 2"
target/release/laiturinaytto --clock 10:38 --show "23 2:30 4"
target/release/laiturinaytto --text "Hyvää päivää!|God dag!"
target/release/laiturinaytto --scroll "Seuraava juna ei ota matkustajia|Nästa tåg tar inga passagerare"
target/release/laiturinaytto --export-audio ./announcements
```

`--stdin` reads one command per line. This example shows a countdown and plays the Vuosaari announcement after five seconds.

```sh
{
    echo 'clock 18:25'
    echo 'show 26 1:15 6'
    sleep 5
    echo 'say VS'
} | target/release/laiturinaytto --stdin
```

- `live [STOP]` and `live-two [STOP]` accept a station and platform (`Kontula 2`), HSL stop code (`H0044`), or stop ID (`1473602`). Omit the stop to return to Kontula platform 2. HSL groups metro departures by direction, so the sign uses platform 1 for eastbound trains and 2 for westbound trains. Only stops with departures are selectable.
- `now-playing PLAYER` follows the player shown in the picker. Omit `PLAYER` to return to automatic selection. The same names work at launch with `--now-playing PLAYER`.
  - On **macOS**, use the app’s bundle ID, such as `now-playing com.apple.Music`. Players must report playback to macOS. Laiturinäyttö uses the system’s `osascript` to read the private MediaRemote framework, which can change with macOS updates.
  - On **Linux**, use an MPRIS name such as `now-playing audacious` or `now-playing org.mpris.MediaPlayer2.audacious`. The original `mpris` command and `--mpris` flag still work.
- `show NUMBER [MIN:SEC [TRAIN]]` selects a station (`11`–`26`, plus `01` for Ruoholahti) or service message (`03`–`08`). Use `0` to hide the train, `1`–`3` for two cars (left, centre, right), `4`–`5` for four cars (left, right), or `6` for six cars.
- `say CODE` plays `RL` (Ruoholahti), `KP` (Kamppi), `IK` (Itäkeskus), `MM` (Mellunmäki), `VS` (Vuosaari), or `S1` (no passengers).
- `frame BITS` takes 5,520 unpadded bits in three groups of 96, 96, and 48 columns (upper, lower, auxiliary). In each group, send 12 upper bits per column right to left, then 11 lower bits per column left to right, least significant bit first.

## Original controller

Open **F1 → Display → Serial console** to watch the sign’s two serial ports and send commands. The console opens in a separate desktop window or over the sign on the web. Choose **Examples** to fill the input, edit it if you like, then press **Enter** or **Send**.

| Port | Try |
| --- | --- |
| **Modem** | In **Write text**, pick a row, type `Helsinki`, and press **Enter**. Try **Departure** to choose a destination, minutes, train, and announcement. Click **Read status** or **Last departure** and look for **Modem reply** in the log. |
| **Speech** | Send `RL KP.` to play two announcements. Send `@E+.@A-.A` to open the [speech directory](docs/speech.md#using-the-directory), then `K` to list entries starting at KP. Click **Send Esc** before sending another phrase. |

**Modem** previews the [packet](docs/firmware.md) as you change the controls. Click **Send** to transmit it to the original controller at 600 baud. **Edit raw** opens the generated packet for manual changes. You can also choose **Raw packet** and type the body without the `packet` prefix. **Return to service** in the controls resumes the selected program.

Use **Clear rows** to blank a row or the whole sign. **Store message** saves one row at a time for this session. In **Departure**, choose **Upper ID** and **Lower ID** independently. Each dropdown shows the latest text stored for that row and ID. Storing a message selects its ID for that row only. Use `00` to leave a row blank. For example, set **Upper ID** to `50` and **Lower ID** to `00` to show only the upper text stored under `50`.

**Speech** sends ASCII directly to a separate speech unit without changing the display. It shares a session with `--gsp`. Spaces matter, and **Send** adds no line ending. While the unit speaks, the console shows the time remaining and marks dropped input **Ignored (busy)**. Wait for playback to finish or use **Audio → Stop** before sending another command. **Host** marks direct speech traffic, including previews from **Audio** and `say`.

The log keeps the last 512 lines even while closed. **Text** and **Hex** change how the log appears and how **Copy all** formats it. Try **Display → Boot** to see the display send `@E+.` and read `\r` from its speech unit. Both links are simulated. The emulator never opens a physical serial port.

| F1 tab | What to try |
| --- | --- |
| **Custom text** | **Show text** sends the top row, then the bottom row, and clears the minutes and train. **24 columns** and **6 columns** scroll only the top line. **2 min countdown** adds a timer and train. |
| **Pixels** | **Modem → Send** approximates a [picture with three text commands](docs/firmware.md#pictures-over-the-modem). **Copy packets** puts them on the clipboard. The CLI equivalents are `--modem-image FILE.png` and `--encode-image FILE.png`. |
| **Display** | **Wait for modem** sends a clear command at 600 baud. Once the transfer finishes, a timer above the LCDs counts up until the firmware shows its [idle message](docs/firmware.md#changing-the-idle-screen) after about 2½–3 minutes. **Return to service** resumes the selected program. **Self-test** runs the hardware checks. Use **Rear face** to inspect the other output. |
| **Audio** | In the departure loop, **Auto announce** includes the phrase in the station command. The sign announces when it processes the departure and repeats about every 30 simulated seconds. **Play all** reads the directory alphabetically. **ROM cycle** plays each recording twice in storage order. |

```sh
sign=target/release/laiturinaytto
"$sign" --packet '22000blTSTATIC LOWER ROW' --modem-scroll 'HELSINKI METRO   SKANDI TEST'
"$sign" --modem-scroll-fine 'Café Helsinki     metro'
"$sign" --diagnostics --side rear
```

Use `packet BODY` to write text (`T`), clear rows (`N`), recall a departure (`E`), or store a message (`D`). The emulator adds the address, framing, and checksum. To get a reply, select status (`S`) or the saved departure (`L`), then send `read`.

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

Expect `02004OO` and `0200400L02062323MM30`. The second reply still contains the original two minutes.

Try `--gsp 'IK KP MM.'` to queue three announcements. The [speech guide](docs/speech.md) covers direct commands, standalone programs, and replacement speech data.

## Emulation notes

[x80-core](https://crates.io/crates/x80-core) runs the original 8085 firmware at 3.072 MHz. The emulator models the 8155 timer (150 Hz), the station link (600 baud, 7E1), and both faces' shift registers and row latches.

A second serial port (9,600 baud, 8N1) connects the optional speech unit. [mc6801-core](https://crates.io/crates/mc6801-core) runs its Hitachi firmware. The app decodes the 8 kHz µ-law output. The [departure loop](docs/speech.md#departure-loop) sends speech codes over the modem to the display controller. Only `--export-audio` extracts clips directly from the five speech EPROMs.

In **Now playing**, long titles and artist names scroll in overlapping steps. While the timer runs, each line stays on its opening words for 30 seconds between passes. Text and time share the same 600-baud link. Sending `0:05` and `4:00` together in the ROM’s narrow, centred digits takes about 1.13 seconds, so the timer can still skip seconds, especially when text moves.

The Assembly 2013 demo runs sooda's Teensy++ 2.0 firmware on [avr8rs](https://crates.io/crates/avr8rs) with SPI LCD output and PWM audio.

Hardware details, ROM dumps, and startup traces come from Konsta "sooda" Hölttä's [metro_station_display](https://github.com/sooda/metro_station_display) repository and write-ups ([LCD & fonts](http://sooda.dy.fi/2013/4/6/metronayton-fontit-ja-lcd-vayla/), [electrode mapping](http://sooda.dy.fi/2013/8/19/metro-station-display-reverse-engineering/), [startup capture](http://sooda.dy.fi/2013/3/3/lisaa-metronayttojen-ohjauksesta/), [speech unit](http://sooda.dy.fi/2013/7/22/metrolaituripuhekone-puhuu/)).

The housing and clock are based on a [Vuosaari station photograph](https://www.toinenlinja.fi/fi/00957) and a photo of the surviving display at Ruoholahti. The track decal sits below the LCDs at the end opposite the clock. A [2010 photo of Hakaniemi](https://commons.wikimedia.org/wiki/File:Hakaniemen_metroasema_3.jpg) shows both layouts side by side, and a [Rautatientori close-up](https://www.toinenlinja.fi/fi/01526) shows the lettering.

The original metro signage used [Haas Helvetica](https://kaupunkiliikenne.fi/content/uploads/2026/01/Rautatientorin-metroasema-haastattelut-saavutettava.pdf#page=18). The [decal artwork](tools/decals.sh) uses [TeX Gyre Heros](https://ctan.org/pkg/tex-gyre-heros) with heavier strokes, adjusted spacing, and a smaller ring over the å. The LCD lettering comes from the original ROMs.

## Tests

```sh
cargo test --locked
```

To include the demo firmware and live HSL feeds, run these tests separately.

```sh
LAITURINAYTTO_DEMO=/path/to/demo.hex cargo test --release --locked demo:: -- --include-ignored
cargo test --release --locked hsl_feeds -- --ignored
```

## License

Code and documentation are licensed under the [MIT License](LICENSE). This excludes the [metro ROMs](roms/README.md) (firmware, fonts, symbols, and recordings), whose source gives no redistribution terms. The Assembly 2013 demo is distributed separately by sooda.

Timetables and live data © [HSL](https://www.hsl.fi/en/opendata), [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Data is filtered, combined, formatted, and rounded down to whole minutes.
