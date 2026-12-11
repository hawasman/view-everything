//! Destination names (CONTEXT.md): each address's reverse-DNS (PTR) name, looked up on a
//! thread of its own and cached, so asking never waits on the network. Only the addresses
//! asked for are looked up: the rows being shown. A failed lookup is remembered too, and the
//! address is shown instead.

use parking_lot::Mutex;
use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::Arc;
use std::thread;

/// Names remembered at most; past it, the answers are forgotten (lookups under way stay).
const CAPACITY: usize = 4096;

/// Looks up the name of an address; `None` when it has none or the lookup failed. May block.
pub type Lookup = Arc<dyn Fn(IpAddr) -> Option<String> + Send + Sync>;

enum Answer {
    Pending,
    Found(Arc<str>),
    Failed,
}

#[derive(Default)]
struct State {
    cache: HashMap<IpAddr, Answer>,
    /// Addresses asked for and not looked up yet, oldest first.
    queue: VecDeque<IpAddr>,
    /// A thread is looking the queue up.
    working: bool,
}

struct Inner {
    lookup: Lookup,
    state: Mutex<State>,
}

/// The names of Destinations.
#[derive(Clone)]
pub struct Names {
    inner: Arc<Inner>,
}

impl Names {
    /// Names looked up by `lookup`.
    pub fn new(lookup: impl Fn(IpAddr) -> Option<String> + Send + Sync + 'static) -> Names {
        Names {
            inner: Arc::new(Inner {
                lookup: Arc::new(lookup),
                state: Mutex::new(State::default()),
            }),
        }
    }

    /// Names from the system's resolver (reverse DNS); none where it cannot be asked.
    pub fn reverse_dns() -> Names {
        Names::new(reverse_dns)
    }

    /// The name of `address` if one was found. The first ask queues a lookup and answers
    /// `None`; so does every ask while it runs, and every ask after it failed.
    pub fn name(&self, address: IpAddr) -> Option<Arc<str>> {
        let mut state = self.inner.state.lock();
        match state.cache.get(&address) {
            Some(Answer::Found(name)) => return Some(name.clone()),
            Some(Answer::Pending | Answer::Failed) => return None,
            None => {}
        }
        if state.cache.len() >= CAPACITY {
            state.cache.retain(|_, e| matches!(e, Answer::Pending));
        }
        state.cache.insert(address, Answer::Pending);
        state.queue.push_back(address);
        if !state.working {
            state.working = true;
            let inner = self.inner.clone();
            let spawned = thread::Builder::new().name("ve-names".into()).spawn(move || work(&inner));
            if spawned.is_err() {
                state.working = false;
            }
        }
        None
    }
}

/// Looks up the queue until it is empty.
fn work(inner: &Inner) {
    loop {
        let address = {
            let mut state = inner.state.lock();
            let Some(address) = state.queue.pop_front() else {
                state.working = false;
                return;
            };
            address
        };
        let answer = match (inner.lookup)(address) {
            Some(name) if !name.is_empty() => Answer::Found(name.trim_end_matches('.').into()),
            _ => Answer::Failed,
        };
        inner.state.lock().cache.insert(address, answer);
    }
}

/// The PTR name of `address` from the system's resolver (`getnameinfo` with `NI_NAMEREQD`).
#[cfg(unix)]
fn reverse_dns(address: IpAddr) -> Option<String> {
    use std::ffi::CStr;
    use std::mem::{size_of, zeroed};
    // SAFETY: plain-data socket address structs, all-zero is a valid value of each.
    let (mut v4, mut v6): (libc::sockaddr_in, libc::sockaddr_in6) = unsafe { (zeroed(), zeroed()) };
    let (pointer, length) = match address {
        IpAddr::V4(ip) => {
            v4.sin_family = libc::AF_INET as libc::sa_family_t;
            v4.sin_addr.s_addr = u32::from_ne_bytes(ip.octets());
            (&raw const v4 as *const libc::sockaddr, size_of::<libc::sockaddr_in>())
        }
        IpAddr::V6(ip) => {
            v6.sin6_family = libc::AF_INET6 as libc::sa_family_t;
            v6.sin6_addr.s6_addr = ip.octets();
            (&raw const v6 as *const libc::sockaddr, size_of::<libc::sockaddr_in6>())
        }
    };
    let mut host = [0 as libc::c_char; 1025];
    // SAFETY: `pointer` and `length` describe a live socket address; `host` is a writable
    // buffer of the length passed; no service is asked for.
    let status = unsafe {
        libc::getnameinfo(
            pointer,
            length as libc::socklen_t,
            host.as_mut_ptr(),
            host.len() as libc::socklen_t,
            std::ptr::null_mut(),
            0,
            libc::NI_NAMEREQD,
        )
    };
    if status != 0 {
        return None;
    }
    // SAFETY: getnameinfo wrote a NUL-terminated name into `host`.
    let name = unsafe { CStr::from_ptr(host.as_ptr()) };
    name.to_str().ok().map(str::to_owned)
}

#[cfg(not(unix))]
fn reverse_dns(_: IpAddr) -> Option<String> {
    None
}
