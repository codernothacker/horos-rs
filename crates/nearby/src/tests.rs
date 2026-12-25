//! Messages of other programs as bytes, and conversations on this computer alone.

use super::*;
use std::slice;

use packet::{Asked, answer, asked, question, told};

fn hex(text: &str) -> Vec<u8> {
    let pairs = (0..text.len()).step_by(2);
    let one = |i| u8::from_str_radix(&text[i..i + 2], 16).unwrap();
    pairs.map(one).collect()
}

fn service() -> Service {
    Service {
        name: "Ward 3 \u{fc}".into(),
        host: "viewer-ab".into(),
        address: [192, 168, 1, 7],
        port: 3333,
    }
}

/// Made with dnspython: `make_query("_viewer-library._tcp.local", "PTR", id=0x1234)`.
const SIMPLE: &str =
    "1234000000010000000000000f5f7669657765722d6c696272617279045f746370056c6f63616c00000c0001";
/// Made with python-zeroconf, the second with the bit for an answer to the asker alone.
const ALONE: &str =
    "0000000000010000000000000f5f7669657765722d6c696272617279045f746370056c6f63616c00000c8001";
const ANSWER: &str = "0000840000000001000000030f5f7669657765722d6c696272617279045f746370056c6f63616c00000c00\
    0100001194000c0957617264203320c3bcc00cc03200218001000000780012000000000d05097669657765722d6162c0\
    21c0320010800100001194000403763d31c05000018001000000780004c0a80107";

#[test]
fn messages_of_other_programs() {
    let ask = |id, alone| Some(Asked { id, alone });
    assert_eq!(asked(&hex(SIMPLE), &service()), ask(0x1234, false));
    assert_eq!(asked(&hex(ALONE), &service()), ask(0, true));
    assert_eq!(question(0), hex(ALONE));
    let ward = Told {
        name: "Ward 3 \u{fc}".into(),
        port: 3333,
        there: true,
    };
    // With names that go on elsewhere, as others write them, and written out as here.
    assert_eq!(told(&hex(ANSWER)), slice::from_ref(&ward));
    assert_eq!(
        told(&answer(&service(), For::Everybody)),
        slice::from_ref(&ward)
    );
    assert_eq!(
        told(&answer(&service(), For::Simple(7))),
        slice::from_ref(&ward)
    );
    let gone = told(&answer(&service(), For::Goodbye));
    assert_eq!(
        gone,
        [Told {
            there: false,
            ..ward
        }]
    );
    // Neither is taken for the other, and another kind of service is not answered for.
    assert_eq!(asked(&hex(ANSWER), &service()), None);
    assert_eq!(told(&hex(SIMPLE)), []);
    let other = SIMPLE.replace("6c696272617279", "6c696272617278");
    assert_eq!(asked(&hex(&other), &service()), None);
}

/// Whatever is damaged ends, and what is far too much is not read.
#[test]
fn damaged_messages() {
    let answer = hex(ANSWER);
    for end in 0..answer.len() {
        assert_eq!(told(&answer[..end]).len(), 0, "{end}");
        let _ = asked(&answer[..end], &service());
    }
    for whole in [answer.clone(), hex(SIMPLE)] {
        for at in 0..whole.len() {
            for value in [0, 1, 63, 64, 192, 193, 255] {
                let mut bytes = whole.clone();
                bytes[at] = value;
                for found in told(&bytes) {
                    assert!(is_label(&found.name) && found.port != 0);
                }
                let _ = asked(&bytes, &service());
            }
        }
    }
    // A name that leads to itself, and one that leads forward.
    for to in ["c00c", "c00e"] {
        assert_eq!(
            asked(
                &hex(&format!("000000000001000000000000{to}000c0001")),
                &service()
            ),
            None
        );
    }
    let mut many = answer;
    many[6..8].copy_from_slice(&[255, 255]);
    assert_eq!(told(&many), []);
}

#[test]
fn names() {
    for name in [
        "Ward 3",
        "\u{fc}",
        "\u{5e9}\u{5dc}",
        "\u{75c5}",
        &"x".repeat(63),
    ] {
        assert!(is_label(name));
    }
    for name in ["", " x", "x\n", "a\u{0}b", &"x".repeat(64)] {
        assert!(!is_label(name));
    }
    // Not to be seen, blank, or turning around what follows.
    for c in [
        '\u{200b}',
        '\u{200d}',
        '\u{200e}',
        '\u{202e}',
        '\u{2066}',
        '\u{feff}',
        '\u{ad}',
        '\u{a0}',
        '\u{3000}',
        '\u{2028}',
        '\u{3164}',
        '\u{e0041}',
    ] {
        assert!(!is_label(&format!("Ward{c}3")), "{c:?}");
    }
    // `at` checks them before it opens anything.
    for (name, made_up) in [("", "h"), ("x", "h.x"), ("x", "")] {
        let own = Ipv4Addr::LOCALHOST;
        assert!(Announcer::start(own, 1, name, made_up).is_err());
    }
}

#[test]
fn who_is_heard() {
    let [here, near, far] = ["127.0.0.1", "192.168.1.7", "8.8.8.8"].map(|a| a.parse().unwrap());
    assert!(hears(here, here) && !hears(here, near) && !hears(here, far));
    assert!(hears(near, here) && hears(near, near) && !hears(near, far));
}

/// On this computer only, and without the group of all.
fn place() -> Place {
    let own = Ipv4Addr::LOCALHOST;
    let free = UdpSocket::bind((own, 0)).unwrap();
    let port = free.local_addr().unwrap().port();
    Place {
        own,
        group: SocketAddrV4::new(own, port),
    }
}

#[test]
fn found_and_gone() {
    let (place, no) = (place(), AtomicBool::new(false));
    let look = || find_at(&[place], Duration::from_millis(700), &no).unwrap();
    assert_eq!(look(), []);
    let announcer = Announcer::at(place, 3333, "Ward 3", "viewer-ab").unwrap();
    let ward = Found {
        name: "Ward 3".into(),
        address: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 3333),
    };
    assert_eq!(look(), [ward]);
    drop(announcer);
    assert_eq!(look(), []);
    // Told to end, it does.
    let begun = Instant::now();
    let stopped = AtomicBool::new(true);
    find_at(&[place], Duration::from_secs(60), &stopped).unwrap();
    assert!(begun.elapsed() < Duration::from_secs(5));
}

#[test]
fn many_questions_get_few_answers() {
    let place = place();
    let _announcer = Announcer::at(place, 3333, "Ward 3", "viewer-ab").unwrap();
    let asker = UdpSocket::bind((place.own, 0)).unwrap();
    asker
        .set_read_timeout(Some(Duration::from_millis(500)))
        .unwrap();
    for _ in 0..100 {
        asker.send_to(&hex(SIMPLE), place.group).unwrap();
    }
    let mut bytes = [0; 2000];
    let mut answers = 0;
    while let Ok(n) = asker.recv(&mut bytes) {
        // The question and its number are in it (RFC 6762, 6.7), and the time is short.
        assert_eq!(bytes[..2], [0x12, 0x34]);
        assert_eq!(bytes[4..6], [0, 1]);
        assert!(told(&bytes[..n])[0].there);
        answers += 1;
    }
    // The hundred may fall into two seconds.
    assert!((1..=2 * MOST_ANSWERS).contains(&answers), "{answers}");
}

/// Hundreds of answers of one computer, as somebody could send them.
#[test]
fn a_flood_of_answers() {
    let place = place();
    let server = UdpSocket::bind(place.group).unwrap();
    server
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    std::thread::spawn(move || {
        let mut bytes = [0; 100];
        let (_, from) = server.recv_from(&mut bytes).unwrap();
        for port in 1..500 {
            let one = Service {
                name: format!("n{port}"),
                port,
                ..service()
            };
            server.send_to(&answer(&one, For::Everybody), from).unwrap();
            std::thread::sleep(Duration::from_micros(500));
        }
    });
    let no = AtomicBool::new(false);
    let found = find_at(&[place], Duration::from_millis(900), &no).unwrap();
    assert!((1..=MOST_FOUND).contains(&found.len()), "{}", found.len());
}
