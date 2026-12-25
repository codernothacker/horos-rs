//! Finds shared libraries on the local network, and lets others find this one.
//!
//! It speaks DNS-SD over multicast DNS (RFC 6762 and 6763), which printers and the like use as
//! well. Only one kind of service is answered for and searched, so nothing else of this
//! computer or of the network is told or collected.
//!
//! An announcement has a name that the user chose or that was made up, a made-up name of the
//! computer, the address and the port. Everybody on the network can read it, and anybody can
//! send one: finding something says nothing about who it is. That is up to the certificate and
//! the password.

mod packet;

use std::collections::BTreeMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use socket2::{Domain, Protocol, SockAddr, Socket, Type};

pub use packet::is_label;
use packet::{For, LONGEST, Service, Told};

/// Of RFC 6762.
const GROUP: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(224, 0, 0, 251), 5353);
/// Between two looks whether it is over.
const LOOK: Duration = Duration::from_millis(100);
/// Answers in one second, whoever asks.
const MOST_ANSWERS: u32 = 10;
/// Libraries of one search.
const MOST_FOUND: usize = 64;

/// Where to speak. Only the tests speak anywhere else than the group.
#[derive(Clone, Copy)]
struct Place {
    /// The address of this computer whose network is meant.
    own: Ipv4Addr,
    group: SocketAddrV4,
}

fn is_near(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip.is_link_local() || ip.is_loopback()
}

/// Whether somebody at `from` is listened to. What is for this computer only stays there, also
/// when its port takes messages of a network.
fn hears(own: Ipv4Addr, from: Ipv4Addr) -> bool {
    match own.is_loopback() {
        true => from.is_loopback(),
        false => is_near(from),
    }
}

fn socket(own: Ipv4Addr) -> io::Result<Socket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    if own != Ipv4Addr::UNSPECIFIED {
        socket.set_multicast_if_v4(&own)?;
    }
    // Not over any router.
    socket.set_multicast_ttl_v4(1)?;
    socket.set_multicast_loop_v4(true)?;
    socket.set_read_timeout(Some(LOOK))?;
    Ok(socket)
}

/// Lets others find a service until it is dropped.
#[derive(Debug)]
pub struct Announcer {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Announcer {
    /// `own` is the address under which the service is reached, and `name` what others see.
    /// `made_up` stands for the name of the computer: letters, digits and hyphens.
    pub fn start(own: Ipv4Addr, port: u16, name: &str, made_up: &str) -> io::Result<Self> {
        Self::at(Place { own, group: GROUP }, port, name, made_up)
    }

    fn at(place: Place, port: u16, name: &str, made_up: &str) -> io::Result<Self> {
        let good = |c: char| c.is_ascii_alphanumeric() || c == '-';
        if !is_label(name) || !is_label(made_up) || !made_up.chars().all(good) || port == 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let service = Service {
            name: name.to_owned(),
            host: made_up.to_owned(),
            address: place.own.octets(),
            port,
        };
        let socket = socket(place.own)?;
        // Windows itself and others listen there, too.
        socket.set_reuse_address(true)?;
        #[cfg(unix)]
        socket.set_reuse_port(true)?;
        let at = match place.group.ip().is_multicast() {
            true => Ipv4Addr::UNSPECIFIED,
            false => place.own,
        };
        socket.bind(&SockAddr::from(SocketAddrV4::new(at, place.group.port())))?;
        if place.group.ip().is_multicast() {
            socket.join_multicast_v4(place.group.ip(), &place.own)?;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let ended = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("nearby-announce".into())
            .spawn(move || announce(&socket.into(), place, &service, &ended))?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for Announcer {
    /// Says goodbye, so that others do not show it any more.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn announce(socket: &UdpSocket, place: Place, service: &Service, stop: &AtomicBool) {
    let group = place.group;
    let all = packet::answer(service, For::Everybody);
    // Twice, as one may be lost (RFC 6762, 8.3).
    let begun = Instant::now();
    let mut announced = 0;
    let mut bytes = [0; LONGEST + 1];
    let (mut second, mut answers) = (Instant::now(), 0);
    while !stop.load(Ordering::Relaxed) {
        if announced < 2 && begun.elapsed() >= Duration::from_secs(announced) {
            let _ = socket.send_to(&all, group);
            announced += 1;
        }
        let (length, from) = match socket.recv_from(&mut bytes) {
            Ok((length, SocketAddr::V4(from))) => (length, from),
            Ok(_) => continue,
            Err(e) if is_wait(&e) => continue,
            // Windows tells here that somebody did not take an answer.
            Err(_) => {
                std::thread::sleep(LOOK);
                continue;
            }
        };
        if length > LONGEST || !hears(place.own, *from.ip()) {
            continue;
        }
        let Some(asked) = packet::asked(&bytes[..length], service) else {
            continue;
        };
        if second.elapsed() >= Duration::from_secs(1) {
            (second, answers) = (Instant::now(), 0);
        }
        answers += 1;
        if answers > MOST_ANSWERS {
            continue;
        }
        let _ = match from.port() == GROUP.port() {
            false => socket.send_to(&packet::answer(service, For::Simple(asked.id)), from),
            true if asked.alone => socket.send_to(&all, from),
            true => socket.send_to(&all, group),
        };
    }
    let _ = socket.send_to(&packet::answer(service, For::Goodbye), group);
}

fn is_wait(e: &io::Error) -> bool {
    use io::ErrorKind::{Interrupted, TimedOut, WouldBlock};
    matches!(e.kind(), Interrupted | TimedOut | WouldBlock)
}

/// A library that says that it is there. Nothing about it has been checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// What its owner calls it. Can be anything, so show it as text only.
    pub name: String,
    /// From where the answer came, and the port that it named.
    pub address: SocketAddrV4,
}

/// Asks the networks of these addresses of this computer, and collects the answers for a while.
/// Blocks for so long, or until `stop`.
pub fn find(own: &[Ipv4Addr], time: Duration, stop: &AtomicBool) -> io::Result<Vec<Found>> {
    let place = |own: &Ipv4Addr| Place {
        own: *own,
        group: GROUP,
    };
    find_at(&own.iter().map(place).collect::<Vec<_>>(), time, stop)
}

fn find_at(places: &[Place], time: Duration, stop: &AtomicBool) -> io::Result<Vec<Found>> {
    let mut sockets = Vec::new();
    let mut failed = None;
    for place in places {
        let made = socket(place.own).and_then(|socket| {
            // A port of our own: the answers come to it alone, and nothing else does.
            socket.bind(&SockAddr::from(SocketAddrV4::new(place.own, 0)))?;
            Ok(UdpSocket::from(socket))
        });
        match made {
            Ok(socket) => sockets.push((socket, *place)),
            Err(e) => failed = Some(e),
        }
    }
    if let (true, Some(e)) = (sockets.is_empty(), failed) {
        return Err(e);
    }
    let mut found: BTreeMap<SocketAddrV4, String> = BTreeMap::new();
    let begun = Instant::now();
    let mut sent = 0;
    let mut bytes = [0; LONGEST + 1];
    while begun.elapsed() < time && !stop.load(Ordering::Relaxed) {
        // Again after a second, as a question can be lost as well.
        if sent < 3 && begun.elapsed() >= Duration::from_secs(sent) {
            sent += 1;
            for (socket, place) in &sockets {
                let _ = socket.send_to(&packet::question(sent as u16), place.group);
            }
        }
        for (socket, place) in &sockets {
            // As many as are there, but not for ever.
            for _ in 0..MOST_FOUND {
                let Ok((length, SocketAddr::V4(from))) = socket.recv_from(&mut bytes) else {
                    break;
                };
                if length > LONGEST
                    || !hears(place.own, *from.ip())
                    || from.port() != place.group.port()
                {
                    continue;
                }
                for Told { name, port, there } in packet::told(&bytes[..length]) {
                    let at = SocketAddrV4::new(*from.ip(), port);
                    match there {
                        false => _ = found.remove(&at),
                        true if found.len() < MOST_FOUND || found.contains_key(&at) => {
                            found.insert(at, name);
                        }
                        true => {}
                    }
                }
            }
        }
    }
    let one = |(address, name)| Found { name, address };
    let mut out: Vec<Found> = found.into_iter().map(one).collect();
    out.sort_by(|a, b| a.name.cmp(&b.name).then(a.address.cmp(&b.address)));
    Ok(out)
}

/// The address of this computer in its network, if it has one that is not public.
pub fn near(address: Option<IpAddr>) -> Option<Ipv4Addr> {
    match address? {
        IpAddr::V4(ip) if is_near(ip) => Some(ip),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
