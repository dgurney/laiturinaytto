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
        b"12000blS\x03\x6d\0\0\0\00401\x05",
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
            if pos < chars.len() && random(&mut rng) % 2 == 0 {
                chars[pos] = ch;
            } else {
                chars.insert(pos, ch);
            }
        }
        let _ = crate::commands::parse(&chars.into_iter().collect::<String>());
    }
}
