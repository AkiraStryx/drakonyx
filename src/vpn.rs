//! A WireGuard tunnel for Drakonyx alone. The web engine is pointed at a small SOCKS proxy on this PC,
//! and this sends its traffic through the tunnel. While the VPN is on, nothing goes around it: if the
//! tunnel is down, connections wait and then fail. No driver or administrator rights are needed.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use boringtun::{noise::{Tunn, TunnResult}, x25519::{PublicKey, StaticSecret}};
use mio::{net::{TcpListener, TcpStream, UdpSocket}, Events, Interest, Poll, Token, Waker};
use smoltcp::{
    iface::{Config, Interface, SocketHandle, SocketSet},
    phy::{self, Device, DeviceCapabilities, Medium},
    socket::{dns, tcp},
    time::Instant as Moment,
    wire::{DnsQueryType, HardwareAddress, IpAddress, IpCidr},
};
use std::{
    collections::{HashMap, VecDeque}, io::{self, ErrorKind, Read, Write}, net::{Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, ToSocketAddrs},
    sync::{mpsc, Arc, Mutex}, time::{Duration, Instant},
};

/// Every NordLynx client has this address inside the tunnel, and these are NordVPN's DNS servers.
const INSIDE: Ipv4Addr = Ipv4Addr::new(10, 5, 0, 2);
const DNS: [Ipv4Addr; 2] = [Ipv4Addr::new(103, 86, 96, 100), Ipv4Addr::new(103, 86, 99, 100)];
/// Small enough to fit in one packet on nearly every connection.
const MTU: usize = 1380;
const RECEIVE: usize = 256 * 1024;
const SEND: usize = 64 * 1024;
/// How long a server gets to answer before the next is tried.
const ANSWER: Duration = Duration::from_secs(6);
/// How long a page waits for the tunnel or for the other side.
const PATIENCE: Duration = Duration::from_secs(25);
const REMEMBER_NAMES: Duration = Duration::from_secs(60);
/// How long a connection the client has finished with may stay silent.
const FORGOTTEN: Duration = Duration::from_secs(60);
/// With a limit, nobody is handed less than this at once: it fills a packet.
const LEAST: f64 = 1400.0;
const LISTENER: Token = Token(0);
const TUNNEL: Token = Token(1);
const WAKE: Token = Token(2);

#[derive(Clone, Debug, PartialEq)]
pub struct Server {
    pub name: String,
    pub address: SocketAddrV4,
    pub key: [u8; 32],
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Off,
    Connecting,
    /// The name of the server.
    On(String),
    /// No server answers. It keeps trying, and nothing gets through meanwhile.
    Failing,
}

enum Order {
    Direct,
    /// Hold connections until a tunnel is ready.
    Hold,
    Tunnel { key: [u8; 32], servers: Vec<Server> },
    Dialled(usize, io::Result<std::net::TcpStream>),
    Limit(Option<u64>),
    #[cfg(test)]
    Dns(Ipv4Addr),
}

pub struct Vpn {
    pub port: u16,
    orders: mpsc::Sender<Order>,
    waker: Arc<Waker>,
    status: Arc<Mutex<Status>>,
    /// Whether the normal connection may be used. Changed at once, so no new attempt starts. One that is
    /// already waiting for its answer still ends as it would, and is then dropped unused.
    direct: Arc<AtomicBool>,
    /// Bytes that came down and went up.
    #[cfg_attr(not(test), allow(dead_code))]
    moved: [Arc<AtomicU64>; 2],
}

impl Vpn {
    /// Starts the proxy, holding every connection until told what to do. `changed` is called from
    /// another thread when the status changes.
    pub fn start(changed: impl Fn() + Send + 'static) -> io::Result<Vpn> {
        let poll = Poll::new()?;
        let mut listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))?;
        poll.registry().register(&mut listener, LISTENER, Interest::READABLE)?;
        let waker = Arc::new(Waker::new(poll.registry(), WAKE)?);
        let (orders, inbox) = mpsc::channel();
        let status = Arc::new(Mutex::new(Status::Connecting));
        let direct = Arc::new(AtomicBool::new(false));
        let (down, up) = (Bucket::new(), Bucket::new());
        let moved = [down.moved.clone(), up.moved.clone()];
        let vpn = Vpn { port: listener.local_addr()?.port(), orders: orders.clone(), waker: waker.clone(), status: status.clone(), direct: direct.clone(), moved };
        let now = Instant::now();
        let mut device = Packets::default();
        let mut config = Config::new(HardwareAddress::Ip);
        // Makes name lookups and connections hard to forge.
        config.random_seed = std::hash::BuildHasher::hash_one(&std::hash::RandomState::new(), 1);
        let mut iface = Interface::new(config, &mut device, Moment::from_micros(0));
        iface.update_ip_addrs(|a| { let _ = a.push(IpCidr::new(IpAddress::Ipv4(INSIDE), 32)); });
        let _ = iface.routes_mut().add_default_ipv4_route(INSIDE);
        let mut sockets = SocketSet::new(vec![]);
        let names = sockets.add(dns::Socket::new(&DNS.map(IpAddress::Ipv4), vec![]));
        let worker = Worker {
            poll, listener, inbox, orders, waker, status, direct, changed: Box::new(changed), mode: Mode::Hold, conns: HashMap::new(), next: 10,
            start: now, device, iface, sockets, names, known: HashMap::new(), leaving: vec![], down, up, turn: 0,
            port: 49152 + (std::hash::BuildHasher::hash_one(&std::hash::RandomState::new(), 0) % 16000) as u16,
        };
        std::thread::Builder::new().name("vpn".into()).spawn(move || worker.run())?;
        Ok(vpn)
    }

    fn send(&self, order: Order) {
        let _ = self.orders.send(order);
        let _ = self.waker.wake();
    }
    /// Traffic goes straight to the internet.
    pub fn off(&self) {
        self.direct.store(true, Ordering::SeqCst);
        self.send(Order::Direct);
    }
    /// Holds all traffic: the VPN is wanted, but the servers aren't known yet.
    pub fn hold(&self) {
        self.direct.store(false, Ordering::SeqCst);
        self.send(Order::Hold);
    }
    pub fn on(&self, key: [u8; 32], servers: Vec<Server>) {
        self.direct.store(false, Ordering::SeqCst);
        self.send(Order::Tunnel { key, servers });
    }
    pub fn status(&self) -> Status {
        self.status.lock().map(|s| s.clone()).unwrap_or(Status::Failing)
    }
    /// The most that all connections together may bring down, and separately send up, in a second.
    /// It can change at any time, and nothing is cut off.
    pub fn limit(&self, bytes_per_second: Option<u64>) {
        self.send(Order::Limit(bytes_per_second));
    }
    /// Bytes relayed since the start: down, up.
    #[cfg(test)]
    pub fn moved(&self) -> (u64, u64) {
        (self.moved[0].load(Ordering::Relaxed), self.moved[1].load(Ordering::Relaxed))
    }
}

/// What may be moved one way. It fills at the speed of the limit, and holds a fifth of a second of it.
struct Bucket {
    /// Bytes per second.
    rate: Option<f64>,
    level: f64,
    filled: Instant,
    /// What each connection may take in this round.
    share: usize,
    moved: Arc<AtomicU64>,
}
impl Bucket {
    fn new() -> Bucket {
        Bucket { rate: None, level: 0.0, filled: Instant::now(), share: usize::MAX, moved: Default::default() }
    }
    fn set(&mut self, rate: Option<u64>) {
        self.fill();
        self.rate = rate.map(|r| r.max(1024) as f64);
    }
    fn fill(&mut self) {
        if let Some(rate) = self.rate {
            self.level = (self.level + rate * self.filled.elapsed().as_secs_f64()).min((rate / 5.0).max(2.0 * LEAST));
        }
        self.filled = Instant::now();
    }
    /// Enough to be worth a round: handing out every few bytes as they come would keep the processor busy.
    fn enough(rate: f64) -> f64 {
        (rate / 20.0).max(LEAST)
    }
    /// Starts a round in which `short` connections are known to want more. Returns whether there is anything to share.
    fn round(&mut self, short: usize) -> bool {
        let Some(rate) = self.rate else {
            self.share = usize::MAX;
            return false;
        };
        self.fill();
        let open = self.level >= Self::enough(rate);
        self.share = if open { (self.level / short.max(1) as f64).max(LEAST) as usize } else { 0 };
        open
    }
    /// What the next connection may take.
    fn part(&self) -> usize {
        match self.rate {
            None => usize::MAX,
            Some(_) if self.level < LEAST => 0,
            Some(_) => self.share.min(self.level as usize),
        }
    }
    fn take(&mut self, n: usize, left: &mut usize) {
        self.moved.fetch_add(n as u64, Ordering::Relaxed);
        if self.rate.is_some() {
            self.level -= n as f64;
            *left -= n;
        }
    }
    /// How long until the next round.
    fn delay(&self) -> Duration {
        let rate = self.rate.unwrap_or(f64::MAX);
        Duration::from_secs_f64(((Self::enough(rate) - self.level) / rate).clamp(0.001, 2.0))
    }
}

/// The network card of the tunnel: queues of packets that go in and out of the encryption.
#[derive(Default)]
struct Packets {
    incoming: VecDeque<Vec<u8>>,
    outgoing: VecDeque<Vec<u8>>,
}
struct Incoming(Vec<u8>);
struct Outgoing<'a>(&'a mut VecDeque<Vec<u8>>);
impl phy::RxToken for Incoming {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(&self.0)
    }
}
impl phy::TxToken for Outgoing<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut packet = vec![0; len];
        let result = f(&mut packet);
        self.0.push_back(packet);
        result
    }
}
impl Device for Packets {
    type RxToken<'a> = Incoming;
    type TxToken<'a> = Outgoing<'a>;
    fn receive(&mut self, _: Moment) -> Option<(Incoming, Outgoing<'_>)> {
        self.incoming.pop_front().map(|p| (Incoming(p), Outgoing(&mut self.outgoing)))
    }
    fn transmit(&mut self, _: Moment) -> Option<Outgoing<'_>> {
        (self.outgoing.len() < 256).then_some(Outgoing(&mut self.outgoing))
    }
    fn capabilities(&self) -> DeviceCapabilities {
        let mut c = DeviceCapabilities::default();
        c.medium = Medium::Ip;
        c.max_transmission_unit = MTU;
        c
    }
}

enum Mode { Direct, Hold, Tunnel(Box<Tunnel>) }

struct Tunnel {
    key: [u8; 32],
    servers: Vec<Server>,
    at: usize,
    /// Servers in a row that did not answer.
    failed: usize,
    socket: UdpSocket,
    crypto: Tunn,
    up: bool,
    /// When a handshake that is still unanswered was sent.
    asked: Option<Instant>,
    timers: Instant,
}

impl Tunnel {
    fn new(poll: &Poll, key: [u8; 32], servers: Vec<Server>) -> io::Result<Tunnel> {
        let mut socket = UdpSocket::bind(SocketAddr::from(([0, 0, 0, 0], 0)))?;
        roomier(&socket);
        poll.registry().register(&mut socket, TUNNEL, Interest::READABLE)?;
        let crypto = crypto(&key, &servers[0]);
        let mut t = Tunnel { key, servers, at: 0, failed: 0, socket, crypto, up: false, asked: None, timers: Instant::now() };
        t.greet();
        Ok(t)
    }

    fn greet(&mut self) {
        let mut buf = [0; 256];
        self.asked = Some(Instant::now());
        if let TunnResult::WriteToNetwork(p) = self.crypto.format_handshake_initiation(&mut buf, true) {
            let _ = self.socket.send_to(p, self.servers[self.at].address.into());
        }
    }

    fn next_server(&mut self) {
        self.failed += 1;
        self.at = (self.at + 1) % self.servers.len();
        self.crypto = crypto(&self.key, &self.servers[self.at]);
        self.up = false;
        self.greet();
    }

    fn encrypt(&mut self, packet: &[u8]) {
        let mut buf = [0; 2048];
        if let TunnResult::WriteToNetwork(p) = self.crypto.encapsulate(packet, &mut buf) {
            if p.first() == Some(&1) {
                self.asked.get_or_insert_with(Instant::now);
            }
            let _ = self.socket.send_to(p, self.servers[self.at].address.into());
        }
    }

    /// Takes in what has arrived.
    /// Returns whether there may be more.
    fn receive(&mut self, device: &mut Packets) -> bool {
        let (mut from, mut to) = ([0; 2048], [0; 2048]);
        let server = SocketAddr::from(self.servers[self.at].address);
        // Limited, so that a fast download can't starve everything else.
        for _ in 0..1024 {
            let n = match self.socket.recv_from(&mut from) {
                Ok((n, who)) if who == server => n,
                Ok(_) => continue,
                Err(e) if e.kind() == ErrorKind::WouldBlock => return false,
                Err(_) => continue, // Windows reports an unreachable server here
            };
            let mut input = &from[..n];
            loop {
                match self.crypto.decapsulate(None, input, &mut to) {
                    TunnResult::WriteToNetwork(p) => {
                        let _ = self.socket.send_to(p, server);
                        input = &[]; // there may be more to send
                        self.arrived();
                        continue;
                    }
                    TunnResult::WriteToTunnelV4(p, _) => {
                        device.incoming.push_back(p.to_vec());
                        self.arrived();
                    }
                    TunnResult::WriteToTunnelV6(..) => self.arrived(),
                    TunnResult::Done if n > 0 && input.first() == Some(&4) => self.arrived(), // a keepalive
                    _ => {}
                }
                break;
            }
        }
        true
    }

    /// Something the server had encrypted for us was accepted.
    fn arrived(&mut self) {
        if self.crypto.time_since_last_handshake().is_some() {
            (self.up, self.failed, self.asked) = (true, 0, None);
        }
    }

    /// Returns whether it had to give up on the server and move to another.
    fn tick(&mut self) -> bool {
        if self.timers.elapsed() >= Duration::from_millis(250) {
            self.timers = Instant::now();
            let mut buf = [0; 256];
            match self.crypto.update_timers(&mut buf) {
                TunnResult::WriteToNetwork(p) => {
                    if p.first() == Some(&1) {
                        self.asked.get_or_insert_with(Instant::now);
                    }
                    let _ = self.socket.send_to(p, self.servers[self.at].address.into());
                }
                // The session ran out, such as while the PC slept.
                TunnResult::Err(_) => if self.asked.is_none() {
                    self.greet();
                },
                _ => {}
            }
        }
        if self.asked.is_some_and(|t| t.elapsed() > ANSWER) {
            self.next_server();
            return true;
        }
        false
    }

    fn status(&self) -> Status {
        match (self.up, self.failed >= self.servers.len()) {
            (true, _) => Status::On(self.servers[self.at].name.clone()),
            (_, true) => Status::Failing,
            _ => Status::Connecting,
        }
    }
}

fn crypto(key: &[u8; 32], server: &Server) -> Tunn {
    Tunn::new(StaticSecret::from(*key), PublicKey::from(server.key), None, Some(25), 1, None)
}

/// Lets Windows queue more than its default 64 KB, which a fast connection overflows.
fn roomier(socket: &impl std::os::windows::io::AsRawSocket) {
    use windows::Win32::Networking::WinSock::{setsockopt, SOCKET, SOL_SOCKET, SO_RCVBUF};
    unsafe { setsockopt(SOCKET(socket.as_raw_socket() as usize), SOL_SOCKET, SO_RCVBUF, Some(&(2i32 << 20).to_ne_bytes())) };
}

enum Host { Name(String), Address(SocketAddr) }

enum Stage {
    Greeting,
    Request,
    /// Waiting for the tunnel.
    Waiting(Host, u16),
    Dialling,
    Resolving(dns::QueryHandle, String, u16),
    Connecting(SocketHandle),
    Tunnelled(SocketHandle),
    Direct(Pair),
    /// Send the refusal, then close.
    Over,
}

struct Pair { remote: TcpStream, up: Pipe, down: Pipe }

/// Copies one way between two sockets.
#[derive(Default)]
struct Pipe { buf: Vec<u8>, at: usize, ended: bool, closed: bool, full: bool, short: bool }
impl Pipe {
    /// Returns whether anything moved.
    fn pump(&mut self, from: &mut TcpStream, to: &mut TcpStream, limit: &mut Bucket) -> io::Result<bool> {
        let (mut moved, mut left) = (false, limit.part());
        self.short = false;
        for _ in 0..32 {
            if self.at == self.buf.len() {
                self.at = 0;
                if !self.ended && left == 0 {
                    match more(from)? {
                        Waiting::End => (self.ended, moved) = (true, true),
                        waiting => {
                            self.short = matches!(waiting, Waiting::Data);
                            self.buf = vec![];
                            return Ok(moved);
                        }
                    }
                }
                self.buf.resize(if self.ended { 0 } else { left.min(32 * 1024) }, 0);
                if self.ended {
                    if !std::mem::replace(&mut self.closed, true) {
                        let _ = to.shutdown(Shutdown::Write);
                    }
                    return Ok(moved);
                }
                match ready(from.read(&mut self.buf))? {
                    Some(n) => {
                        self.ended = n == 0;
                        limit.take(n, &mut left);
                        self.buf.truncate(n);
                    }
                    None => {
                        self.buf = vec![]; // an idle connection keeps no buffer
                        return Ok(moved);
                    }
                }
                moved = true;
            } else {
                let wrote = ready(to.write(&self.buf[self.at..]))?;
                self.full = wrote.is_none();
                match wrote {
                    Some(n) => self.at += n,
                    None => return Ok(moved),
                }
                moved = true;
            }
        }
        Ok(moved)
    }
}

/// `None` if there is nothing to do right now.
fn ready(r: io::Result<usize>) -> io::Result<Option<usize>> {
    match r {
        Ok(n) => Ok(Some(n)),
        Err(e) if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::NotConnected => Ok(None),
        Err(e) if e.kind() == ErrorKind::Interrupted => Ok(None),
        Err(e) => Err(e),
    }
}

/// Whether something waits to be read that the limit doesn't allow yet. The end is not held back.
fn more(from: &TcpStream) -> io::Result<Waiting> {
    Ok(match ready(from.peek(&mut [0]))? {
        None => Waiting::Nothing,
        Some(0) => Waiting::End,
        Some(_) => Waiting::Data,
    })
}
enum Waiting { Nothing, End, Data }

struct Conn {
    client: TcpStream,
    stage: Stage,
    input: Vec<u8>,
    since: Instant,
    client_ended: bool,
    told_client: bool,
    /// What the client, and the other side, are watched for.
    watched: [Option<Interest>; 2],
    /// Whether there was more to bring down, or to send up, than the limit allows.
    short: (bool, bool),
    moved: Instant,
    /// Where the tunnel is connecting it to.
    to: Option<IpAddress>,
}

const ACCEPTED: [u8; 10] = [5, 0, 0, 1, 0, 0, 0, 0, 0, 0];
const REFUSED: [u8; 10] = [5, 4, 0, 1, 0, 0, 0, 0, 0, 0];

struct Worker {
    poll: Poll,
    listener: TcpListener,
    inbox: mpsc::Receiver<Order>,
    orders: mpsc::Sender<Order>,
    waker: Arc<Waker>,
    status: Arc<Mutex<Status>>,
    direct: Arc<AtomicBool>,
    changed: Box<dyn Fn() + Send>,
    mode: Mode,
    conns: HashMap<usize, Conn>,
    next: usize,
    start: Instant,
    device: Packets,
    iface: Interface,
    sockets: SocketSet<'static>,
    names: SocketHandle,
    known: HashMap<String, (IpAddress, Instant)>,
    /// Closed connections whose last packets still have to go out.
    leaving: Vec<(SocketHandle, Instant)>,
    port: u16,
    down: Bucket,
    up: Bucket,
    /// Who goes first when there is a limit.
    turn: usize,
}

impl Worker {
    fn run(mut self) {
        let mut events = Events::with_capacity(256);
        let mut again = false;
        loop {
            let wait = if again { Some(Duration::ZERO) } else { self.wait() };
            let _ = self.poll.poll(&mut events, wait);
            again = false;
            loop {
                match self.inbox.try_recv() {
                    Ok(order) => self.obey(order),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(_) => return,
                }
            }
            self.accept();
            if let Mode::Tunnel(t) = &mut self.mode {
                again |= t.receive(&mut self.device);
                let was_up = t.up;
                if t.tick() && was_up {
                    self.drop_open(); // they belong to the address of the old server
                }
            }
            self.exchange();
            let mut ids: Vec<usize> = self.conns.keys().copied().collect();
            ids.sort_unstable();
            let short = |f: fn(&Conn) -> bool| self.conns.values().filter(|c| f(c)).count();
            if self.down.round(short(|c| c.short.0)) | self.up.round(short(|c| c.short.1)) && !ids.is_empty() {
                self.turn = self.turn.wrapping_add(1);
                let first = self.turn % ids.len();
                ids.rotate_left(first);
            }
            for id in ids {
                again |= self.advance(id);
            }
            self.exchange();
            self.publish();
        }
    }

    fn now(&self) -> Moment {
        Moment::from_micros(self.start.elapsed().as_micros() as i64)
    }

    /// How long to sleep if nothing happens.
    fn wait(&mut self) -> Option<Duration> {
        let waiting = self.conns.values().any(|c| !matches!(c.stage, Stage::Tunnelled(_) | Stage::Direct(_)));
        let ending = self.conns.values().any(|c| c.client_ended);
        let mut wait = waiting.then_some(Duration::from_millis(500)).or(ending.then_some(Duration::from_secs(5)));
        // Whoever the limit stopped isn't watched, so the clock has to bring it back.
        for (bucket, short) in [(&self.down, self.conns.values().any(|c| c.short.0)), (&self.up, self.conns.values().any(|c| c.short.1))] {
            if short {
                wait = Some(wait.map_or(bucket.delay(), |w| w.min(bucket.delay())));
            }
        }
        if let Mode::Tunnel(t) = &self.mode {
            // The key exchange and keepalives need a regular, but not frequent, look.
            let tick = if t.up && t.asked.is_none() && !waiting { 1000 } else { 250 };
            wait = Some(wait.map_or(Duration::from_millis(tick), |w| w.min(Duration::from_millis(tick))));
            let now = self.now();
            if let Some(d) = self.iface.poll_delay(now, &self.sockets) {
                // Never quite zero: a full queue would otherwise spin.
                wait = wait.map(|w| w.min(Duration::from_micros(d.total_micros().max(500))));
            }
        }
        wait
    }

    /// Moves packets between the connections and the encryption.
    fn exchange(&mut self) {
        let Mode::Tunnel(t) = &mut self.mode else { return };
        for _ in 0..8 {
            let now = Moment::from_micros(self.start.elapsed().as_micros() as i64);
            self.iface.poll(now, &mut self.device, &mut self.sockets);
            if self.device.outgoing.is_empty() {
                break;
            }
            for packet in self.device.outgoing.drain(..) {
                t.encrypt(&packet);
            }
        }
        let sockets = &mut self.sockets;
        self.leaving.retain(|(h, since)| {
            let over = match sockets.get::<tcp::Socket>(*h).state() {
                tcp::State::Closed => true,
                // The last acknowledgement goes out after a short delay.
                tcp::State::TimeWait => since.elapsed() > Duration::from_millis(100),
                _ => since.elapsed() > Duration::from_secs(5),
            };
            if over {
                sockets.remove(*h);
            }
            !over
        });
    }

    fn publish(&mut self) {
        let status = match &self.mode {
            Mode::Direct => Status::Off,
            Mode::Hold => Status::Connecting,
            Mode::Tunnel(t) => t.status(),
        };
        let changed = self.status.lock().is_ok_and(|mut s| std::mem::replace(&mut *s, status.clone()) != status);
        if changed {
            (self.changed)();
        }
    }

    fn obey(&mut self, order: Order) {
        let mode = match order {
            Order::Direct => Mode::Direct,
            Order::Hold => Mode::Hold,
            Order::Tunnel { servers, .. } if servers.is_empty() => Mode::Hold,
            Order::Tunnel { key, servers } => match Tunnel::new(&self.poll, key, servers) {
                Ok(t) => Mode::Tunnel(Box::new(t)),
                Err(_) => Mode::Hold,
            },
            Order::Dialled(id, result) => return self.dialled(id, result),
            Order::Limit(rate) => {
                self.down.set(rate);
                return self.up.set(rate);
            }
            #[cfg(test)]
            Order::Dns(a) => return self.sockets.get_mut::<dns::Socket>(self.names).update_servers(&[IpAddress::Ipv4(a)]),
        };
        // Nothing may carry on over the previous route.
        self.drop_open();
        self.known.clear();
        self.device = Packets::default();
        for (h, _) in self.leaving.drain(..) {
            self.sockets.remove(h);
        }
        if let Mode::Tunnel(old) = &mut self.mode {
            let _ = self.poll.registry().deregister(&mut old.socket);
        }
        self.mode = mode;
    }

    /// Closes every connection that has started to use a route.
    fn drop_open(&mut self) {
        let open: Vec<usize> = self.conns.iter()
            .filter(|(_, c)| !matches!(c.stage, Stage::Greeting | Stage::Request | Stage::Waiting(..))).map(|(id, _)| *id).collect();
        for id in open {
            self.close(id);
        }
    }

    fn close(&mut self, id: usize) {
        let Some(mut c) = self.conns.remove(&id) else { return };
        let _ = self.poll.registry().deregister(&mut c.client);
        match c.stage {
            Stage::Connecting(h) | Stage::Tunnelled(h) => {
                let s = self.sockets.get_mut::<tcp::Socket>(h);
                if c.client_ended && c.told_client { s.close() } else { s.abort() }
                self.leaving.push((h, Instant::now()));
            }
            Stage::Resolving(q, ..) => self.sockets.get_mut::<dns::Socket>(self.names).cancel_query(q),
            Stage::Direct(mut p) => {
                let _ = self.poll.registry().deregister(&mut p.remote);
            }
            _ => {}
        }
    }

    fn accept(&mut self) {
        while let Ok((mut client, from)) = self.listener.accept() {
            let id = self.next;
            self.next += 1;
            let _ = client.set_nodelay(true);
            if from.ip().is_loopback() && self.poll.registry().register(&mut client, Token(id), Interest::READABLE).is_ok() {
                self.conns.insert(id, Conn { client, stage: Stage::Greeting, input: vec![], since: Instant::now(), client_ended: false, told_client: false,
                    watched: [Some(Interest::READABLE); 2], short: (false, false), moved: Instant::now(), to: None });
            }
        }
    }

    fn dialled(&mut self, id: usize, result: io::Result<std::net::TcpStream>) {
        // The mode may have changed since: then the connection is gone, and this one is dropped.
        let Some(c) = self.conns.get_mut(&id).filter(|c| matches!(c.stage, Stage::Dialling)) else { return };
        let remote = result.and_then(|s| {
            s.set_nonblocking(true)?;
            let _ = s.set_nodelay(true);
            let mut s = TcpStream::from_std(s);
            self.poll.registry().register(&mut s, Token(id), Interest::READABLE)?;
            Ok(s)
        });
        c.stage = match remote {
            Ok(remote) if c.client.write(&ACCEPTED).is_ok() => Stage::Direct(Pair { remote, up: Pipe::default(), down: Pipe::default() }),
            _ => refuse(&mut c.client),
        };
    }

    /// Does what can be done for a connection now. Returns whether to come back at once.
    fn advance(&mut self, id: usize) -> bool {
        match self.step(id) {
            Ok(more) => more,
            Err(_) => {
                self.close(id);
                false
            }
        }
    }

    fn step(&mut self, id: usize) -> io::Result<bool> {
        let over = || io::Error::from(ErrorKind::ConnectionAborted);
        let c = self.conns.get_mut(&id).ok_or_else(over)?;
        let late = c.since.elapsed() > PATIENCE;
        // One step can lead straight to the next.
        loop {
            match &mut c.stage {
                Stage::Greeting | Stage::Request => {
                    let mut buf = [0; 600];
                    match ready(c.client.read(&mut buf))? {
                        Some(0) => return Err(over()),
                        Some(n) => c.input.extend_from_slice(&buf[..n]),
                        None => {}
                    }
                    if late || c.input.len() > 1000 {
                        return Err(over());
                    }
                    if matches!(c.stage, Stage::Greeting) {
                        match *c.input.as_slice() {
                            [5, n, ref rest @ ..] if rest.len() >= n as usize => {
                                if !rest[..n as usize].contains(&0) {
                                    return Err(over());
                                }
                                c.client.write_all(&[5, 0])?;
                                c.input.drain(..2 + n as usize);
                                c.stage = Stage::Request;
                            }
                            [5] | [5, _, ..] | [] => return Ok(false),
                            _ => return Err(over()), // such as a web page knocking on this port
                        }
                    }
                    match request(&c.input) {
                        Ok(Some((host, port))) => {
                            c.input.clear();
                            c.since = Instant::now();
                            c.stage = Stage::Waiting(host, port);
                        }
                        Ok(None) => return Ok(false),
                        Err(()) => c.stage = refuse(&mut c.client),
                    }
                }
                Stage::Waiting(host, port) => {
                    let port = *port;
                    match &self.mode {
                        Mode::Direct => {
                            let (host, orders, waker) = (std::mem::replace(host, Host::Name(String::new())), self.orders.clone(), self.waker.clone());
                            c.stage = Stage::Dialling;
                            let direct = self.direct.clone();
                            std::thread::Builder::new().stack_size(128 * 1024).spawn(move || {
                                let _ = orders.send(Order::Dialled(id, dial(host, port, &direct)));
                                let _ = waker.wake();
                            })?;
                        }
                        Mode::Tunnel(t) if t.up => {
                            let address = match host {
                                Host::Address(SocketAddr::V4(a)) => Some(IpAddress::Ipv4(*a.ip())),
                                Host::Address(_) => { // the tunnel has no IPv6
                                    c.stage = refuse(&mut c.client);
                                    continue;
                                }
                                Host::Name(n) => self.known.get(n).filter(|k| k.1.elapsed() < REMEMBER_NAMES).map(|k| k.0),
                            };
                            c.to = address;
                            c.stage = match (address, &host) {
                                (Some(a), _) => connect(&mut self.sockets, &mut self.iface, &mut self.port, a, port, &mut c.client),
                                (None, Host::Name(n)) => {
                                    let names = self.sockets.get_mut::<dns::Socket>(self.names);
                                    match names.start_query(self.iface.context(), n, DnsQueryType::A) {
                                        Ok(q) => Stage::Resolving(q, n.clone(), port),
                                        Err(_) => refuse(&mut c.client),
                                    }
                                }
                                _ => refuse(&mut c.client),
                            };
                            return Ok(true);
                        }
                        _ if late => c.stage = refuse(&mut c.client),
                        _ => return Ok(false),
                    }
                }
                Stage::Resolving(q, name, port) => {
                    match self.sockets.get_mut::<dns::Socket>(self.names).get_query_result(*q) {
                        Err(dns::GetQueryResultError::Pending) => return Ok(false),
                        Ok(found) if !found.is_empty() => {
                            if self.known.len() > 500 {
                                self.known.clear();
                            }
                            self.known.insert(std::mem::take(name), (found[0], Instant::now()));
                            c.to = Some(found[0]);
                            c.stage = connect(&mut self.sockets, &mut self.iface, &mut self.port, found[0], *port, &mut c.client);
                            return Ok(true);
                        }
                        _ => c.stage = refuse(&mut c.client),
                    }
                }
                Stage::Connecting(h) => {
                    let h = *h;
                    let s = self.sockets.get_mut::<tcp::Socket>(h);
                    if s.may_send() {
                        c.client.write_all(&ACCEPTED)?;
                        c.stage = Stage::Tunnelled(h);
                    } else if late || !s.is_open() {
                        s.abort();
                        self.leaving.push((h, Instant::now()));
                        self.known.retain(|_, k| Some(k.0) != c.to); // look it up afresh next time
                        c.stage = refuse(&mut c.client);
                    } else {
                        return Ok(false);
                    }
                }
                Stage::Tunnelled(h) => {
                    let s = self.sockets.get_mut::<tcp::Socket>(*h);
                    let mut moved = false;
                    c.short = (false, false);
                    let mut left = self.up.part();
                    while s.can_send() && !c.client_ended {
                        let client = &mut c.client;
                        if left == 0 {
                            match more(client)? {
                                Waiting::Nothing => break,
                                Waiting::Data => {
                                    c.short.1 = true;
                                    break;
                                }
                                Waiting::End => {}
                            }
                        }
                        // With nothing left there is only the end to read, which takes no room.
                        let most = left.max(1);
                        let read = s.send(|buf| match ready(client.read({ let n = buf.len().min(most); &mut buf[..n] })) {
                            Ok(n) => (n.unwrap_or(0), Ok(n)),
                            Err(e) => (0, Err(e)),
                        }).map_err(|_| over())??;
                        match read {
                            Some(0) => {
                                c.client_ended = true;
                                s.close();
                            }
                            Some(n) => self.up.take(n, &mut left),
                            None => break,
                        }
                        moved = true;
                    }
                    let mut full = false;
                    let mut left = self.down.part();
                    while s.can_recv() {
                        if left == 0 {
                            c.short.0 = true; // what stays in the socket closes its window, so the server slows down
                            break;
                        }
                        let client = &mut c.client;
                        let wrote = s.recv(|buf| match ready(client.write(&buf[..buf.len().min(left)])) {
                            Ok(n) => (n.unwrap_or(0), Ok(n)),
                            Err(e) => (0, Err(e)),
                        }).map_err(|_| over())??;
                        let Some(n) = wrote else {
                            full = true;
                            break;
                        };
                        self.down.take(n, &mut left);
                        moved = true;
                    }
                    watch(&self.poll, &mut c.client, id, &mut c.watched[0], full, c.client_ended || !s.can_send(), c.short.1)?;
                    if moved {
                        c.moved = Instant::now();
                    }
                    if !s.may_recv() && s.recv_queue() == 0 && !c.told_client {
                        if !s.is_open() && !c.client_ended {
                            return Err(over()); // reset by the other side
                        }
                        c.told_client = true;
                        let _ = c.client.shutdown(Shutdown::Write);
                    }
                    // Finished both ways, or the server forgot it after finishing, or the client left and the server never did.
                    if c.told_client && (c.client_ended || !s.is_open()) || c.client_ended && c.moved.elapsed() > FORGOTTEN {
                        return Err(over());
                    }
                    return Ok(moved);
                }
                Stage::Direct(p) => {
                    let mut moved = p.up.pump(&mut c.client, &mut p.remote, &mut self.up)?;
                    moved |= p.down.pump(&mut p.remote, &mut c.client, &mut self.down)?;
                    c.short = (p.down.short, p.up.short);
                    watch(&self.poll, &mut c.client, id, &mut c.watched[0], p.down.full, p.up.ended || p.up.full, p.up.short)?;
                    watch(&self.poll, &mut p.remote, id, &mut c.watched[1], p.up.full, p.down.ended || p.down.full, p.down.short)?;
                    if moved {
                        c.moved = Instant::now();
                    }
                    c.client_ended = p.up.ended;
                    let gone = c.client_ended && c.moved.elapsed() > FORGOTTEN;
                    return if p.up.closed && p.down.closed || gone { Err(over()) } else { Ok(moved) };
                }
                Stage::Dialling => return Ok(false),
                // The engine closes its side once it has read the refusal.
                Stage::Over => return match ready(c.client.read(&mut [0; 64]))? {
                    Some(0) => Err(over()),
                    _ if c.since.elapsed() > PATIENCE + Duration::from_secs(5) => Err(over()),
                    _ => Ok(false),
                },
            }
        }
    }
}

/// Watches for room only while a write is waiting: an idle socket always has room, and would wake us for ever.
/// `deaf` means that nothing can be read from it now either, so what is waiting there must not wake us.
/// `short` means that the limit keeps us from reading what is there: then the clock wakes us instead.
fn watch(poll: &Poll, s: &mut TcpStream, id: usize, was: &mut Option<Interest>, full: bool, deaf: bool, short: bool) -> io::Result<()> {
    let now = match (full, deaf || short) {
        (true, true) => Some(Interest::WRITABLE),
        (true, false) => Some(Interest::READABLE | Interest::WRITABLE),
        _ => (!short).then_some(Interest::READABLE),
    };
    if *was != now {
        match (*was, now) {
            (_, None) => poll.registry().deregister(s)?,
            (None, Some(i)) => poll.registry().register(s, Token(id), i)?,
            (_, Some(i)) => poll.registry().reregister(s, Token(id), i)?,
        }
        *was = now;
    }
    Ok(())
}

fn refuse(client: &mut TcpStream) -> Stage {
    let _ = client.write(&REFUSED);
    let _ = client.shutdown(Shutdown::Write);
    Stage::Over
}

fn connect(sockets: &mut SocketSet<'static>, iface: &mut Interface, port: &mut u16, to: IpAddress, to_port: u16, client: &mut TcpStream) -> Stage {
    let buffer = |n| tcp::SocketBuffer::new(vec![0; n]);
    let mut s = tcp::Socket::new(buffer(RECEIVE), buffer(SEND));
    s.set_nagle_enabled(false);
    s.set_congestion_control(tcp::CongestionControl::Cubic);
    s.set_keep_alive(Some(smoltcp::time::Duration::from_secs(60)));
    s.set_timeout(Some(smoltcp::time::Duration::from_secs(150)));
    *port = if *port >= 65000 { 49152 } else { *port + 1 };
    match s.connect(iface.context(), (to, to_port), *port) {
        Ok(()) => Stage::Connecting(sockets.add(s)),
        Err(_) => refuse(client), // such as 0.0.0.0, which DNS servers answer for blocked names
    }
}

fn dial(host: Host, port: u16, allowed: &AtomicBool) -> io::Result<std::net::TcpStream> {
    let stopped = || io::Error::from(ErrorKind::PermissionDenied);
    if !allowed.load(Ordering::SeqCst) {
        return Err(stopped());
    }
    let addresses: Vec<SocketAddr> = match host {
        Host::Address(a) => vec![a],
        Host::Name(n) => (n.as_str(), port).to_socket_addrs()?.collect(),
    };
    let mut last = io::Error::from(ErrorKind::NotFound);
    for a in addresses.iter().take(6) {
        if !allowed.load(Ordering::SeqCst) {
            return Err(stopped()); // the VPN was switched on meanwhile
        }
        match std::net::TcpStream::connect_timeout(a, Duration::from_secs(5)) {
            Ok(s) => return Ok(s),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Reads "connect to this place". `None` if more has to arrive first.
fn request(b: &[u8]) -> Result<Option<(Host, u16)>, ()> {
    if b.len() < 5 {
        return Ok(None);
    }
    let [5, 1, _, kind, first] = b[..5] else { return Err(()) };
    let size = match kind { 1 => 4, 3 => 1 + first as usize, 4 => 16, _ => return Err(()) };
    let Some(rest) = b.get(4..4 + size + 2) else { return Ok(None) };
    let port = u16::from_be_bytes([rest[size], rest[size + 1]]);
    let host = match kind {
        1 => Host::Address(SocketAddr::from(([rest[0], rest[1], rest[2], rest[3]], port))),
        4 => Host::Address(SocketAddr::from((<[u8; 16]>::try_from(&rest[..16]).map_err(|_| ())?, port))),
        _ => {
            let name = std::str::from_utf8(&rest[1..size]).map_err(|_| ())?.to_ascii_lowercase();
            match name.parse::<Ipv4Addr>() {
                Ok(a) => Host::Address(SocketAddr::from((a, port))),
                // No real site, see `create_environment`.
                Err(_) if name.is_empty() || name.ends_with(".chromiumapp.org") => return Err(()),
                Err(_) => Host::Name(name),
            }
        }
    };
    Ok(Some((host, port)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use smoltcp::socket::udp;
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

    const SITE: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 10);
    const NAMES: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 53);

    /// Bytes that port 81 of the test website sends, and that are sent to port 82.
    const BULK: usize = 50_000_000;

    /// A WireGuard server with a DNS server and a website that echoes, all in memory.
    fn peer(client: PublicKey, secret: [u8; 32], stop: Arc<AtomicBool>) -> SocketAddrV4 {
        peer_with(client, secret, stop, None)
    }

    /// With a `page`, the website answers every request with that instead of echoing.
    fn peer_with(client: PublicKey, secret: [u8; 32], stop: Arc<AtomicBool>, page: Option<&'static str>) -> SocketAddrV4 {
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_nonblocking(true).unwrap();
        roomier(&socket);
        let SocketAddr::V4(at) = socket.local_addr().unwrap() else { panic!() };
        std::thread::spawn(move || {
            let mut crypto = Tunn::new(StaticSecret::from(secret), client, None, None, 2, None);
            let mut device = Packets::default();
            let mut iface = Interface::new(Config::new(HardwareAddress::Ip), &mut device, Moment::from_micros(0));
            iface.update_ip_addrs(|a| for ip in [SITE, NAMES] { a.push(IpCidr::new(IpAddress::Ipv4(ip), 24)).unwrap() });
            iface.routes_mut().add_default_ipv4_route(SITE).unwrap();
            iface.set_any_ip(true);
            let mut sockets = SocketSet::new(vec![]);
            let web: Vec<_> = (0..8).map(|_| sockets.add(tcp::Socket::new(tcp::SocketBuffer::new(vec![0; RECEIVE]), tcp::SocketBuffer::new(vec![0; RECEIVE])))).collect();
            let flows = [(); 3].map(|_| sockets.add(tcp::Socket::new(tcp::SocketBuffer::new(vec![0; RECEIVE]), tcp::SocketBuffer::new(vec![0; RECEIVE]))));
            let mut counts = [0usize; 3];
            let packets = || udp::PacketBuffer::new(vec![udp::PacketMetadata::EMPTY; 8], vec![0; 4096]);
            let names = sockets.add(udp::Socket::new(packets(), packets()));
            sockets.get_mut::<udp::Socket>(names).bind(53).unwrap();
            let (start, mut to) = (Instant::now(), None);
            let (mut a, mut b) = ([0; 2048], [0; 2048]);
            while !stop.load(SeqCst) {
                let mut idle = true;
                while let Ok((n, from)) = socket.recv_from(&mut a) {
                    (to, idle) = (Some(from), false);
                    let mut input = &a[..n];
                    loop {
                        match crypto.decapsulate(None, input, &mut b) {
                            TunnResult::WriteToNetwork(p) => { socket.send_to(p, from).unwrap(); input = &[]; continue }
                            TunnResult::WriteToTunnelV4(p, _) => device.incoming.push_back(p.to_vec()),
                            _ => {}
                        }
                        break;
                    }
                    if device.incoming.len() > 64 { break }
                }
                iface.poll(Moment::from_micros(start.elapsed().as_micros() as i64), &mut device, &mut sockets);
                let s = sockets.get_mut::<udp::Socket>(names);
                while let Ok((q, from)) = s.recv().map(|(q, m)| (q.to_vec(), m)) {
                    // The question again, and one answer: site.test is SITE.
                    let mut r = q.clone();
                    let known = q.windows(4).any(|w| w == b"site");
                    (r[2], r[3]) = (0x81, if known { 0x80 } else { 0x83 });
                    if known {
                        r[7] = 1;
                        r.extend([0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
                        r.extend(SITE.octets());
                    }
                    let mut to = udp::UdpMetadata::from(from.endpoint);
                    to.local_address = from.local_address;
                    s.send_slice(&r, to).unwrap();
                }
                for &h in &web {
                    let s = sockets.get_mut::<tcp::Socket>(h);
                    if !s.is_open() { s.listen(80).unwrap() }
                    if s.can_recv() && s.can_send() {
                        let room = s.send_capacity() - s.send_queue();
                        let data = s.recv(|b| { let n = b.len().min(room); (n, b[..n].to_vec()) }).unwrap();
                        match page {
                            Some(p) if data.ends_with(b"\r\n\r\n") => {
                                let _ = s.send_slice(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{p}", p.len()).as_bytes());
                                s.close();
                            }
                            Some(_) => {}
                            None => assert_eq!(s.send_slice(&data).unwrap(), data.len()),
                        }
                    }
                    if s.state() == tcp::State::CloseWait && s.recv_queue() == 0 { s.close() }
                }
                for (n, &h) in flows.iter().enumerate() {
                    let count = &mut counts[n];
                    let n = n % 2; // port 81 has two places
                    let s = sockets.get_mut::<tcp::Socket>(h);
                    if s.state() == tcp::State::TimeWait { s.abort() }
                    if !s.is_open() { s.listen(81 + n as u16).unwrap(); *count = 0; }
                    if n == 0 && s.may_send() {
                        while s.can_send() && *count < BULK {
                            *count += s.send(|b| { let k = b.len().min(BULK - *count); for (i, x) in b[..k].iter_mut().enumerate() { *x = ((*count + i) % 251) as u8 } (k, k) }).unwrap();
                        }
                        if *count == BULK { s.close() }
                    }
                    if n == 1 {
                        while s.can_recv() { *count += s.recv(|b| { let ok = b.iter().enumerate().all(|(i, x)| *x == ((*count + i) % 251) as u8); assert!(ok); (b.len(), b.len()) }).unwrap(); }
                        if s.state() == tcp::State::CloseWait { s.send_slice(&(*count as u64).to_be_bytes()).unwrap(); s.close() }
                    }
                }
                iface.poll(Moment::from_micros(start.elapsed().as_micros() as i64), &mut device, &mut sockets);
                for p in device.outgoing.drain(..) {
                    if let (TunnResult::WriteToNetwork(p), Some(to)) = (crypto.encapsulate(&p, &mut b), to) { let _ = socket.send_to(p, to); }
                    idle = false;
                }
                if idle { std::thread::sleep(Duration::from_micros(200)) }
            }
        });
        at
    }

    /// Connects through the proxy the way the web engine does. The number is the proxy's answer.
    fn open(port: u16, host: &str, to: u16) -> (std::net::TcpStream, u8) {
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(40))).unwrap();
        s.write_all(&[5, 1, 0]).unwrap();
        let mut two = [0; 2];
        s.read_exact(&mut two).unwrap();
        assert_eq!(two, [5, 0]);
        let mut ask = vec![5, 1, 0, 3, host.len() as u8];
        ask.extend(host.bytes());
        ask.extend(to.to_be_bytes());
        s.write_all(&ask).unwrap();
        let mut answer = [9; 10];
        let _ = s.read_exact(&mut answer);
        (s, answer[1])
    }

    fn echo(mut s: std::net::TcpStream, size: usize, seed: u8) {
        let data: Vec<u8> = (0..size).map(|i| (i as u32).wrapping_mul(2654435761).to_be_bytes()[0] ^ seed).collect();
        let mut out = s.try_clone().unwrap();
        let sent = data.clone();
        let t = std::thread::spawn(move || { out.write_all(&sent).unwrap(); out.shutdown(Shutdown::Write).unwrap(); });
        let mut back = vec![];
        s.read_to_end(&mut back).unwrap();
        t.join().unwrap();
        assert!(back == data, "{} of {} bytes came back", back.len(), data.len());
    }

    fn until(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
        let start = Instant::now();
        while !f() {
            assert!(start.elapsed().as_secs() < secs, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// A website on this PC, to see whether anything goes around the tunnel.
    fn outside() -> (u16, Arc<AtomicBool>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (port, seen) = (l.local_addr().unwrap().port(), Arc::new(AtomicBool::new(false)));
        let flag = seen.clone();
        std::thread::spawn(move || for s in l.incoming() {
            flag.store(true, SeqCst);
            let mut s = s.unwrap();
            std::thread::spawn(move || { let mut r = s.try_clone().unwrap(); let _ = io::copy(&mut r, &mut s); let _ = s.shutdown(Shutdown::Write); });
        });
        (port, seen)
    }

    #[test]
    fn idle_connections_cost_nothing() {
        use std::io::{Read, Write};
        use windows::Win32::{Foundation::FILETIME, System::Threading::{GetCurrentThread, GetThreadTimes}};
        // Runs the worker's loop on a thread of its own and reads the time that thread used.
        let site = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let to = site.local_addr().unwrap().port().to_be_bytes();
        let used = Arc::new(Mutex::new(0u64));
        let vpn = Vpn::start({
            let used = used.clone();
            move || {
                let mut t = [FILETIME::default(); 4];
                let [a, b, kernel, user] = &mut t;
                unsafe { GetThreadTimes(GetCurrentThread(), a, b, kernel, user).unwrap() };
                *used.lock().unwrap() = [kernel, user].iter().map(|f| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64).sum();
            }
        }).unwrap();
        vpn.off();
        let mut open = vec![];
        for _ in 0..5 {
            let mut c = std::net::TcpStream::connect(("127.0.0.1", vpn.port)).unwrap();
            c.write_all(&[5, 1, 0]).unwrap();
            c.read_exact(&mut [0; 2]).unwrap();
            c.write_all(&[5, 1, 0, 1, 127, 0, 0, 1, to[0], to[1]]).unwrap();
            c.read_exact(&mut [0; 10]).unwrap();
            open.push((c, site.accept().unwrap()));
        }
        // One where both sides send and neither reads, and one that was closed one way with data stuck in the other.
        for one_way in [false, true] {
            let (mut c, (mut s, _)) = open.pop().unwrap();
            std::thread::spawn(move || { let _ = s.write_all(&vec![1; 40_000_000]); });
            std::thread::spawn(move || {
                if one_way { c.shutdown(Shutdown::Write).unwrap() } else { let _ = c.write_all(&vec![1; 40_000_000]); }
                std::thread::sleep(Duration::from_secs(10));
            });
        }
        std::thread::sleep(Duration::from_secs(3));
        vpn.hold(); // a change of status, which reads the clock
        std::thread::sleep(Duration::from_millis(300));
        let ms = *used.lock().unwrap() / 10_000;
        assert!(ms < 200, "{ms} ms of processor time in 3 s");
    }

    #[test]
    fn tunnel_carries_traffic_and_never_leaks() {
        let (mine, theirs) = ([7u8; 32], [9u8; 32]);
        let stop = Arc::new(AtomicBool::new(false));
        let at = peer(PublicKey::from(&StaticSecret::from(mine)), theirs, stop.clone());
        let good = Server { name: "Test".into(), address: at, key: PublicKey::from(&StaticSecret::from(theirs)).to_bytes() };
        let silent = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let SocketAddr::V4(dead) = silent.local_addr().unwrap() else { panic!() };
        let (web, seen) = outside();

        let vpn = Vpn::start(|| {}).unwrap();
        vpn.send(Order::Dns(NAMES));
        // Asked for before any server is known: it waits, and then uses the tunnel.
        let port = vpn.port;
        let early = std::thread::spawn(move || open(port, "site.test", 80));
        std::thread::sleep(Duration::from_millis(300));
        assert!(!early.is_finished());
        // The first server never answers, so it moves on to the second.
        vpn.on(mine, vec![Server { name: "Dead".into(), address: dead, key: good.key }, good.clone()]);
        until("connects", 15, || vpn.status() == Status::On("Test".into()));
        let (s, code) = early.join().unwrap();
        assert_eq!(code, 0);
        echo(s, 3_000_000, 0);

        let many: Vec<_> = (1..4).map(|i| std::thread::spawn(move || { let (s, c) = open(port, "SITE.test", 80); assert_eq!(c, 0); echo(s, 700_000, i) })).collect();
        many.into_iter().for_each(|t| t.join().unwrap());
        assert_eq!(open(port, "192.0.2.10", 80).1, 0);
        assert_ne!(open(port, "missing.test", 80).1, 0);
        // An address on this PC is looked for inside the tunnel, not here.
        let leak = std::thread::spawn(move || open(port, "127.0.0.1", web).1);

        // The server disappears: pages fail, and nothing goes out directly.
        let (mut held, code) = open(port, "site.test", 80);
        assert_eq!(code, 0);
        stop.store(true, SeqCst);
        assert_ne!(leak.join().unwrap(), 0);
        assert!(!seen.load(SeqCst));
        until("notices", 40, || { let _ = held.write_all(b"x"); vpn.status() != Status::On("Test".into()) });
        held.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        assert!(matches!(held.read(&mut [0; 9]), Ok(0) | Err(_)));
        assert_ne!(open(port, "127.0.0.1", web).1, 0);
        assert!(!seen.load(SeqCst));
    }

    #[test]
    fn off_goes_direct_until_switched() {
        let (web, seen) = outside();
        let vpn = Vpn::start(|| {}).unwrap();
        vpn.off();
        until("off", 5, || vpn.status() == Status::Off);
        let (s, code) = open(vpn.port, "localhost", web);
        assert_eq!(code, 0);
        echo(s, 5_000_000, 3);
        assert!(seen.load(SeqCst));
        assert_ne!(open(vpn.port, "127.0.0.1", 9).1, 0);
        // Switching the VPN on cuts what was open.
        let (mut s, _) = open(vpn.port, "127.0.0.1", web);
        vpn.hold();
        assert!(matches!(s.read(&mut [0; 9]), Ok(0) | Err(_)));
        // Something that isn't the web engine gets nothing.
        let mut s = std::net::TcpStream::connect(("127.0.0.1", vpn.port)).unwrap();
        s.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
        assert!(matches!(s.read(&mut [0; 9]), Ok(0) | Err(_)));
    }

    /// A proxy, and a clock that reads the processor time its thread has used, in ms.
    fn clocked() -> (Vpn, impl Fn() -> u64) {
        use windows::Win32::{Foundation::{CloseHandle, FILETIME}, System::Threading::{GetCurrentThreadId, GetThreadTimes, OpenThread, THREAD_QUERY_LIMITED_INFORMATION}};
        let thread = Arc::new(AtomicU64::new(0));
        let id = thread.clone();
        let vpn = Vpn::start(move || id.store(unsafe { GetCurrentThreadId() } as u64, SeqCst)).unwrap();
        (vpn, move || unsafe {
            let h = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, thread.load(SeqCst) as u32).unwrap();
            let mut t = [FILETIME::default(); 4];
            let [a, b, kernel, user] = &mut t;
            GetThreadTimes(h, a, b, kernel, user).unwrap();
            CloseHandle(h).unwrap();
            [kernel, user].iter().map(|f| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64).sum::<u64>() / 10_000
        })
    }

    /// A website on this PC that sends as fast as it can, and one that reads as fast as it can.
    fn endless() -> [u16; 2] {
        [true, false].map(|sends| {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = l.local_addr().unwrap().port();
            std::thread::spawn(move || for s in l.incoming() {
                let mut s = s.unwrap();
                std::thread::spawn(move || {
                    let mut buf = vec![7; 65536];
                    while if sends { s.write_all(&buf).is_ok() } else { io::Read::read(&mut s, &mut buf).is_ok_and(|n| n > 0) } {}
                });
            });
            port
        })
    }

    /// Moves data for ever and counts it.
    fn flow(vpn: &Vpn, host: &str, to: u16, down: bool) -> Arc<AtomicU64> {
        let (mut s, code) = open(vpn.port, host, to);
        assert_eq!(code, 0);
        let count = Arc::new(AtomicU64::new(0));
        let total = count.clone();
        std::thread::spawn(move || {
            let mut buf = vec![0; 16384];
            let mut at = 0;
            loop {
                if !down { buf.iter_mut().enumerate().for_each(|(i, x)| *x = ((at + i) % 251) as u8) } // what port 82 expects
                match if down { s.read(&mut buf) } else { s.write(&buf) } { Ok(n) if n > 0 => { at += n; total.fetch_add(n as u64, SeqCst); } _ => break }
            }
        });
        count
    }

    /// MB per second of each over some time.
    fn speeds<const N: usize>(of: [&dyn Fn() -> u64; N], secs: f64) -> [f64; N] {
        let (start, before) = (Instant::now(), of.map(|f| f()));
        std::thread::sleep(Duration::from_secs_f64(secs));
        let mut before = before.into_iter();
        of.map(|f| (f() - before.next().unwrap()) as f64 / start.elapsed().as_secs_f64() / 1e6)
    }

    fn near(what: &str, speed: f64, wanted: f64) {
        assert!((0.8..1.25).contains(&(speed / wanted)), "{what}: {speed:.2} MB/s instead of {wanted}");
    }

    #[test]
    fn limit_holds_directly() {
        let [source, sink] = endless();
        let (vpn, clock) = clocked();
        vpn.off();
        vpn.limit(Some(1_000_000));
        // These have nothing to say, and must not count as wanting a share.
        let quiet = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let idle: Vec<_> = (0..20).map(|_| (open(vpn.port, "127.0.0.1", quiet.local_addr().unwrap().port()), quiet.accept().unwrap())).collect();
        std::thread::sleep(Duration::from_millis(300));
        let before = clock();
        std::thread::sleep(Duration::from_secs(2));
        let rest = clock() - before;
        let (a, b, up) = (flow(&vpn, "127.0.0.1", source, true), flow(&vpn, "127.0.0.1", source, true), flow(&vpn, "127.0.0.1", sink, false));
        std::thread::sleep(Duration::from_secs(1));
        let before = clock();
        let [a1, b1, down, sent] = speeds([&|| a.load(SeqCst), &|| b.load(SeqCst), &|| vpn.moved().0, &|| vpn.moved().1], 4.0);
        let busy = clock() - before;
        println!("direct: {a1:.3} + {b1:.3} MB/s down, {sent:.3} up; {busy} ms of processor time in 4 s, {rest} ms in 2 s at rest");
        near("down", down, 1.0);
        near("received", a1 + b1, 1.0);
        near("up", sent, 1.0);
        near("a half", a1, 0.5);
        near("a half", b1, 0.5);
        assert!(busy < 400 && rest < 100, "{busy} and {rest} ms of processor time");
        // A page that asks for little is answered soon, though two downloads take all they can.
        let (web, _) = outside();
        let start = Instant::now();
        echo(open(vpn.port, "127.0.0.1", web).0, 20_000, 1);
        println!("20 KB there and back in {:?}", start.elapsed());
        assert!(start.elapsed() < Duration::from_millis(1500));
        // Changes take effect without cutting anything off.
        vpn.limit(Some(4_000_000));
        std::thread::sleep(Duration::from_millis(500));
        let [more] = speeds([&|| a.load(SeqCst) + b.load(SeqCst)], 3.0);
        near("raised", more, 4.0);
        vpn.limit(None);
        std::thread::sleep(Duration::from_millis(500));
        let [free, _] = speeds([&|| a.load(SeqCst) + b.load(SeqCst), &|| up.load(SeqCst)], 1.0);
        println!("raised to {more:.3} MB/s, and {free:.0} without a limit");
        assert!(free > 12.0, "{free}");
        vpn.limit(Some(1_000_000));
        std::thread::sleep(Duration::from_secs(1));
        let [again] = speeds([&|| a.load(SeqCst) + b.load(SeqCst)], 3.0);
        near("lowered", again, 1.0);
        drop(idle);
    }

    #[test]
    fn limit_holds_in_the_tunnel() {
        let (mine, theirs) = ([7u8; 32], [9u8; 32]);
        let stop = Arc::new(AtomicBool::new(false));
        let at = peer(PublicKey::from(&StaticSecret::from(mine)), theirs, stop.clone());
        let (vpn, clock) = clocked();
        vpn.limit(Some(1_000_000));
        vpn.on(mine, vec![Server { name: "Test".into(), address: at, key: PublicKey::from(&StaticSecret::from(theirs)).to_bytes() }]);
        until("connects", 15, || vpn.status() == Status::On("Test".into()));
        let idle = open(vpn.port, "192.0.2.10", 80);
        std::thread::sleep(Duration::from_millis(300));
        let before = clock();
        std::thread::sleep(Duration::from_secs(2));
        let rest = clock() - before;
        let (a, b, up) = (flow(&vpn, "192.0.2.10", 81, true), flow(&vpn, "192.0.2.10", 81, true), flow(&vpn, "192.0.2.10", 82, false));
        std::thread::sleep(Duration::from_secs(1));
        let before = clock();
        let [a1, b1, relayed, sent] = speeds([&|| a.load(SeqCst), &|| b.load(SeqCst), &|| vpn.moved().0, &|| vpn.moved().1], 4.0);
        let busy = clock() - before;
        println!("tunnel: {a1:.3} + {b1:.3} MB/s down, {sent:.3} up; {busy} ms of processor time in 4 s, {rest} ms in 2 s at rest");
        near("down", a1 + b1, 1.0);
        near("a half", a1, 0.5);
        near("a half", b1, 0.5);
        near("relayed", relayed, 1.0);
        near("up", sent, 1.0);
        assert!(busy < 1200 && rest < 100, "{busy} and {rest} ms of processor time");
        vpn.limit(Some(2_000_000));
        std::thread::sleep(Duration::from_millis(500));
        let [more] = speeds([&|| a.load(SeqCst) + b.load(SeqCst)], 3.0);
        println!("raised to {more:.3} MB/s");
        near("raised", more, 2.0);
        assert!(up.load(SeqCst) > 0);
        drop(idle);
        stop.store(true, SeqCst);
    }

    /// A made-up VPN server for trying the browser itself. EMBER_SERVE is a folder: the account is
    /// written there, and the server stops once `stop` appears in it.
    #[test]
    #[ignore]
    fn serve() {
        let Some(dir) = std::env::var_os("EMBER_SERVE").map(std::path::PathBuf::from) else { return };
        let (mine, theirs) = ([7u8; 32], [9u8; 32]);
        let stop = Arc::new(AtomicBool::new(false));
        let at = peer_with(PublicKey::from(&StaticSecret::from(mine)), theirs, stop.clone(), Some("<title>Through the tunnel</title>tunnel"));
        let server = Server { name: "Test".into(), address: at, key: PublicKey::from(&StaticSecret::from(theirs)).to_bytes() };
        std::fs::write(dir.join("nord.json"), serde_json::to_string(&crate::nord::made_up(mine, &[server])).unwrap()).unwrap();
        let start = Instant::now();
        while !dir.join("stop").exists() && start.elapsed().as_secs() < 240 {
            std::thread::sleep(Duration::from_millis(100));
        }
        stop.store(true, SeqCst);
        std::thread::sleep(Duration::from_millis(50));
    }

    /// How fast it is: `cargo test --release speed -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn speed() {
        let (mine, theirs) = ([7u8; 32], [9u8; 32]);
        let stop = Arc::new(AtomicBool::new(false));
        let at = peer(PublicKey::from(&StaticSecret::from(mine)), theirs, stop.clone());
        let vpn = Vpn::start(|| {}).unwrap();
        vpn.on(mine, vec![Server { name: "Test".into(), address: at, key: PublicKey::from(&StaticSecret::from(theirs)).to_bytes() }]);
        until("connects", 15, || vpn.status() == Status::On("Test".into()));
        // One way at a time: the library behind both ends can stall if both are full in both directions.
        for _ in 0..6 {
            // The server needs a moment to be done with the round before.
            let connect = |port| loop {
                if let (s, 0) = open(vpn.port, "192.0.2.10", port) { break s }
                std::thread::sleep(Duration::from_millis(100));
            };
            let (mut s, mut total, mut buf) = (connect(81), 0, vec![0; 65536]);
            let start = Instant::now();
            loop {
                let n = s.read(&mut buf).unwrap();
                if n == 0 { break }
                assert!(buf[..n].iter().enumerate().all(|(i, x)| *x == ((total + i) % 251) as u8));
                total += n;
            }
            assert_eq!(total, BULK);
            let down = start.elapsed();
            let mut s = connect(82);
            let data: Vec<u8> = (0..BULK).map(|i| (i % 251) as u8).collect();
            let start = Instant::now();
            s.write_all(&data).unwrap();
            s.shutdown(Shutdown::Write).unwrap();
            let mut got = [0; 8];
            s.read_exact(&mut got).unwrap();
            assert_eq!(u64::from_be_bytes(got) as usize, BULK);
            println!("{:.0} Mbit/s down, {:.0} up", 400.0 / down.as_secs_f64(), 400.0 / start.elapsed().as_secs_f64());
        }
        stop.store(true, SeqCst);
    }

    #[test]
    fn reads_requests() {
        assert!(matches!(request(&[5, 1, 0]), Ok(None)));
        assert!(matches!(request(&[5, 1, 0, 3, 4, b'a']), Ok(None)));
        assert!(matches!(request(&[5, 1, 0, 3, 2, b'A', b'b', 1, 187]), Ok(Some((Host::Name(n), 443))) if n == "ab"));
        assert!(matches!(request(&[5, 1, 0, 1, 1, 2, 3, 4, 0, 80]), Ok(Some((Host::Address(a), 80))) if a.to_string() == "1.2.3.4:80"));
        assert!(request(&[5, 2, 0, 1, 1, 2, 3, 4, 0, 80]).is_err());
        assert!(request(&[5, 1, 0, 3, 0, 0, 80]).is_err());
        let name = |n: &str| request(&[&[5, 1, 0, 3, n.len() as u8], n.as_bytes(), &[1, 187]].concat()).is_err();
        assert!(name("abc.chromiumapp.org") && !name("chromiumapp.org.test"));
    }
}
