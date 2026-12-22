//! Exercises of the unmodified ROMs, including handshake and LCD shift time.
use super::*;

fn write(sign: &mut Machine, body: &str) {
    sign.send(Packet::parse(body).unwrap());
}

fn read(sign: &mut Machine) -> Vec<u8> {
    sign.send(Packet::Read);
    sign.take_reply().unwrap().unwrap()
}

fn seconds(sign: &Machine) -> f64 {
    sign.board.cycles as f64 / CPU_HZ as f64
}

#[test]
fn offscreen_scroll_tiles_match_the_controller() {
    for font in ['0', 'n', 's', 'b'] {
        for text in [
            "Tervetuloa ",
            "Café ÅÄÖ",
            "WWW/-HELLO",
            "éé 123",
            "A\tB",
            "",
        ] {
            let tile = Machine::scroll_tile(text, font);
            for row in 0..2 {
                assert_eq!(
                    tile,
                    Machine::boot().text(row, text, font, 'l'),
                    "{font} {text}"
                );
            }
        }
    }
}

#[test]
fn accent_spacing_preserves_the_glyph_and_raw_packets() {
    let mut sign = Machine::boot();
    let plain = sign.text(1, " Cecile Corbel", '0', 'l');
    let corrected = sign.text(1, " Cécile Corbel", '0', 'l');
    let mut expected = plain;
    expected[8] |= 0xb8; // Acute accent in the middle column of the first e.
    assert_eq!(corrected, expected);
    write(&mut sign, "220000lT C`cile Corbel");
    assert_ne!(sign.display().lines[1], corrected);
    write(&mut sign, "220000lT C`\x19cile Corbel");
    assert_eq!(sign.display().lines[1], corrected);
    sign.send(Packet::record(50, 1, " Cécile Corbel"));
    assert_eq!(sign.departure(50, 0, 0).lines[1], corrected);
}

#[test]
fn accent_spacing_matches_e_with_every_printable_neighbour() {
    for font in ['0', 'n'] {
        for neighbour in (' '..='~').chain(['█']) {
            for pair in [format!("é{neighbour}"), format!("{neighbour}é")] {
                let mut sign = Machine::boot();
                let actual = sign.text(0, &pair, font, 'l');
                let plain = sign.text(0, &pair.replace('é', "e"), font, 'l');
                assert_eq!(
                    actual.map(|word| word != 0),
                    plain.map(|word| word != 0),
                    "{font} {pair}"
                );
            }
        }
    }
}

#[test]
fn accent_spacing_respects_the_selected_layout_and_explicit_controls() {
    for (font, text, expected) in [
        ('0', "céc", "c\x19`\x19c"),
        ('n', "Café", "Caf\x1a`"),
        ('s', "éc", "`\x19c"),
        ('s', "fé", "f`"),
        ('b', "céc", "c`c"),
        ('0', "éé", "``"),
        ('0', "é\x1ac\té\x19T", "`\x1ac\t`\x19T"),
        ('0', "écmmmmmmmmmmmmmmmmmm", "`cmmmmmmmmmmmmmmmmmm"),
    ] {
        let Packet::Write(body) = Packet::text(0, text, font, 'l') else {
            unreachable!()
        };
        assert_eq!(&body[8..], expected.as_bytes(), "{font} {text}");
    }
}

#[test]
fn status_and_last_departure_are_different_reads() {
    let mut unplugged = Machine::boot();
    write(&mut unplugged, "0200400S");
    assert_eq!(read(&mut unplugged), b"02004F0F0");
    assert_eq!(read(&mut unplugged), b"02004OF0");

    let mut sign = Machine::with_speech();
    write(&mut sign, "0200400S");
    assert_eq!(read(&mut sign), b"02004F0O");
    write(&mut sign, "0200400L");
    assert_eq!(read(&mut sign), b"0200400L0000000000");
    write(&mut sign, "0200400E02062323MM30");
    assert_eq!(read(&mut sign), b"0200400L02062323MM30");
    sign.advance(61.);
    write(&mut sign, "12000blTABC");
    assert_eq!(read(&mut sign), b"12000blLABC");
    write(&mut sign, "0200400N");
    assert_eq!(read(&mut sign), b"0200400L000000000000");
    write(&mut sign, "0200400L");
    assert_eq!(read(&mut sign), b"0200400L02062323MM30");
    assert_eq!(*sign.display(), Display::default());
}

#[test]
fn read_bcc_can_be_etx_but_the_transmitter_stops_at_etb() {
    let mut sign = Machine::boot();
    write(&mut sign, "12000blTq"); // Reply BCC 03h.
    assert_eq!(read(&mut sign), b"12000blLq");
    write(&mut sign, "12000blTe"); // Reply BCC 17h.
    sign.send(Packet::Read);
    assert!(sign.take_reply().unwrap().is_err());
    write(&mut sign, "0200400S");
    assert_eq!(read(&mut sign), b"02004OF0");
}

#[test]
fn station_recovers_from_an_enquiry_inside_a_raw_write() {
    for enquiry in [b"01\x05", b"00\x05"] {
        let mut body = b"12000blS\x03\x6d".to_vec(); // Early ETX and matching BCC.
        body.extend_from_slice(&[0; 14]); // Let the ROM finish ACK 1 before EOT.
        body.push(4);
        body.extend_from_slice(enquiry);
        let mut sign = Machine::boot();
        sign.transmit(Packet::Write(body));
        sign.advance_pending(2.);
        assert!(!sign.busy());
        assert_eq!(sign.take_reply(), None);
        assert_eq!(read(&mut sign), b"12004F0F0"); // The ROM accepted the short S.
        check_next_transfer(&mut sign);
    }
}

#[test]
fn aborted_and_rejected_frames_do_not_repeat_forever() {
    for body in [
        b"12000blS\x04".as_slice(), // Aborted by EOT.
        b"12000blS\x0401\x05",      // Aborted, then another write enquiry.
        b"12000blS\x03\x00",        // NAK for a bad BCC.
    ] {
        let mut sign = Machine::boot();
        sign.transmit(Packet::Write(body.to_vec()));
        check_next_transfer(&mut sign);
    }
}

fn check_next_transfer(sign: &mut Machine) {
    sign.transmit(Packet::parse("12000blTOK").unwrap());
    sign.transmit(Packet::Read);
    sign.advance_pending(4.);
    assert!(!sign.busy());
    assert_eq!(sign.take_reply(), Some(Ok(b"12000blLOK".to_vec())));
    assert_eq!(sign.take_reply(), None);
}

#[test]
fn station_link_carries_seven_bits_including_the_checksum() {
    let mut sign = Machine::boot();
    sign.transmit(Packet::Write(b"12000blT\xc1".to_vec()));
    sign.advance_pending(2.);
    assert!(!sign.busy());
    assert_eq!(read(&mut sign), b"12000blLA");
}

#[test]
fn a_blink_during_enquiry_does_not_lose_the_session() {
    let mut sign = Machine::with_speech();
    write(&mut sign, "0200400E02162323MM30");
    write(&mut sign, "0200400S");
    assert_eq!(read(&mut sign), b"02004OO");
    sign.transmit(Packet::parse("0200400L").unwrap());
    sign.advance(1.1);
    assert!(!sign.busy());
    assert_eq!(read(&mut sign), b"0200400L02162323MM30");
}

#[test]
fn independent_keys_latest_version_and_literal_fallback() {
    let mut sign = Machine::boot();
    let mut reference = Machine::boot();
    write(&mut sign, "0200400E0000HIOK0000");
    assert_eq!(sign.display().lines[0], reference.text(0, "HI", '0', 'l'));
    assert_eq!(sign.display().lines[1], reference.text(1, "OK", '0', 'l'));
    let old = sign.display().clone();
    write(&mut sign, "1B123HIDFirst");
    write(&mut sign, "1B123HIDSecond");
    write(&mut sign, "2B123OKDThird");
    assert_eq!(*sign.display(), old);
    write(&mut sign, "0200400S");
    assert_eq!(read(&mut sign), b"02123OF0");
    // A version mismatch still reaches the EOT handler and draws.
    write(&mut sign, "0200400E0000HIOK0000");
    assert_eq!(
        sign.display().lines[0],
        reference.text(0, "Second", '0', 'l')
    );
    assert_eq!(
        sign.display().lines[1],
        reference.text(1, "Third", '0', 'l')
    );
    assert_eq!(&Machine::boot().board.memory[0xc000..0xe000], TEXT);
}

#[test]
fn text_and_clear_address_each_face_but_the_minute_update_always_uses_front() {
    let mut sign = Machine::boot();
    write(&mut sign, "11000nlTABC");
    assert_eq!(sign.face(false), sign.face(true));
    let rear = sign.face(true).clone();
    assert_ne!(rear, Display::default());
    write(&mut sign, "1200400N");
    assert_eq!(*sign.display(), Display::default());
    assert_eq!(*sign.face(true), rear);
    write(&mut sign, "0300400E020411110000");
    let mut reference = Machine::boot();
    let two = reference.departure(11, 2, 4);
    assert_eq!(sign.display().lines, two.lines);
    assert_eq!(sign.display().info, [0; 48]);
    assert_eq!(sign.face(true).lines, rear.lines);
    assert_eq!(sign.face(true).info, two.info);
    sign.advance(61.);
    assert_eq!(*sign.display(), reference.departure(11, 1, 4));
    assert_eq!(sign.face(true).info, two.info);
    write(&mut sign, "0200400N");
    assert_eq!(*sign.face(false), Display::default());
    assert_eq!(*sign.face(true), Display::default());
}

#[test]
fn rear_clear_preserves_the_front_and_s00_resumes_the_saved_countdown() {
    let mut sign = Machine::with_speech();
    write(&mut sign, "0200400E02060000MM30");
    assert_eq!(sign.advance(0.).unwrap().code, "MM");
    let two = sign.display().info;
    let mut plain = sign.clone();
    write(&mut plain, "120000lTUpper");
    assert_eq!(plain.display().info, [0; 48]);
    write(&mut sign, "3300400N");
    write(&mut sign, "120000lTUpper");
    write(&mut sign, "220000lTLower");
    let custom = sign.display().lines;
    assert_ne!(custom[0], [0; 96]);
    assert_ne!(custom[1], [0; 96]);
    assert_eq!(sign.display().info, two);

    let mut frozen = sign.clone();
    write(&mut frozen, "0200400S");
    assert_eq!(frozen.advance(62.), None);
    assert_eq!(*frozen.display(), *sign.display());

    write(&mut sign, "0200400S00");
    assert_eq!(read(&mut sign), b"02004OO");
    let mut reference = Machine::boot();
    for minute in [1, 0] {
        assert_eq!(sign.advance(31.).unwrap().code, "MM");
        assert_eq!(sign.advance(31.).unwrap().code, "MM");
        assert_eq!(sign.display().lines, custom);
        assert_eq!(sign.display().info, reference.departure(0, minute, 6).info);
    }
    write(&mut sign, "0200400S");
    assert_eq!(sign.advance(61.), None);
    assert_eq!(sign.display().lines, custom);
}

#[test]
fn keepalive_postpones_the_configurable_fallback() {
    let mut sign = Machine::with_speech();
    write(&mut sign, "1B00401DNo service");
    write(&mut sign, "2B00401DClosed");
    write(&mut sign, "12000blTNotice");
    let notice = sign.display().clone();
    for _ in 0..2 {
        sign.advance(120.);
        write(&mut sign, "0200400S");
        assert_eq!(*sign.display(), notice);
    }
    sign.advance(185.);
    let mut reference = Machine::boot();
    assert_eq!(
        sign.display().lines[0],
        reference.text(0, "No service", '0', 'l')
    );
    assert_eq!(
        sign.display().lines[1],
        reference.text(1, "Closed", '0', 'l')
    );
    write(&mut sign, "0200400S");
    assert_eq!(read(&mut sign), b"02004F2O");
}

#[test]
fn sub_spaces_and_tabs_reach_every_single_column() {
    for column in 0..96 {
        let prefix = format!(
            "{}{}{}",
            "\t".repeat(column / 24),
            "\x1a".repeat(column % 4),
            " ".repeat(column % 24 / 4)
        );
        let mut sign = Machine::boot();
        write(&mut sign, &format!("12000slT{prefix}."));
        let row = sign.display().lines[0];
        assert_eq!(row[column].count_ones(), 3, "column {column}");
        assert_eq!(row.iter().filter(|&&c| c != 0).count(), 1);
    }
}

#[test]
fn fixed_cells_solid_modules_and_proportional_joining() {
    let mut sign = Machine::boot();
    let filled = sign.text(0, &"█".repeat(20), 'b', 'l');
    assert_eq!(filled, [0x7fffff; 96]);
    write(&mut sign, "32000blT\t\x7f\x7f\x7f\x7f\x7f");
    assert_eq!(&sign.display().info[..24], &[0; 24]);
    assert_eq!(&sign.display().info[24..], &[0x7fffff; 24]);
    for (font, width) in [('0', 3), ('n', 4), ('b', 5)] {
        let row = sign.text(0, "█", font, 'l');
        assert_eq!(row[..width], vec![0x7fffff; width]);
        assert_eq!(row[width], 0);
    }
    let spaced = sign.text(0, "##", '0', 'l');
    let joined = sign.text(0, "#\x1a#", '0', 'l');
    assert_eq!(spaced[5], 0);
    assert_eq!(joined[5..10], spaced[..5]);
    assert_eq!(
        sign.text(0, "TEST/-ING", '0', 'l'),
        sign.text(0, "TESTING", '0', 'l')
    );
}

#[test]
fn module_centring_can_be_faster_than_fine_centring() {
    let mut fine = Machine::boot();
    let mut coarse = fine.clone();
    assert_eq!(fine.text(0, "X", '0', 'm'), coarse.text(0, "X", '0', 'z'));
    assert!(seconds(&fine) - seconds(&coarse) > 0.37);
    let first = |row: Line| row.iter().position(|&x| x != 0).unwrap();
    assert_eq!(first(fine.text(0, "TEST", '0', 'm')), 41);
    assert_eq!(first(coarse.text(0, "TEST", '0', 'z')), 24);
}

#[test]
fn max_frame_and_recovery_from_two_ticks_during_a_frame() {
    let mut sign = Machine::boot();
    // Make the first tick fall just after STX on the initial attempt.
    let start = sign.board.cycles;
    sign.board.timer.deadline = Some(start + CPU_HZ * 2 / 5);
    let module = ["I"; 24].join("\x1a");
    write(&mut sign, &format!("120000lT{module}{module}"));
    assert!((5.9..6.3).contains(&((sign.board.cycles - start) as f64 / CPU_HZ as f64)));
    let row = sign.display().lines[0];
    assert!(row[..48].iter().all(|c| c.count_ones() == 21));
    assert_eq!(row[48..], [0; 48]);
    let mut sign = Machine::boot();
    write(&mut sign, &format!("12000blT{}", "a".repeat(118)));
    assert_eq!(
        read(&mut sign),
        format!("12000blL{}", "a".repeat(118)).as_bytes()
    );
    assert!(Packet::parse(&format!("12000blT{}", "a".repeat(119))).is_err());
}

#[test]
fn marquee_shifts_whole_modules_and_stops_on_the_next_command() {
    let mut sign = Machine::with_speech();
    write(&mut sign, "22000blTSTATIC");
    let bottom = sign.display().lines[1];
    let frames = Packet::marquee("ABCDE12345HELSINKI METRO", false);
    let count = frames.len();
    sign.repeat(frames);
    let mut rows = Vec::new();
    for _ in 0..=count {
        let start = sign.completed;
        while sign.completed == start {
            sign.step();
            assert!(sign.board.cycles - start < 2 * CPU_HZ);
        }
        let duration = (sign.completed - start) as f64 / CPU_HZ as f64;
        assert!((1.32..1.34).contains(&duration));
        rows.push(sign.display().lines[0]);
    }
    for pair in rows.windows(2) {
        assert_eq!(pair[0][24..], pair[1][..72]);
    }
    assert_eq!(rows.first(), rows.last());
    write(&mut sign, "1200400N");
    assert!(!sign.busy());
    assert_eq!(sign.display().lines, [[0; 96], bottom]);
}

#[test]
fn switch_test_selects_each_side_and_waits_at_the_watchdog() {
    assert_eq!(probe::diagnostic_frame(0.24, true), Display::default());
    assert_ne!(probe::diagnostic_frame(0.25, true).info, [0; 48]);
    assert_eq!(probe::diagnostic_frame(0.25, false).info, [0; 48]);
    let front = probe::diagnostic_frame(2.1, false);
    let rear = probe::diagnostic_frame(2.1, true);
    assert_ne!(front.lines[0], rear.lines[0]);
    let full = Display {
        lines: [[0x7fffff; 96]; 2],
        info: [0x7fffff; 48],
    };
    assert_eq!(probe::diagnostic_frame(13., true), full);
    assert_eq!(probe::diagnostic_frame(13., false), full);
    assert_eq!(probe::diagnostic_frame(24., true), full);
    let end = probe::diagnostic_frame(24., false);
    assert_eq!(
        end.lines[0].iter().map(|x| x.count_ones()).sum::<u32>(),
        278
    );
    assert_eq!(end.lines[1], full.lines[1]);
    assert!(probe::diagnostic_delay(24.).is_infinite());
}

#[test]
fn station_uses_first_two_speech_characters_and_repeats_until_zero() {
    let mut sign = Machine::with_speech();
    write(&mut sign, "0200400E01041111KP99");
    assert_eq!(sign.advance(0.).unwrap().code, "KP");
    assert_eq!(sign.advance(30.), None);
    assert_eq!(sign.advance(0.1).unwrap().code, "KP");
    assert_eq!(sign.advance(30.1).unwrap().code, "KP");
    assert_eq!(sign.advance(31.), None);
    write(&mut sign, "0200400E01041111@R00");
    assert_eq!(sign.advance(0.), None);
    write(&mut sign, "0200400E01041111XX00");
    assert_eq!(sign.advance(0.), None);
    write(&mut sign, "0200400S");
    assert_eq!(read(&mut sign), b"02004OO");
}

#[test]
fn speech_handshake_times_out_while_the_box_is_playing() {
    let mut sign = Machine::with_speech();
    write(&mut sign, "0200400E02041111MM30");
    assert_eq!(sign.advance(0.).unwrap().code, "MM");
    write(&mut sign, "0200400E02041111KP30");
    assert_eq!(sign.advance(0.), None);
    write(&mut sign, "0200400S");
    assert_eq!(read(&mut sign), b"02004OF6");
    write(&mut sign, "0200400E02041111RL30");
    assert_eq!(sign.advance(0.).unwrap().code, "RL");
}

#[test]
fn minutes_are_literal_until_the_first_decrement() {
    let mut sign = Machine::boot();
    let mut numeric = Machine::boot();
    write(&mut sign, "0200400EAB0600000000");
    assert_ne!(sign.display().info, numeric.departure(0, 12, 6).info);
    sign.advance(61.);
    assert_eq!(sign.display().info, numeric.departure(0, 11, 6).info);
    write(&mut sign, "0200400L");
    assert_eq!(read(&mut sign), b"0200400LAB0600000000");
}

#[test]
fn memory_initialisation_runs_only_on_a_disposable_bank() {
    // Exercise the service command directly. The normal packet parser excludes it.
    assert!(Packet::parse("0000400D").is_err());
    let mut sign = Machine::with_speech();
    sign.send(Packet::Write(b"0000400D".to_vec()));
    assert_eq!(&sign.board.memory[0xc001..0xc006], b"000\x10\xc0");
    assert_eq!(&sign.board.memory[0xc00a..0xc010], b"MHELS\x17");
    assert_eq!(&sign.board.memory[0xdffe..0xe000], &[0x17, 0x17]);
    write(&mut sign, "0200400S");
    assert_eq!(read(&mut sign), b"02000OO");
    write(&mut sign, "0200000E000023230000");
    let mut original = Machine::with_speech();
    assert_eq!(sign.display().lines[0], original.text(0, "23", '0', 'l'));
    assert_eq!(&original.board.memory[0xc000..0xe000], TEXT);
}

#[test]
fn six_ticks_can_abandon_an_acknowledged_t() {
    let mut sign = Machine::boot();
    // The timer expires during the final ACK with BEC9 one below the cutoff.
    sign.board.memory[0xbec9] = 5;
    sign.board.timer.deadline = Some(sign.board.cycles + CPU_HZ * 7 / 10);
    write(&mut sign, "12000blTA12");
    assert_eq!(sign.board.memory[0xbeb8], b'T');
    assert_eq!(*sign.display(), Display::default());
    write(&mut sign, "12000blTA12");
    assert_ne!(sign.display().lines[0], [0; 96]);
}

#[test]
fn oversized_station_frames_cancel_instead_of_retrying_forever() {
    for length in [127, 164, 230, 512] {
        let mut sign = Machine::with_speech();
        sign.transmit(Packet::Write(vec![b')'; length]));
        sign.advance_pending(20.);
        assert!(!sign.busy(), "length {length}");
        check_next_transfer(&mut sign);
    }
}

#[test]
fn lcd_shift_registers_are_bounded_and_survive_short_transfers() {
    let mut lcd = Lcd::default();
    for _ in 0..3000 {
        lcd.data(1, 0);
        lcd.clock(3);
        lcd.clock(0);
    }
    assert_eq!(lcd.upper.len(), 1280);
    assert_eq!(lcd.lower.len(), 1280);
    lcd.data(2, 0);
    assert_eq!(lcd.front.lines[0], [0x7fffff; 96]);
    lcd.data(0, 0);
    lcd.clock(3);
    lcd.clock(0);
    lcd.data(2, 0);
    assert_eq!(lcd.upper.len(), 1280);
    assert_eq!(lcd.lower.len(), 1280);
    assert_eq!(lcd.upper.back(), Some(&0));
    assert_eq!(lcd.upper.front(), Some(&1));
    let frame = lcd.front.clone();
    lcd.data(2, 0);
    assert_eq!(lcd.front, frame);
}
