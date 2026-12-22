//! Deterministic mutation campaigns; run explicitly with --ignored --nocapture.
use super::*;

fn random(state: &mut u64) -> usize {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state as usize
}

#[test]
#[ignore]
fn fuzz_modem() {
    modem_cases(false);
}

#[test]
#[ignore]
fn fuzz_modem_stateful() {
    modem_cases(true);
}

fn modem_cases(stateful: bool) {
    let seeds: &[&[u8]] = &[
        b"12000blTOK",
        b"0200400E02062323MM30",
        b"0200400S",
        b"0200400L",
        b"0200400N",
        b"1B00450DHello",
        b"12000blS\x03\x6d\0\0\0\x000401\x05",
    ];
    let boot = if stateful {
        Machine::with_speech()
    } else {
        Machine::boot()
    };
    let mut sign = boot.clone();
    let mut rng = 0x123456789abcdef;
    let cases = std::env::var("FUZZ_CASES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(2000);
    let mut accepted = 0;
    for case in 0..cases {
        let mut body = seeds[random(&mut rng) % seeds.len()].to_vec();
        for _ in 0..1 + random(&mut rng) % 3 {
            let pos = random(&mut rng) % (body.len() + 1);
            let byte = (random(&mut rng) % 128) as u8;
            match random(&mut rng) % 8 {
                0 if pos < body.len() => {
                    body.remove(pos);
                }
                1 if pos < body.len() => body[pos] = byte,
                2 => body
                    .splice(pos..pos, std::iter::repeat_n(byte, random(&mut rng) % 128))
                    .for_each(drop),
                _ if pos < body.len() => body[pos] = byte,
                _ => body.insert(pos, byte),
            }
        }
        let Ok(packet) = Packet::parse(std::str::from_utf8(&body).unwrap()) else {
            continue;
        };
        accepted += 1;
        if !stateful || case % 32 == 0 {
            sign = boot.clone();
        }
        sign.transmit(packet);
        for _ in 0..8_000_000 {
            if !sign.busy() {
                break;
            }
            sign.step();
        }
        assert!(
            !sign.busy(),
            "case {case}: {} pc={:04x}",
            body.escape_ascii(),
            sign.cpu.registers().pc
        );
        sign.transmit(Packet::Write(b"12000blTOK".to_vec()));
        sign.transmit(Packet::Read);
        for _ in 0..8_000_000 {
            if !sign.busy() {
                break;
            }
            sign.step();
        }
        assert!(
            !sign.busy(),
            "recovery case {case}: {} pc={:04x}",
            body.escape_ascii(),
            sign.cpu.registers().pc
        );
        assert_eq!(
            sign.take_reply(),
            Some(Ok(b"12000blLOK".to_vec())),
            "reply case {case}: {}",
            body.escape_ascii()
        );
        assert_eq!(sign.take_reply(), None);
        if case % 100 == 0 {
            eprintln!("modem case {case}");
        }
    }
    eprintln!("accepted {accepted}/{cases}");
}

// These bypass Packet::parse deliberately: the station can send bytes the UI rejects.
const MODEM_SEEDS: &[&[u8]] = &[
    b"12000blTOK",
    b"210000mTHello\tWorld",
    b"33000szT/-\x7f",
    b"0200400E02062323MM30",
    b"0100400E00160000@R00",
    b"0200400N",
    b"3300400N00",
    b"0200400S",
    b"0200400S00",
    b"0200400L",
    b"0200400L00",
    b"1B00450DHello",
    b"2B00401DIdle",
    b"0000400D", // Service memory initialisation, on a disposable machine.
    b"0200400?",
    b"",
    b"12000blS\x03\x6d\0\0\0\x000401\x05",
];

fn case_count() -> usize {
    std::env::var("FUZZ_CASES").map_or(2000, |s| s.parse().expect("FUZZ_CASES must be an integer"))
}

fn finish(sign: &mut Machine) {
    assert!(
        finish_raw(sign),
        "verified ROM fault during a transfer expected to finish"
    );
}

fn finish_raw(sign: &mut Machine) -> bool {
    for _ in 0..8_000_000 {
        if !sign.busy() {
            return true;
        }
        sign.step();
    }
    if zero_row_render(sign) || rom_write_wait(sign) {
        return false;
    }
    eprintln!(
        "{} cycles={}",
        sign.board.modem.diagnostic(),
        sign.board.cycles
    );
    eprintln!(
        "header={:02x?} layout={} ptr={:02x?} bank={:02x?} regs={:?}",
        &sign.board.memory[0xbc8b..0xbc93],
        sign.board.memory[0x8507],
        &sign.board.memory[0x8521..0x8523],
        &sign.board.memory[0xc004..0xc006],
        sign.cpu.registers()
    );
    panic!(
        "modem did not finish: pc={:04x} sp={:04x}",
        sign.cpu.registers().pc,
        sign.cpu.registers().sp
    );
}

// The ROM accepts row zero, then underflows its row-table index. See the
// regression below: these are excessive ROM workloads, not proven infinite loops.
fn zero_row_render(sign: &Machine) -> bool {
    let memory = &sign.board.memory;
    memory[0xbc8b] & 15 == 0
        && matches!(memory[0xbc92], b'T' | b'N')
        && matches!(memory[0x8507], 1 | 17)
        && u16::from_le_bytes([memory[0x8521], memory[0x8522]])
            == 0x4003 + 11 * u16::from(memory[0x8507])
        && (0x4000..0x5c2d).contains(&sign.cpu.registers().pc)
}

fn rom_write_wait(sign: &Machine) -> bool {
    let r = sign.cpu.registers();
    let address = u16::from_be_bytes([r.h, r.l]);
    matches!(r.pc, 0x02e9 | 0x02ea)
        && address < 0x8000
        && sign.board.memory[address as usize] != r.a
        && PROGRAM[0x02e9..0x02ed] == [0xbe, 0xc2, 0xe9, 0x02]
}

fn recovery(sign: &mut Machine) {
    assert_eq!(sign.board.speech.faults, 0, "speech firmware reset");
    sign.transmit(Packet::Write(b"12000blTOK".to_vec()));
    sign.transmit(Packet::Read);
    finish(sign);
    assert_eq!(sign.take_reply(), Some(Ok(b"12000blLOK".to_vec())));
    assert_eq!(sign.take_reply(), None);
}

#[test]
#[ignore]
fn fuzz_modem_all_commands() {
    raw_modem_cases(false);
}

#[test]
#[ignore]
fn fuzz_modem_all_commands_stateful() {
    raw_modem_cases(true);
}

fn raw_modem_cases(stateful: bool) {
    let boot = Machine::with_speech();
    let mut sign = boot.clone();
    let mut rng = 0x7ad34b2c819e605f;
    let mut history = Vec::new();
    let cases = case_count().max(MODEM_SEEDS.len() * 2);
    let mut counts = [0; MODEM_SEEDS.len()];
    let mut known_faults = 0;
    for case in 0..cases {
        if !stateful || case % 256 == 0 {
            sign = boot.clone();
            history.clear();
        }
        let seed = case % MODEM_SEEDS.len();
        counts[seed] += 1;
        let mut body = MODEM_SEEDS[seed].to_vec();
        // First pass guarantees every command, including init, reaches the wire.
        if case >= MODEM_SEEDS.len() {
            for _ in 0..1 + random(&mut rng) % 4 {
                let pos = random(&mut rng) % (body.len() + 1);
                let byte = (random(&mut rng) % 128) as u8;
                match random(&mut rng) % 5 {
                    0 => body.truncate(pos),
                    1 => body
                        .splice(pos..pos, std::iter::repeat_n(byte, random(&mut rng) % 140))
                        .for_each(drop),
                    2 if pos < body.len() => {
                        body.remove(pos);
                    }
                    _ if pos < body.len() => body[pos] = byte,
                    _ => body.push(byte),
                }
            }
            // Half retain the command and header so payload mutations reach its handler.
            if (case / MODEM_SEEDS.len()).is_multiple_of(2) && MODEM_SEEDS[seed].len() >= 8 {
                body.resize(body.len().max(8), 0);
                body[..8].copy_from_slice(&MODEM_SEEDS[seed][..8]);
            }
        }
        history.push(body.escape_ascii().to_string());
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            sign.transmit(Packet::Write(body));
            if !finish_raw(&mut sign) {
                known_faults += 1;
                assert_eq!(sign.board.speech.faults, 0);
                sign = boot.clone();
                history.clear();
                return;
            }
            // Exercise the selected reply, even for malformed and rejected writes.
            sign.transmit(Packet::Read);
            finish(&mut sign);
            assert!(sign.take_reply().is_some());
            assert_eq!(sign.take_reply(), None);
            if case % 32 == 31 {
                let seconds = if case % 256 == 255 { 190 } else { 31 };
                let end = sign.board.cycles + CPU_HZ * seconds;
                for _ in 0..100_000_000 {
                    if sign.board.cycles >= end {
                        break;
                    }
                    sign.step();
                }
                assert!(sign.board.cycles >= end, "idle instruction budget exceeded");
            }
            // Preserve state between commands; only probe with text at session end.
            if !stateful || case % 256 == 255 || case + 1 == cases {
                recovery(&mut sign);
            }
        }));
        if let Err(error) = result {
            eprintln!(
                "raw modem stateful={stateful} case={case} seed=7ad34b2c819e605f history={history:?}"
            );
            std::panic::resume_unwind(error);
        }
    }
    eprintln!(
        "raw modem stateful={stateful}: {cases} cases; verified ROM faults={known_faults}; seed counts={counts:?}"
    );
}

#[test]
fn modem_command_corpus_smoke() {
    for body in MODEM_SEEDS {
        let mut sign = Machine::with_speech();
        sign.transmit(Packet::Write(body.to_vec()));
        finish(&mut sign);
        recovery(&mut sign);
    }
}

#[test]
#[ignore]
fn fuzz_modem_fields_and_lengths() {
    let boot = Machine::with_speech();
    let mut total = 0;
    let mut known_faults = 0;
    for seed in MODEM_SEEDS.iter().filter(|s| s.len() >= 8) {
        // Exhaust every seven-bit value in each header and fixed departure field.
        for pos in 0..if seed[7] == b'E' { seed.len() } else { 8 } {
            for byte in 0..128 {
                let mut body = seed.to_vec();
                body[pos] = byte;
                known_faults += usize::from(!exercise_raw(&boot, body));
                total += 1;
            }
        }
        for length in [
            0, 1, 7, 8, 9, 19, 20, 21, 79, 80, 81, 125, 126, 127, 128, 164, 255, 512,
        ] {
            let mut body = seed.to_vec();
            body.resize(length, b'X');
            known_faults += usize::from(!exercise_raw(&boot, body));
            total += 1;
        }
    }
    eprintln!("field and length cases: {total}; verified ROM faults={known_faults}");
}

fn exercise_raw(boot: &Machine, body: Vec<u8>) -> bool {
    let mut sign = boot.clone();
    let label = body.escape_ascii().to_string();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        sign.transmit(Packet::Write(body));
        if !finish_raw(&mut sign) {
            assert_eq!(sign.board.speech.faults, 0);
            return false;
        }
        sign.transmit(Packet::Read);
        finish(&mut sign);
        assert!(sign.take_reply().is_some());
        assert_eq!(sign.take_reply(), None);
        recovery(&mut sign);
        true
    }));
    result.unwrap_or_else(|error| {
        eprintln!("raw field/length packet: {label}");
        std::panic::resume_unwind(error)
    })
}

#[test]
#[ignore]
fn fuzz_modem_message_bank_full() {
    let mut sign = Machine::with_speech();
    // Append beyond the 8 KiB bank, recalling each new key and the idle key.
    for case in 0..200 {
        let row = case % 2 + 1;
        let key = case % 100;
        let body = format!("{row}B004{key:02}D{}", "X".repeat(72));
        sign.transmit(Packet::Write(body.into_bytes()));
        finish(&mut sign);
        sign.transmit(Packet::Write(
            format!("0200400E0000{key:02}010000").into_bytes(),
        ));
        finish(&mut sign);
        recovery(&mut sign);
    }
    sign.transmit(Packet::Write(b"0000400D".to_vec()));
    finish(&mut sign);
    assert_eq!(&sign.board.memory[0xc004..0xc006], &[0x10, 0xc0]);
    recovery(&mut sign);
}

#[test]
#[ignore]
fn fuzz_speech() {
    use crate::speech::gsp::Gsp;
    let mut rng = 0xfedcba987654321;
    let seeds: &[&[u8]] = &[
        b"@E+.@A-.A",
        b"@L7.RL KP.",
        b"@S/.RL/KP.",
        b"@F+.XX.",
        b"@R.",
        b"IK IK IK IK IK IK IK IK IK IK IK IK IK IK IK IK IK IK IK IK IK.",
    ];
    let mut unit = Gsp::default();
    let mut history = Vec::new();
    for case in 0..10000 {
        let mut bytes = seeds[random(&mut rng) % seeds.len()].to_vec();
        for _ in 0..1 + random(&mut rng) % 8 {
            let pos = random(&mut rng) % bytes.len();
            bytes[pos] = (random(&mut rng) % 128) as u8;
        }
        if case % 4 == 0 {
            unit = Gsp::default();
            history.clear();
        }
        history.push(bytes.clone());
        let result = unit.send(&bytes);
        if result.is_err() {
            eprintln!(
                "speech reset case {case}: {:?}",
                history
                    .iter()
                    .map(|b| b.escape_ascii().to_string())
                    .collect::<Vec<_>>()
            );
            assert!(unit.send(b"IK.").is_ok());
        }
        if case % 100 == 0 {
            eprintln!("speech case {case}");
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore]
fn fuzz_command_parser() {
    let seeds = [
        "packet 12000blTOK",
        "packet 0200400E02062323MM30",
        "text Hello|World",
        "scroll éäö|█",
        "modem-scroll-fine Test",
        "gsp @E+.RL.",
        "show 23 2:30 6",
        "clock 23:59",
        "frame 00101",
        "side rear",
    ];
    let alphabet = [
        '\0',
        '\t',
        '\n',
        '\u{19}',
        '\u{1a}',
        ' ',
        '|',
        ':',
        '0',
        '9',
        'é',
        '█',
        '🦀',
        '\u{10ffff}',
    ];
    let mut rng = 0xabcdef123456789;
    for _ in 0..100000 {
        let mut chars: Vec<_> = seeds[random(&mut rng) % seeds.len()].chars().collect();
        for _ in 0..1 + random(&mut rng) % 8 {
            let pos = random(&mut rng) % (chars.len() + 1);
            let ch = alphabet[random(&mut rng) % alphabet.len()];
            if pos < chars.len() && random(&mut rng).is_multiple_of(2) {
                chars[pos] = ch;
            } else {
                chars.insert(pos, ch);
            }
        }
        let _ = crate::commands::parse(&chars.into_iter().collect::<String>());
    }
}

#[test]
fn zero_row_uses_instructions_as_a_layout_table() {
    // Check the bytes implementing the unchecked decrement and table lookup.
    assert_eq!(&PROGRAM[0x5725..0x5727], &[0x1b, 0x73]);
    assert_eq!(
        &PROGRAM[0x576b..0x5772],
        &[0x6e, 0x26, 0, 0x7d, 0x32, 7, 0x85]
    );
    for (body, address) in [
        (b"010000mTHello\tWorld".as_slice(), 0x043f),
        (b"p3\x0700szT/-\x7f".as_slice(), 0x043f),
        (b"\x00300400N00".as_slice(), 0x043f),
        (b"0200TTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTT".as_slice(), 0x043e),
    ] {
        let mut sign = Machine::with_speech();
        sign.transmit(Packet::Write(body.to_vec()));
        let mut lookup = false;
        let mut layout = false;
        for _ in 0..1_000_000 {
            let r = sign.cpu.registers();
            if r.pc == 0x5749 {
                assert_eq!(u16::from_be_bytes([r.h, r.l]), address);
                lookup = true;
            }
            if r.pc == 0x5785 {
                layout = true;
                break;
            }
            sign.step();
        }
        assert!(lookup && layout);
        assert!(zero_row_render(&sign));
        assert!(!finish_raw(&mut sign), "{}", body.escape_ascii());
        assert!(sign.board.lcd.upper.len() <= 1280);
        assert!(sign.board.lcd.lower.len() <= 1280);
        let mut valid = body.to_vec();
        valid[0] = b'1';
        exercise_raw(&Machine::with_speech(), valid);
    }
}

#[test]
fn short_text_after_overflow_corrupts_the_bank_pointer() {
    let mut sign = Machine::with_speech();
    let mut body = b"120000mT".to_vec();
    body.extend(vec![b'i'; 126]);
    sign.transmit(Packet::Write(body));
    finish(&mut sign);
    sign.transmit(Packet::Write(b"}3000'".to_vec()));
    // Observe the actual ROM copy instruction overwrite the bank pointer.
    let mut copied = false;
    for _ in 0..8_000_000 {
        let r = sign.cpu.registers();
        if r.pc == 0x0b5a && u16::from_be_bytes([r.d, r.e]) == 0xc004 {
            assert_eq!(r.a, b'i');
            copied = true;
        }
        if !sign.busy() {
            break;
        }
        sign.step();
    }
    assert!(copied);
    assert_eq!(&sign.board.memory[0xc004..0xc006], b"ii");
    sign.transmit(Packet::Write(b"1B00450DHello".to_vec()));
    assert!(!finish_raw(&mut sign));
    assert!(rom_write_wait(&sign));
    let memory = sign.board.memory.clone();
    for _ in 0..1000 {
        sign.step();
    }
    assert!(rom_write_wait(&sign));
    assert_eq!(sign.board.memory, memory);
}
