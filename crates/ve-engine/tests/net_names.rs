//! Destination names (#128): reverse-DNS lookups run off the caller's thread, are cached, and a
//! failed one leaves the address to be shown.

use std::net::IpAddr;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use ve_engine::net::names::Names;

fn wait_for<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(value) = ready() {
            return value;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn asking_never_waits_for_a_lookup_and_a_failure_falls_back_to_the_address() {
    // Each lookup waits until the test lets it go, like a slow resolver.
    let (release, gate) = mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let names = {
        let asked = asked.clone();
        Names::new(move |address: IpAddr| {
            asked.lock().unwrap().push(address);
            gate.lock().unwrap().recv().ok()?;
            (address == "93.184.216.34".parse::<IpAddr>().unwrap()).then(|| "example.com.".to_owned())
        })
    };
    let (known, unknown): (IpAddr, IpAddr) = ("93.184.216.34".parse().unwrap(), "203.0.113.9".parse().unwrap());

    let started = Instant::now();
    assert_eq!(names.name(known), None, "the first ask answers at once");
    assert_eq!(names.name(unknown), None);
    assert_eq!(names.name(known), None, "still looking it up");
    assert!(started.elapsed() < Duration::from_millis(500), "asking blocked on the lookup");

    release.send(()).unwrap();
    release.send(()).unwrap();
    let name = wait_for("the name", || names.name(known));
    assert_eq!(&*name, "example.com");
    // The failed one stays failed (the address is shown), without being looked up again.
    wait_for("the failed lookup", || (asked.lock().unwrap().len() == 2).then_some(()));
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(names.name(unknown), None);
    assert_eq!(asked.lock().unwrap().len(), 2, "each address is looked up once");
}
