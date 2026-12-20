# Helsinki metro ROMs

These files match [Konsta "sooda" Hölttä's dumps](https://github.com/sooda/metro_station_display/tree/e4ba2bc1bb4d9f6c5910b436d58ae7573ee4ccf2) byte for byte and keep their original paths. Laiturinäyttö's [MIT License](../LICENSE) excludes them. The source gives no redistribution terms.

| File | Contents |
| --- | --- |
| `program.bin` | 8085 controller, SKANDI font, and train symbols |
| `textdata.bin` | Helsinki message EEPROM, version 004 |
| `gspbox/eprom1.bin`–`eprom5.bin` | GSP phrase table and six bilingual recordings |
| `gspbox/mcurom.bin` | [HD637A01X0P](http://sooda.dy.fi/2013/7/21/metrolaiturinayttojen-puhekone/) speech firmware, GSP-AS85 V2.14 |
| `eeprom32.bin`, `eeprom512.bin` | Probable memory and I/O address decoders |

See the [controller ROM map](../docs/firmware.md#what-else-is-in-the-dumps) and [speech EPROM layout](../docs/speech.md#eprom-layout) for memory addresses and data formats.

## Assembly 2013 demo

sooda's *[next train takes no passengers](https://www.pouet.net/prod.php?which=61659)* ([ZIP](http://sooda.dy.fi/bar/next_train_takes_no_passengers_by_sooda.zip), [hardware write-up](http://sooda.dy.fi/2013/8/24/assyjen-wildin-voitto-metronaytolla/)) is not bundled. Drop the ZIP onto the sign or pass the ZIP, `demo.hex`, or raw binary to `--demo`.

On Linux, convert `demo.hex` into the local data directory to run `--demo` without a path.

```sh
dir="${XDG_DATA_HOME:-$HOME/.local/share}/laiturinaytto"
mkdir -p "$dir"
objcopy -I ihex -O binary demo.hex "$dir/next_train_takes_no_passengers.bin"
```

### SHA-256 checksums

```text
2743161d57d02037f0f6c04b322a978beb80a6c6bd9483bb36ccba86a0b4a92d  demo.hex
cb5a6f80c6d47caf05f32fd2ed2bea72fdcdb24f9840ffc5577d3f6890661bf2  next_train_takes_no_passengers.bin
```
