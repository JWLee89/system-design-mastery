//! Blocking HTTP/1.1 and raw-TCP-echo clients over std::net with keepalive.
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrKind {
    Timeout = 0,
    Connect = 1,
    Reset = 2,
    Other = 3,
}

fn map_io(e: &std::io::Error) -> ErrKind {
    match e.kind() {
        ErrorKind::WouldBlock | ErrorKind::TimedOut => ErrKind::Timeout,
        ErrorKind::ConnectionReset | ErrorKind::BrokenPipe | ErrorKind::UnexpectedEof | ErrorKind::ConnectionAborted => ErrKind::Reset,
        ErrorKind::ConnectionRefused | ErrorKind::NotConnected | ErrorKind::AddrNotAvailable | ErrorKind::NetworkUnreachable | ErrorKind::HostUnreachable => ErrKind::Connect,
        _ => ErrKind::Other,
    }
}

pub struct Conn {
    addr: SocketAddr,
    timeout: Duration,
    stream: Option<TcpStream>,
    buf: Vec<u8>,
    start: usize,
    end: usize,
    got: bool,
}

impl Conn {
    pub fn new(addr: SocketAddr, timeout: Duration) -> Conn {
        Conn { addr, timeout, stream: None, buf: vec![0; 16 * 1024], start: 0, end: 0, got: false }
    }

    pub fn connect(&mut self) -> Result<(), ErrKind> {
        let s = TcpStream::connect_timeout(&self.addr, self.timeout).map_err(|e| match map_io(&e) {
            ErrKind::Timeout => ErrKind::Connect,
            ErrKind::Other => ErrKind::Connect,
            k => if k == ErrKind::Reset { ErrKind::Connect } else { k },
        })?;
        let _ = s.set_nodelay(true);
        let _ = s.set_write_timeout(Some(self.timeout.max(Duration::from_millis(1))));
        self.stream = Some(s);
        Ok(())
    }

    pub fn close(&mut self) {
        self.stream = None;
    }

    fn arm_timeout(&mut self, started: Instant) -> Result<(), ErrKind> {
        let left = self.timeout.checked_sub(started.elapsed()).filter(|d| !d.is_zero()).ok_or(ErrKind::Timeout)?;
        self.stream.as_ref().unwrap().set_read_timeout(Some(left)).map_err(|_| ErrKind::Other)
    }

    /// Reads more bytes into the buffer; Ok(0) means EOF.
    fn fill(&mut self) -> Result<usize, ErrKind> {
        if self.start == self.end {
            self.start = 0;
            self.end = 0;
        } else if self.end == self.buf.len() {
            if self.start > 0 {
                self.buf.copy_within(self.start..self.end, 0);
                self.end -= self.start;
                self.start = 0;
            } else if self.buf.len() < (4 << 20) {
                let n = self.buf.len() * 2;
                self.buf.resize(n, 0);
            } else {
                return Err(ErrKind::Other);
            }
        }
        let s = self.stream.as_mut().unwrap();
        loop {
            match s.read(&mut self.buf[self.end..]) {
                Ok(n) => {
                    self.end += n;
                    if n > 0 {
                        self.got = true;
                    }
                    return Ok(n);
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(map_io(&e)),
            }
        }
    }

    fn skip(&mut self, mut n: usize) -> Result<(), ErrKind> {
        loop {
            let t = (self.end - self.start).min(n);
            self.start += t;
            n -= t;
            if n == 0 {
                return Ok(());
            }
            if self.fill()? == 0 {
                return Err(ErrKind::Reset);
            }
        }
    }

    fn read_line(&mut self) -> Result<String, ErrKind> {
        loop {
            if let Some(p) = find(&self.buf[self.start..self.end], b"\r\n") {
                let l = String::from_utf8_lossy(&self.buf[self.start..self.start + p]).into_owned();
                self.start += p + 2;
                return Ok(l);
            }
            if self.fill()? == 0 {
                return Err(ErrKind::Reset);
            }
        }
    }

    /// Sends one HTTP request, drains the response, returns the status code.
    pub fn http(&mut self, req: &[u8], head_only: bool, keepalive: bool) -> Result<u16, ErrKind> {
        let started = Instant::now();
        for attempt in 0..2 {
            let reused = self.stream.is_some();
            if !reused {
                self.connect()?;
            }
            self.start = 0;
            self.end = 0;
            self.got = false;
            match self.http_once(req, head_only, started) {
                Ok((status, reusable)) => {
                    if !reusable || !keepalive {
                        self.stream = None;
                    }
                    return Ok(status);
                }
                Err(k) => {
                    self.stream = None;
                    // A stale keepalive connection closed by the peer before any response byte: retry once on a fresh one.
                    if attempt == 0 && reused && !self.got && k == ErrKind::Reset {
                        continue;
                    }
                    return Err(k);
                }
            }
        }
        Err(ErrKind::Other)
    }

    fn http_once(&mut self, req: &[u8], head_only: bool, started: Instant) -> Result<(u16, bool), ErrKind> {
        self.arm_timeout(started)?;
        self.stream.as_mut().unwrap().write_all(req).map_err(|e| map_io(&e))?;
        let hdr_end = loop {
            if let Some(p) = find(&self.buf[self.start..self.end], b"\r\n\r\n") {
                break p;
            }
            if self.end - self.start > (1 << 20) {
                return Err(ErrKind::Other);
            }
            if self.fill()? == 0 {
                return Err(ErrKind::Reset);
            }
        };
        let head = String::from_utf8_lossy(&self.buf[self.start..self.start + hdr_end]).into_owned();
        self.start += hdr_end + 4;
        let mut lines = head.split("\r\n");
        let status_line = lines.next().unwrap_or("");
        let http11 = status_line.starts_with("HTTP/1.1");
        let status: u16 = status_line.split(' ').nth(1).and_then(|s| s.parse().ok()).ok_or(ErrKind::Other)?;
        let (mut clen, mut chunked, mut close) = (None::<usize>, false, !http11);
        for l in lines {
            let Some((k, v)) = l.split_once(':') else { continue };
            let v = v.trim();
            if k.eq_ignore_ascii_case("content-length") {
                clen = v.parse().ok();
            } else if k.eq_ignore_ascii_case("transfer-encoding") && v.eq_ignore_ascii_case("chunked") {
                chunked = true;
            } else if k.eq_ignore_ascii_case("connection") {
                if v.eq_ignore_ascii_case("close") {
                    close = true;
                } else if v.eq_ignore_ascii_case("keep-alive") {
                    close = false;
                }
            }
        }
        let no_body = head_only || status / 100 == 1 || status == 204 || status == 304;
        if no_body {
        } else if chunked {
            loop {
                let l = self.read_line()?;
                let size = usize::from_str_radix(l.split(';').next().unwrap_or("").trim(), 16).map_err(|_| ErrKind::Other)?;
                if size == 0 {
                    while !self.read_line()?.is_empty() {}
                    break;
                }
                self.skip(size + 2)?;
            }
        } else if let Some(n) = clen {
            self.skip(n)?;
        } else {
            while self.fill()? > 0 {
                self.start = self.end;
            }
            close = true;
        }
        Ok((status, !close))
    }

    /// Raw TCP echo: write the payload, read the same number of bytes back.
    pub fn echo(&mut self, payload: &[u8], keepalive: bool) -> Result<(), ErrKind> {
        let started = Instant::now();
        for attempt in 0..2 {
            let reused = self.stream.is_some();
            if !reused {
                self.connect()?;
            }
            self.start = 0;
            self.end = 0;
            self.got = false;
            let r = self.arm_timeout(started).and_then(|_| {
                self.stream.as_mut().unwrap().write_all(payload).map_err(|e| map_io(&e))?;
                self.skip(payload.len())
            });
            match r {
                Ok(()) => {
                    if !keepalive {
                        self.stream = None;
                    }
                    return Ok(());
                }
                Err(k) => {
                    self.stream = None;
                    if attempt == 0 && reused && !self.got && k == ErrKind::Reset {
                        continue;
                    }
                    return Err(k);
                }
            }
        }
        Err(ErrKind::Other)
    }
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}
