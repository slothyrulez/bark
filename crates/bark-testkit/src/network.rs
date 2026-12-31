//! A network between two machines that behaves badly on command. For anything that speaks UDP.

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long it takes at most to notice that the test is over.
const TICK: Duration = Duration::from_millis(20);

/// An address of this computer that no other test uses, and neither the next port.
pub fn own_address() -> SocketAddr {
    static USED: AtomicU16 = AtomicU16::new(0);
    // Ids have at most 22 bits.
    let [_, a, b, c] = (std::process::id() << 1).to_be_bytes();
    let number = USED.fetch_add(1, Ordering::Relaxed);
    // A Mac has only the addresses that somebody gave it: `sudo ifconfig lo0 alias 127.0.0.2 up`, and so
    // for 3, 9, 10 and 77. So there the port is what no other test has.
    if cfg!(target_os = "macos") {
        let ip = Ipv4Addr::new(127, 0, 0, 2 + (number % 2) as u8);
        let port = 20_000 + (std::process::id() % 450) as u16 * 64 + 2 * number;
        return (ip, port).into();
    }
    // Each pair of them is like two machines.
    let ip = Ipv4Addr::new(127, a | 0x80, b, c | (number % 2) as u8);
    (ip, 20_000 + 2 * number).into()
}

/// What happens to packets on their way.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Weather {
    /// How many get lost, from 0 to 1.
    pub lost: f64,
    /// How long each one takes.
    pub late: Duration,
    /// Each one takes up to this much longer, so later ones overtake it.
    pub mixed: Duration,
    /// How many bytes get through in a second. What comes faster waits, and gets lost once more than
    /// [`QUEUE`] waits. `None` for as many as come.
    pub bytes_a_second: Option<u32>,
}

/// How many bytes wait before a line that is too slow for them, as in a router.
const QUEUE: f64 = 65_536.0;

impl Weather {
    pub const GOOD: Self = Self {
        lost: 0.0,
        late: Duration::ZERO,
        mixed: Duration::ZERO,
        bytes_a_second: None,
    };
    /// Nothing arrives.
    pub const SILENT: Self = Self {
        lost: 1.0,
        ..Self::GOOD
    };
}

/// Each machine takes the other one to be at an address of this network. It starts in good weather.
#[derive(Debug)]
pub struct Network {
    pub to_one: Way,
    pub to_other: Way,
}

impl Network {
    pub fn between(one: SocketAddr, other: SocketAddr) -> Self {
        // Not where the tests put their machines, so that these have to know the address.
        let [near_one, near_other] =
            [(); 2].map(|()| Arc::new(UdpSocket::bind("127.0.0.77:0").expect("a free port")));
        Self {
            to_one: Way::open(near_other.clone(), near_one.clone(), one),
            to_other: Way::open(near_one, near_other, other),
        }
    }

    /// Both ways.
    pub fn set(&self, weather: Weather) {
        self.to_one.set(weather);
        self.to_other.set(weather);
    }
}

/// One of the two directions.
#[derive(Debug)]
pub struct Way {
    at: SocketAddr,
    weather: Arc<Mutex<Weather>>,
    lost: Arc<AtomicUsize>,
    is_over: Arc<AtomicBool>,
}

impl Way {
    /// What comes in at `from` leaves at `through`, for `to`.
    fn open(from: Arc<UdpSocket>, through: Arc<UdpSocket>, to: SocketAddr) -> Self {
        let way = Self {
            at: from.local_addr().expect("it is bound"),
            weather: Arc::new(Mutex::new(Weather::GOOD)),
            lost: Arc::default(),
            is_over: Arc::default(),
        };
        let (weather, lost) = (way.weather.clone(), way.lost.clone());
        let is_over = way.is_over.clone();
        std::thread::spawn(move || carry(&from, &through, to, &weather, &lost, &is_over));
        way
    }

    /// Where to send what shall go this way.
    pub fn at(&self) -> SocketAddr {
        self.at
    }

    /// For the packets that come from now on.
    pub fn set(&self, weather: Weather) {
        *self.weather.lock().expect("no test panics with it") = weather;
    }

    /// How many packets it has lost so far.
    pub fn lost(&self) -> usize {
        self.lost.load(Ordering::Relaxed)
    }
}

impl Drop for Way {
    fn drop(&mut self) {
        self.is_over.store(true, Ordering::Relaxed);
    }
}

fn carry(
    from: &UdpSocket,
    through: &UdpSocket,
    to: SocketAddr,
    weather: &Mutex<Weather>,
    lost: &AtomicUsize,
    is_over: &AtomicBool,
) {
    // By the time they are due, and by their number, so that equal times keep their order.
    let mut waiting: BTreeMap<(Instant, u64), Vec<u8>> = BTreeMap::new();
    let mut packet = [0; 65536];
    let mut dice = Dice(0x5EED);
    // When the last one that waits before a slow line is through.
    let mut through_at = Instant::now();
    for number in 0.. {
        if is_over.load(Ordering::Relaxed) {
            return;
        }
        let next = waiting.first_key_value().map(|((due, _), _)| *due);
        let pause = next.map_or(TICK, |due| due.saturating_duration_since(Instant::now()));
        if !pause.is_zero() {
            let pause = pause.min(TICK);
            from.set_read_timeout(Some(pause)).expect("not zero");
            if let Ok(size) = from.recv(&mut packet) {
                let weather = *weather.lock().expect("no test panics with it");
                let now = Instant::now();
                let takes = |bytes: f64| {
                    let rate = weather.bytes_a_second.map_or(f64::INFINITY, f64::from);
                    Duration::from_secs_f64(bytes / rate)
                };
                let has_room = through_at.saturating_duration_since(now) <= takes(QUEUE);
                let is_slow = weather.bytes_a_second.is_some();
                if dice.roll() >= weather.lost && (has_room || !is_slow) {
                    through_at = through_at.max(now) + takes(size as f64);
                    let late = weather.late + weather.mixed.mul_f64(dice.roll());
                    let due = if is_slow { through_at } else { now } + late;
                    waiting.insert((due, number), packet[..size].to_vec());
                } else {
                    lost.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
        while let Some(first) = waiting.first_entry() {
            if first.key().0 > Instant::now() {
                break;
            }
            let _ = through.send_to(&first.remove(), to);
        }
    }
}

/// The same numbers in every run (xorshift), from 0 up to 1.
struct Dice(u64);

impl Dice {
    fn roll(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        f64::from((self.0 >> 32) as u32) / (f64::from(u32::MAX) + 1.0)
    }
}
