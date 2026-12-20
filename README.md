# Laiturinäyttö

Desktop emulator of Helsinki's old two-line metro platform signs. The original Intel 8085 firmware drives the LCDs, and the speech EPROMs provide six bilingual announcements.

![Track 2 display showing a six-car train to Ruoholahti](docs/platform.png)

> [!NOTE]
> All code was written by AI, my part was driving the idea to completion.

## Running

Requires Rust 1.95+, a C compiler, and OpenGL. The [ROMs](roms/README.md) are compiled into the binary; only live HSL departures need network access.

```sh
cargo run --release --locked
```

Click the sign or press `F1` for controls (`Esc` hides them), click the clock for clock settings, or drag the housing to move the window.

| Key | Action |
| --- | --- |
| `Space` | Pause/resume countdown or demo |
| `N` | Next departure |
| `A` | Play current announcement |
| `B` | Blank/restore LCDs |
| `+` / `-` | Resize window |
| `F11` | Toggle fullscreen |
| `Left` / `Right` | Seek 5s during demo playback |

## Modes

Switch modes from the `F1` controls or pass a flag on launch (CLI sessions use defaults without overwriting saved UI settings):

- **Departure loop** (default): station/service loop, custom or scrolling text, announcements, and a pixel editor (drop a PNG onto the sign to convert it to 120×16).
- **Live HSL departures** (`--live`, `--live-two`): westbound trains at Kontula platform 2 (H0044, stop `1473602`) from HSL's GTFS schedule and GTFS-RT feeds, in bilingual or two-departure Finnish layout. No API key needed; the first run downloads ~88 MB and caches Kontula trips daily.
- **Now playing** (`--mpris`, Linux): tracks the active MPRIS player over D-Bus.
- **Assembly 2013 demo** (`--demo FILE`): plays sooda's *[next train takes no passengers](https://www.pouet.net/prod.php?which=61659)*. Drop the release ZIP onto the sign, or pass the ZIP, `demo.hex`, or converted binary ([details](roms/README.md#assembly-2013-demo)).

## CLI and scripting

Run with `--help` for all flags and `--stdin` commands. Direct display flags skip the ~15s boot sequence.

```sh
target/release/laiturinaytto --clock 10:38 --show "23 2:30 4"
target/release/laiturinaytto --text "Hyvää päivää!|God dag!"
target/release/laiturinaytto --scroll "Seuraava juna ei ota matkustajia|Nästa tåg tar inga passagerare"
target/release/laiturinaytto --export-audio ./announcements
```

`--stdin` reads one command per line (`show`, `text`, `scroll`, `say`, `clock`, `image`, `packet`, `frame`, `live`, `live-two`, `mpris`, `loop`, `demo`, `quit`, etc.):

```sh
{
    echo 'clock 18:25'
    echo 'show 26 1:15 6'
    sleep 5
    echo 'say VS'
} | target/release/laiturinaytto --stdin
```

- `show NUMBER [MIN:SEC [TRAIN]]`: stations `11`–`26`, service messages `03`–`08` (`01` is also Ruoholahti). Train symbols: `0` hidden, `1`–`3` two-car (left/centre/right), `4`–`5` four-car (left/right), `6` six-car.
- `say CODE`: `RL` (Ruoholahti), `KP` (Kamppi), `IK` (Itäkeskus), `MM` (Mellunmäki), `VS` (Vuosaari), `S1` (no passengers).
- `packet BODY`: sends a 7-bit `N` (clear), `T` (text), `E` (recall record/train/audio), or `D` (temporary EEPROM write) command to the 8085 at 600 baud; address, framing, and checksum are added automatically. Example: `packet 0200400E02062323MM30` (2 min, 6-car train, record 23, `MM30` announcement).
- `frame BITS`: 5,520 unpadded bits (96 upper-row columns, 96 lower-row columns, 48 auxiliary columns; per group, 12 upper bits right-to-left then 11 lower bits left-to-right, LSB first).

## Emulation notes

The display controller runs the original 8085 firmware at 3.072 MHz via [x80-core](https://crates.io/crates/x80-core), modeling the 8155 timer (150 Hz), 600 baud 7E1 station link, shift registers, and row latches. The speech unit is emulated at command level (9600 baud 8N1), decoding bit-reversed 8 kHz µ-law phrases from the five speech EPROMs rather than running the HD63A01 MCU. The Assembly 2013 demo runs sooda's Teensy++ 2.0 firmware on [avr8rs](https://crates.io/crates/avr8rs) with SPI LCD output and PWM audio.

Hardware details, ROM dumps, and startup traces come from Konsta "sooda" Hölttä's [metro_station_display](https://github.com/sooda/metro_station_display) repository and write-ups ([LCD & fonts](http://sooda.dy.fi/2013/4/6/metronayton-fontit-ja-lcd-vayla/), [electrode mapping](http://sooda.dy.fi/2013/8/19/metro-station-display-reverse-engineering/), [startup capture](http://sooda.dy.fi/2013/3/3/lisaa-metronayttojen-ohjauksesta/), [speech unit](http://sooda.dy.fi/2013/7/22/metrolaituripuhekone-puhuu/)).

The housing and clock are based on a [Vuosaari station photograph](https://www.toinenlinja.fi/fi/00957) and a photo of the surviving display at Ruoholahti. The track decal sits below the LCDs at the end opposite the clock. A [2010 photo of Hakaniemi](https://commons.wikimedia.org/wiki/File:Hakaniemen_metroasema_3.jpg) shows both layouts side by side, and a [Rautatientori close-up](https://www.toinenlinja.fi/fi/01526) shows the lettering.

The original metro signage used [Haas Helvetica](https://kaupunkiliikenne.fi/content/uploads/2026/01/Rautatientorin-metroasema-haastattelut-saavutettava.pdf#page=18). The [decal artwork](tools/decals.sh) uses [TeX Gyre Heros](https://ctan.org/pkg/tex-gyre-heros) with heavier strokes, adjusted spacing, and a smaller ring over the å. The LCD lettering comes from the original ROMs.

## Tests

```sh
cargo test --locked
```

Ignored tests for the demo firmware and live HSL feeds:

```sh
LAITURINAYTTO_DEMO=/path/to/demo.hex cargo test --release --locked demo:: -- --include-ignored
cargo test --release --locked hsl_feeds -- --ignored
```

## License

Code and documentation are licensed under the [MIT License](LICENSE). This excludes the [metro ROMs](roms/README.md) (firmware, fonts, symbols, and recordings), whose source gives no redistribution terms. The Assembly 2013 demo is distributed separately by sooda.

Timetables and live data © [HSL](https://www.hsl.fi/en/opendata), [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Data is filtered, combined, formatted, and rounded down to whole minutes.
