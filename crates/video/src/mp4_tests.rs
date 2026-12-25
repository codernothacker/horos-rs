use super::*;

const TS: &[u8] = include_bytes!("../films/h264_25.ts");
const TS2: &[u8] = include_bytes!("../films/mpeg2_25.ts");
const HEVC: &[u8] = include_bytes!("../films/hevc_25.ts");
const PS: &[u8] = include_bytes!("../films/mpeg2_29.mpg");

fn info(codec: Codec, container: Container) -> FilmInfo {
    FilmInfo {
        codec,
        container,
        width: 160,
        height: 90,
        declared: 60,
        cut_off: false,
    }
}

fn open(bytes: &[u8], codec: Codec, container: Container) -> Result<FilmStream> {
    let data = EncodedStream::from_bytes(bytes.to_vec());
    FilmStream::new(data, &info(codec, container), &|| Ok(()))
}

fn h264(bytes: &[u8]) -> Result<FilmStream> {
    open(bytes, Codec::H264, Container::TransportStream)
}

fn mpeg2(bytes: &[u8]) -> Result<FilmStream> {
    open(bytes, Codec::Mpeg2, Container::Elementary)
}

fn all(s: &FilmStream) -> io::Result<Vec<u8>> {
    let mut out = vec![0; s.len() as usize + 5];
    let n = s.read_at(0, &mut out)?;
    assert_eq!(n as u64, s.len());
    out.truncate(n);
    Ok(out)
}

/// Times in the order of the stream.
fn times(s: &FilmStream) -> Vec<i64> {
    let units = &s.made.as_ref().unwrap().units;
    units.iter().map(|u| u.time).collect()
}

fn keys(s: &FilmStream) -> Vec<usize> {
    let units = &s.made.as_ref().unwrap().units;
    (0..units.len()).filter(|i| units[*i].key).collect()
}

/// The films have 60 pictures at even times, and none is lost. ffmpeg reads
/// the files made here when VIEWER_KEEP names a folder for them.
#[test]
fn every_picture_is_found() {
    use Container::*;
    let films = [
        ("h264.ts", TS, Codec::H264, TransportStream, 3600.0),
        ("mpeg2.ts", TS2, Codec::Mpeg2, TransportStream, 3600.0),
        ("hevc.ts", HEVC, Codec::Hevc, TransportStream, 3600.0),
        ("mpeg2.mpg", PS, Codec::Mpeg2, ProgramStream, 3003.0),
    ];
    for (name, film, codec, container, step) in films {
        let s = open(film, codec, container).unwrap();
        assert_eq!(
            s.known().unwrap(),
            Known {
                count: 60,
                broken: vec![]
            },
            "{name}"
        );
        let mut t = times(&s);
        t.sort_unstable();
        let even: Vec<i64> = (0..60).map(|n| (f64::from(n) * step) as i64).collect();
        assert_eq!(t, even, "{name}");
        println!("{name}: starts {:?}", keys(&s));
        assert_eq!(keys(&s)[0], 0);
        let whole = all(&s).unwrap();
        // The same in any pieces.
        for size in [1, 7, 188, 4000] {
            let mut at = 0;
            for expected in whole.chunks(size) {
                let mut piece = vec![0; size];
                let n = s.read_at(at, &mut piece).unwrap();
                assert!(piece[..n] == *expected, "{name} {size} {at}");
                at += n as u64;
            }
        }
        assert_eq!(s.read_at(u64::MAX, &mut [0; 4]).unwrap(), 0);
        if let Some(folder) = std::env::var_os("VIEWER_KEEP") {
            let path = std::path::Path::new(&folder).join(format!("{name}.mp4"));
            std::fs::write(path, whole).unwrap();
        }
    }
    assert_eq!(keys(&h264(TS).unwrap()), [0, 24, 48]);
}

#[test]
fn packets_of_192_bytes() {
    let long = TS.chunks(188).flat_map(|p| [&[1, 2, 3, 4], p].concat());
    let long: Vec<u8> = long.collect();
    let (a, b) = (h264(TS).unwrap(), h264(&long).unwrap());
    assert!(all(&a).unwrap() == all(&b).unwrap());
}

/// The numbers of the packets of the video, as places in the file.
fn video(ts: &[u8]) -> Vec<usize> {
    let all = (0..ts.len()).step_by(188);
    all.filter(|i| ts[i + 1] & 0x1F == 1 && ts[i + 2] == 0 && ts[i + 3] & 0x10 != 0)
        .collect()
}

/// No picture that needs missing data is shown, and the others keep their
/// numbers.
#[test]
fn missing_data() {
    let whole = h264(TS).unwrap();
    let units = whole.made.as_ref().unwrap().units.clone();
    let packets = video(TS);
    for (i, at) in packets.iter().enumerate().skip(1).step_by(3) {
        let mut cut = TS.to_vec();
        cut.drain(*at..at + 188);
        // Marked by the sender as wrong: the same.
        let mut marked = TS.to_vec();
        marked[at + 1] |= 0x80;
        // The picture that the packet belongs to.
        let hit = units.iter().rposition(|u| u.at <= *at as u64).unwrap();
        for film in [cut, marked] {
            let s = match h264(&film) {
                Ok(s) => s,
                // The settings are in the first ones.
                Err(_) if i < 5 => continue,
                Err(e) => panic!("{i} {e}"),
            };
            let known = s.known().unwrap();
            // At the end of the film nothing tells of a missing packet.
            if i + 1 == packets.len() {
                continue;
            }
            assert!(!known.broken.is_empty(), "{i}");
            // The start of a picture can be lost, and the picture with it.
            assert!((59..=60).contains(&known.count), "{i} {}", known.count);
            let next = [24, 48, 60].into_iter().find(|k| *k > hit).unwrap();
            let last = known.broken.last().unwrap().1;
            assert!(known.broken[0].0 as usize + 4 >= hit, "{i} {known:?}");
            assert!((last as usize) < next, "{i} {hit} {known:?}");
        }
    }
}

#[test]
fn an_incomplete_film() {
    let data = || EncodedStream::from_bytes(TS.to_vec());
    let cut = FilmInfo {
        cut_off: true,
        ..info(Codec::H264, Container::TransportStream)
    };
    let s = FilmStream::new(data(), &cut, &|| Ok(())).unwrap();
    assert_eq!(
        s.known().unwrap(),
        Known {
            count: 60,
            broken: vec![(59, 59)]
        }
    );
    for cut in (1000..TS.len()).step_by(333) {
        let Ok(s) = h264(&TS[..cut]) else { continue };
        let known = s.known().unwrap();
        assert!(known.count <= 60);
        assert_eq!(known.broken.len(), usize::from(cut % 188 != 0), "{cut}");
    }
}

/// Two recordings in one stream: the second has the same times again.
#[test]
fn joined_recordings() {
    let s = h264(&[TS, TS].concat()).unwrap();
    let known = s.known().unwrap();
    assert_eq!(known.count, 120);
    // Nobody can tell whether something is missing at the seam.
    assert!(known.broken.len() <= 1 && known.broken.iter().all(|b| *b == (59, 59)));
    let t = times(&s);
    assert!(t[60..].iter().min() > t[..60].iter().max());
    all(&s).unwrap();
}

#[test]
fn times_begin_anew_after_33_bits() {
    // All times of the film moved to just before the end of the clock.
    let mut ts = TS.to_vec();
    let mut moved = 0;
    for at in video(TS) {
        if ts[at + 1] & 0x40 == 0 {
            continue;
        }
        let from = at
            + if ts[at + 3] & 0x20 != 0 {
                5 + ts[at + 4] as usize
            } else {
                4
            };
        let both = ts[from + 7] >> 6 == 3;
        for t in [9, 14].into_iter().take(1 + usize::from(both)) {
            let b = &mut ts[from + t..from + t + 5];
            let old = (i64::from(b[0]) >> 1 & 7) << 30
                | i64::from(b[1]) << 22
                | (i64::from(b[2]) >> 1) << 15
                | i64::from(b[3]) << 7
                | i64::from(b[4]) >> 1;
            let new = (old - 260_000).rem_euclid(1 << 33);
            b[0] = b[0] & 0xF1 | (new >> 30 << 1) as u8;
            b[1] = (new >> 22) as u8;
            b[2] = (new >> 15 << 1) as u8 | 1;
            b[3] = (new >> 7) as u8;
            b[4] = (new << 1) as u8 | 1;
            moved += 1;
        }
    }
    assert!(moved > 60);
    assert_eq!(times(&h264(&ts).unwrap()), times(&h264(TS).unwrap()));
}

/// Damage anywhere: an error or a film, and never a crash or a long wait.
#[test]
fn damaged_streams() {
    let mut seed = 7_u32;
    let mut random = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize
    };
    let films = [
        (TS, Codec::H264, Container::TransportStream),
        (TS2, Codec::Mpeg2, Container::TransportStream),
        (PS, Codec::Mpeg2, Container::ProgramStream),
        (HEVC, Codec::Hevc, Container::TransportStream),
        (TS, Codec::Hevc, Container::TransportStream),
        (PS, Codec::H264, Container::ProgramStream),
    ];
    for (film, codec, container) in films {
        for round in 0..300 {
            let mut bad = film.to_vec();
            for _ in 0..1 + round % 9 {
                let at = random() % bad.len();
                bad[at] = random() as u8;
            }
            if round % 4 == 0 {
                bad.truncate(random() % film.len());
            }
            if let Ok(s) = open(&bad, codec, container) {
                all(&s).unwrap();
            }
        }
    }
    for film in [&b""[..], b"\0\0\x01", b"\x47", b"\0\0\x01\xBA", &[0; 1000]] {
        for container in [
            Container::TransportStream,
            Container::ProgramStream,
            Container::Elementary,
        ] {
            assert!(open(film, Codec::Mpeg2, container).is_err());
            assert!(open(film, Codec::H264, container).is_err());
        }
    }
}

// ------------------------------------------------ pictures made by hand

const SEQUENCE: [u8; 12] = [
    0, 0, 1, 0xB3, 0x0A, 0x00, 0x5A, 0x13, 0xFF, 0xFF, 0xE0, 0x18,
];

/// `kind`: 1 I, 2 P, 3 B. `structure`: 1 upper rows, 2 lower rows, 3 both.
fn picture(kind: u8, structure: u8) -> Vec<u8> {
    let mut out = vec![0, 0, 1, 0, 0, kind << 3, 0xFF, 0xF8];
    out.extend([0, 0, 1, 0xB5, 0x8F, 0xFF, 0xF0 | structure, 0x41, 0x80]);
    out.extend([0, 0, 1, 1, 0x22, 0x33, 0, 0, 1, 2, 0x44]);
    out
}

/// MPEG-2 alone, without any times: the order follows from the kinds.
#[test]
fn mpeg2_alone() {
    let kinds = [1, 2, 3, 3, 2, 3, 1, 3, 3, 2];
    let mut film = SEQUENCE.to_vec();
    kinds.iter().for_each(|k| film.extend(picture(*k, 3)));
    let s = mpeg2(&film).unwrap();
    let step = |n: &i64| n * 3600;
    let shown = [0, 3, 1, 2, 5, 4, 8, 6, 7, 9].iter().map(step);
    assert_eq!(times(&s), shown.collect::<Vec<_>>());
    assert_eq!(keys(&s), [0, 6]);
    assert!(all(&s).unwrap().ends_with(&film));

    // Rows in halves: two coded pictures are one that is shown.
    let mut film = SEQUENCE.to_vec();
    for k in kinds {
        film.extend(picture(k, 1));
        // The second half of a start is coded from the first.
        film.extend(picture(if k == 1 { 2 } else { k }, 2));
    }
    let halves = mpeg2(&film).unwrap();
    assert_eq!(times(&halves), times(&s));
    assert_eq!(keys(&halves), [0, 6]);
    assert!(all(&halves).unwrap().ends_with(&film));

    // Another size in the middle.
    let mut film = [&SEQUENCE[..], &picture(1, 3), &SEQUENCE, &picture(1, 3)].concat();
    assert_eq!(times(&mpeg2(&film).unwrap()).len(), 2);
    let second = film.windows(4).rposition(|w| w == [0, 0, 1, 0xB3]).unwrap();
    film[second + 4] ^= 1;
    assert!(matches!(mpeg2(&film), Err(VideoError::Unsupported(_))));
    // No settings, and no start: no picture may be shown.
    assert!(mpeg2(&picture(1, 3)).is_err());
    let film = [&SEQUENCE[..], &picture(2, 3), &picture(1, 3)].concat();
    assert_eq!(mpeg2(&film).unwrap().known().unwrap().broken, [(0, 0)]);
}

/// Bits as text, with the one and the zeros at the end.
fn bits(s: &str) -> Vec<u8> {
    let mut s = s.replace(' ', "") + "1";
    while !s.len().is_multiple_of(8) {
        s.push('0');
    }
    let byte = |i| u8::from_str_radix(&s[i..i + 8], 2).unwrap();
    (0..s.len()).step_by(8).map(byte).collect()
}

/// Numbers in the settings of H.264 at the ends of what the standard allows, and beyond.
#[test]
fn numbers_out_of_range() {
    // As the standard writes them (9.1): zeros, and as many bits behind the one.
    let number = |n: u64| {
        let zeros = (n + 1).ilog2() as usize;
        "0".repeat(zeros) + &format!("{:b}", n + 1)
    };
    let signed = |n: i64| number(if n > 0 { 2 * n - 1 } else { -2 * n } as u64);
    let read = |profile: u8, text: &str| {
        let sps = [&[0, 0, 0, 1, 0x67, profile, 0, 30][..], &bits(text)].concat();
        let film = [&sps[..], &[0, 0, 0, 1, 0x68, 0xCE, 0x3C, 0x80]].concat();
        open(&film, Codec::H264, Container::Elementary)
            .err()
            .unwrap()
    };
    let damaged = VideoError::Damaged("its settings".into());
    let most = i64::from(i32::MAX);
    // High profile; 4:2:0 with 8 bits; the first list for scaling is there, and flat after its
    // first value; numbers of 4 bits; order type 2; one picture to refer to; 10 x 3 blocks.
    let rest = "1 011 010 0 0001010 011 1 1 0 0";
    for (step, fine) in [
        (-128, true),
        (127, true),
        (-129, false),
        (128, false),
        (most, false),
        (-most, false),
    ] {
        // Whether the list goes on after the first value is said by that value.
        let list = signed(step) + &"1".repeat(if (8 + step) % 256 == 0 { 0 } else { 15 });
        let text = format!("1 010 1 1 0 1 1 {list} 0000000 {rest}");
        assert_eq!(read(100, &text) != damaged, fine, "{step}");
    }
    // Main profile, with numbers of so many bits.
    let rest = "011 010 0 0001010 011 1 1 0 0";
    for (more, fine) in [(12, true), (13, false), (u64::from(u32::MAX) - 1, false)] {
        let text = format!("1 {} {rest}", number(more));
        assert_eq!(read(77, &text) != damaged, fine, "{more}");
    }
}

/// The head of an MP4 file counts them with five and with eight bits.
#[test]
fn many_settings() {
    let set = |kind: u8, n: usize| vec![vec![kind, 77, 0, 30, 0x80]; n];
    let settings = |sps, pps| h264_settings(&[set(0x67, sps), set(0x68, pps)].concat());
    let made = settings(31, 255).unwrap();
    assert_eq!((made[5], made[6 + 31 * 7]), (0xFF, 255));
    assert!(settings(32, 1).is_err() && settings(1, 256).is_err());
}

/// H.264 with rows in halves, each with a delimiter in front as it must be.
#[test]
fn h264_in_halves() {
    // Main profile; numbers of 4 bits; order type 2; one picture to refer to;
    // 10 x 3 blocks; may be in halves.
    let sps = bits("1 1 011 010 0 0001010 011 0 1 0 0");
    let sps = [&[0x67, 77, 0, 30][..], &sps].concat();
    let slice = |number: u32, half: Option<bool>, first: bool| {
        let first = if first { "1" } else { "00101" };
        let half = half.map_or("0", |b| if b { "11" } else { "10" });
        bits(&format!("{first} 00110 1 {number:04b} {half} 0000000"))
    };
    // In a program stream each packet has a time.
    let film = |halves: bool| {
        let mut ps = vec![0, 0, 1, 0xBA, 0x44, 0, 4, 0, 4, 1, 1, 0x89, 0xC3, 0xF8];
        let mut packet = |time: u32, units: &[&[u8]]| {
            let mut body = vec![0x80, 0x80, 5, 0x21];
            body.extend([(time >> 22) as u8, (time >> 15 << 1) as u8 | 1]);
            body.extend([(time >> 7) as u8, (time << 1) as u8 | 1]);
            for u in units {
                body.extend([0, 0, 0, 1]);
                body.extend(*u);
            }
            ps.extend([0, 0, 1, 0xE0, 0, body.len() as u8]);
            ps.extend(body);
        };
        for n in 0..5 {
            let kind = if n == 0 { 0x65 } else { 0x41 };
            let part = |half, first| [&[kind][..], &slice(n, half, first)].concat();
            let time = n * 3600;
            let mut units: Vec<Vec<u8>> = vec![vec![9, 0xF0]];
            if n == 0 {
                units.extend([sps.clone(), vec![0x68, 0xCE, 0x3C, 0x80]]);
            }
            let whole = (!halves).then_some(());
            let upper = whole.map_or(Some(false), |()| None);
            units.extend([part(upper, true), part(upper, false)]);
            let list: Vec<&[u8]> = units.iter().map(|u| &u[..]).collect();
            packet(time, &list);
            if halves {
                let (a, b) = (part(Some(true), true), part(Some(true), false));
                packet(time + 1800, &[&[9, 0xF0], &a, &b]);
            }
        }
        ps
    };
    for halves in [false, true] {
        let s = open(&film(halves), Codec::H264, Container::ProgramStream).unwrap();
        assert_eq!(times(&s), [0, 3600, 7200, 10800, 14400], "{halves}");
        assert_eq!(keys(&s), [0]);
        assert_eq!(s.known().unwrap().broken, []);
        all(&s).unwrap();
    }
    // Alone it does not say when a picture is shown.
    let alone = [
        &[0, 0, 0, 1][..],
        &sps,
        &[0, 0, 0, 1, 0x65],
        &slice(0, None, true),
    ]
    .concat();
    let e = open(&alone, Codec::H264, Container::Elementary)
        .err()
        .unwrap();
    assert!(e.to_string().contains("when each picture is shown"), "{e}");
}

/// As `use_film` in `fuzz/src/lib.rs`: whatever is not refused can be read.
fn check(bytes: &[u8], codec: Codec, container: Container, cut_off: bool) {
    let info = FilmInfo {
        cut_off,
        ..info(codec, container)
    };
    let stream = EncodedStream::from_bytes(bytes.to_vec());
    let Ok(film) = FilmStream::new(stream, &info, &|| Ok(())) else {
        return;
    };
    let known = film.known().unwrap();
    assert!(known.count > 0 && known.broken.iter().all(|b| b.0 <= b.1 && b.1 < known.count));
    assert!(film.len() <= 4096 + 64 * bytes.len() as u64);
    all(&film).unwrap();
}

/// Zeros at the end of its fixed part, and nothing behind it.
#[test]
fn a_short_sequence_header() {
    let film = include_bytes!("../../../fuzz/findings/06-video_bare-short-sequence-header");
    check(&film[1..], Codec::Mpeg2, Container::Elementary, true);
    let e = mpeg2(&film[1..]).err();
    assert_eq!(e, Some(VideoError::Damaged("its settings".into())));
}

/// A small search of its own, for changes made here. `fuzz/` searches better. VIEWER_ROUNDS
/// makes it longer.
#[test]
fn random_damage() {
    use Container::*;
    let rounds = std::env::var("VIEWER_ROUNDS").map_or(300, |n| n.parse().unwrap());
    let bare = |film: &[u8], codec| {
        let data = EncodedStream::from_bytes(film.to_vec());
        let track = Demux::find(&data, TransportStream).unwrap();
        let mut demux = Demux::new(&data, track, 0);
        let mut out = Vec::new();
        while demux.next(&mut out).unwrap().is_some() {}
        (out, codec, Elementary)
    };
    let films = [
        (TS.to_vec(), Codec::H264, TransportStream),
        (TS2.to_vec(), Codec::Mpeg2, TransportStream),
        (HEVC.to_vec(), Codec::Hevc, TransportStream),
        (PS.to_vec(), Codec::Mpeg2, ProgramStream),
        bare(TS, Codec::H264),
        bare(TS2, Codec::Mpeg2),
        bare(HEVC, Codec::Hevc),
    ];
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut random = |below: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 16) as usize % below
    };
    for round in 0..rounds {
        let (film, codec, container) = &films[round % films.len()];
        let mut film = film[..film.len() / [1, 4, 16][random(3)]].to_vec();
        for _ in 0..1 + random(6) {
            // Mostly where the heads are.
            let near = if random(2) == 0 {
                film.len()
            } else {
                film.len().min(600)
            };
            let at = random(near);
            let len = (1 + random(12)).min(film.len() - at);
            match random(5) {
                0 => film[at] = random(256) as u8,
                1 => film[at] ^= 1 << random(8),
                2 => film[at..at + len].fill([0, 255][random(2)]),
                3 => drop(film.drain(at..at + len)),
                _ => {
                    let from = random(film.len());
                    let part = film[from..(from + 4 * len).min(film.len())].to_vec();
                    film.splice(at..at, part);
                }
            }
        }
        check(&film, *codec, *container, random(2) == 0);
    }
}
