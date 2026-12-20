# Helsinki metro ROMs

Byte-for-byte copies of [Konsta "sooda" Hölttä's dumps](https://github.com/sooda/metro_station_display/tree/e4ba2bc1bb4d9f6c5910b436d58ae7573ee4ccf2), keeping their original paths. These files are excluded from Laiturinäyttö's [MIT License](../LICENSE); the upstream source gives no redistribution terms.

| File | Contents |
| --- | --- |
| `program.bin` | 8085 controller, SKANDI font, and train symbols |
| `textdata.bin` | Helsinki message EEPROM, version 004 |
| `gspbox/eprom1.bin`–`eprom5.bin` | GSP phrase table and six bilingual recordings |
| `gspbox/mcurom.bin` | HD63A01 speech firmware |
| `eeprom32.bin`, `eeprom512.bin` | Additional reference dumps |

## Assembly 2013 demo

sooda's *[next train takes no passengers](https://www.pouet.net/prod.php?which=61659)* ([ZIP](http://sooda.dy.fi/bar/next_train_takes_no_passengers_by_sooda.zip), [hardware write-up](http://sooda.dy.fi/2013/8/24/assyjen-wildin-voitto-metronaytolla/)) is not bundled. Drop the ZIP onto the sign or pass the ZIP, `demo.hex`, or raw binary to `--demo`.

To let `--demo` run without a path argument on Linux, convert `demo.hex` into the local data directory:

```sh
dir="${XDG_DATA_HOME:-$HOME/.local/share}/laiturinaytto"
mkdir -p "$dir"
objcopy -I ihex -O binary demo.hex "$dir/next_train_takes_no_passengers.bin"
```

Expected SHA-256 checksums:

- `demo.hex`: `2743161d57d02037f0f6c04b322a978beb80a6c6bd9483bb36ccba86a0b4a92d`
- `next_train_takes_no_passengers.bin`: `cb5a6f80c6d47caf05f32fd2ed2bea72fdcdb24f9840ffc5577d3f6890661bf2`
