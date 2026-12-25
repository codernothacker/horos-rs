//! Announces on this computer alone for some seconds, or looks around there. To compare with
//! other programs for DNS-SD: `nearby announce 10` and `nearby find 2`.

use std::net::Ipv4Addr;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

fn main() -> std::io::Result<()> {
    let own = Ipv4Addr::LOCALHOST;
    let mut words = std::env::args().skip(1);
    let what = words.next().unwrap_or_default();
    let seconds = words.next().and_then(|n| n.parse().ok()).unwrap_or(3);
    let time = Duration::from_secs(seconds);
    if what == "announce" {
        let _announcer = viewer_nearby::Announcer::start(own, 3333, "Ward 3", "viewer-ab")?;
        std::thread::sleep(time);
        return Ok(());
    }
    for found in viewer_nearby::find(&[own], time, &AtomicBool::new(false))? {
        println!("{} at {}", found.name, found.address);
    }
    Ok(())
}
