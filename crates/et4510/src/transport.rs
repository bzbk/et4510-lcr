//! Byte transports towards the ET4510.
//!
//! The instrument speaks an ASCII SCPI dialect over a byte stream. Four
//! transports are provided:
//!
//! | scheme | example | use |
//! |---|---|---|
//! | serial | `serial:/dev/ttyACM0` | meter plugged into this machine |
//! | tcp | `tcp://host:4001` | ser2net / socat bridge |
//! | ssh | `ssh://user@host[:/dev/ttyACM0]` | meter on another machine, no software installed there |
//! | sim | `sim:` | built-in instrument simulator (tests, demo UI) |
//!
//! The USB interface of the ET4510 is a CDC-ACM port, so the line speed is
//! irrelevant; 9600 8N1 is used to match the RS232 default of the meter.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use crate::error::{Error, Result};

/// A bidirectional byte link to the instrument.
pub trait Transport: Send {
    /// Writes raw bytes (the caller appends the terminator).
    fn write_all(&mut self, buf: &[u8]) -> Result<()>;
    /// Reads one `\n`-terminated line, or `None` on timeout.
    fn read_line(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>>;
    /// Throws away anything buffered from previous operations.
    fn drain(&mut self) -> Result<()>;
    /// Human readable description of where the bytes go.
    fn describe(&self) -> String;
    /// Re-opens the underlying link after a failure, if the transport supports it.
    fn reopen(&mut self) -> Result<()> {
        Ok(())
    }
}

/// Parsed form of a transport URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportSpec {
    Serial {
        path: String,
    },
    Tcp {
        host: String,
        port: u16,
    },
    /// The dashboard's `/api/v1/scpi` passthrough; lets several processes share
    /// one serial port because the dashboard owns it exclusively.
    Http {
        url: String,
    },
    Ssh {
        user: String,
        host: String,
        port: u16,
        device: String,
        identity: Option<String>,
    },
    Sim {
        /// Optional RNG seed so runs are reproducible.
        seed: u64,
    },
}

impl TransportSpec {
    /// Parses `serial:...`, `tcp://...`, `ssh://...` or `sim:`.
    pub fn parse(s: &str) -> Result<Self> {
        let s = s.trim();
        if s.is_empty() {
            return Err(Error::invalid("empty transport spec"));
        }
        if let Some(path) = s.strip_prefix("serial:") {
            return Ok(TransportSpec::Serial {
                path: path.to_string(),
            });
        }
        if path_like(s) {
            // Bare device path such as /dev/ttyACM0.
            return Ok(TransportSpec::Serial {
                path: s.to_string(),
            });
        }
        if s == "sim:" || s == "sim" || s.starts_with("sim:") {
            let seed = s
                .strip_prefix("sim:")
                .and_then(|rest| rest.split('?').next())
                .and_then(|rest| rest.parse::<u64>().ok())
                .unwrap_or(0x4510);
            return Ok(TransportSpec::Sim { seed });
        }
        if s.starts_with("http://") || s.starts_with("https://") {
            let base = s.trim_end_matches('/');
            let base = base.trim_end_matches("/api/v1");
            return Ok(TransportSpec::Http {
                url: format!("{base}/api/v1/scpi"),
            });
        }
        if let Some(rest) = s.strip_prefix("tcp://") {
            let (host, port) = split_host_port(rest, 4001)?;
            return Ok(TransportSpec::Tcp { host, port });
        }
        if let Some(rest) = s.strip_prefix("ssh://") {
            return parse_ssh(rest);
        }
        Err(Error::invalid(format!(
            "unsupported transport spec {s:?}; expected serial:PATH, tcp://HOST:PORT, ssh://USER@HOST[/DEV], http://HOST:PORT or sim:"
        )))
    }

    /// Builds the transport described by this spec.
    pub fn build(&self) -> Result<Box<dyn Transport>> {
        match self.clone() {
            TransportSpec::Serial { path } => Ok(Box::new(SerialTransport::open(&path)?)),
            TransportSpec::Tcp { host, port } => Ok(Box::new(TcpTransport::open(&host, port)?)),
            TransportSpec::Http { url } => Ok(Box::new(HttpTransport::new(&url))),
            TransportSpec::Ssh {
                user,
                host,
                port,
                device,
                identity,
            } => Ok(Box::new(SshTransport::spawn(
                &user,
                &host,
                port,
                &device,
                identity.as_deref(),
            )?)),
            TransportSpec::Sim { seed } => Ok(Box::new(crate::sim::SimulatedInstrument::new(seed))),
        }
    }
}

fn path_like(s: &str) -> bool {
    // Anything without a scheme that looks like an absolute device path.
    (s.starts_with('/') || s.starts_with("./")) && !s.contains("://")
}

fn split_host_port(rest: &str, default_port: u16) -> Result<(String, u16)> {
    let rest = rest.trim_end_matches('/');
    match rest.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => {
            let port = port
                .parse::<u16>()
                .map_err(|_| Error::invalid(format!("bad port in {rest:?}")))?;
            if host.is_empty() {
                return Err(Error::invalid(format!("missing host in {rest:?}")));
            }
            Ok((host.to_string(), port))
        }
        _ => {
            if rest.is_empty() {
                Err(Error::invalid("missing host"))
            } else {
                Ok((rest.to_string(), default_port))
            }
        }
    }
}

fn parse_ssh(rest: &str) -> Result<TransportSpec> {
    // ssh://USER@HOST[:PORT][/DEVICE]
    let (authority, device) = match rest.split_once('/') {
        Some((auth, dev)) if !dev.is_empty() => (auth, format!("/{dev}")),
        Some((auth, _)) => (auth, DEFAULT_SSH_DEVICE.to_string()),
        None => (rest, DEFAULT_SSH_DEVICE.to_string()),
    };
    let (user, hostport) = authority
        .split_once('@')
        .ok_or_else(|| Error::invalid("ssh spec needs user@host"))?;
    if user.is_empty() {
        return Err(Error::invalid("ssh spec needs a user"));
    }
    let (host, port) = split_host_port(hostport, 22)?;
    Ok(TransportSpec::Ssh {
        user: user.to_string(),
        host,
        port,
        device,
        identity: None,
    })
}

/// Default device node used when an ssh spec names no device.
pub const DEFAULT_SSH_DEVICE: &str = "/dev/ttyACM0";
/// RS232 default of the ET45 family (irrelevant for CDC-ACM, used for bridges).
pub const DEFAULT_BAUD: u32 = 9600;

// ---------------------------------------------------------------------------
// serial
// ---------------------------------------------------------------------------

/// Local serial (or CDC-ACM) port.
pub struct SerialTransport {
    port: Box<dyn serialport::SerialPort>,
    path: String,
    leftover: Vec<u8>,
}

impl SerialTransport {
    pub fn open(path: &str) -> Result<Self> {
        let port = serialport::new(path, DEFAULT_BAUD)
            .timeout(Duration::from_millis(20))
            .open()?;
        Ok(Self {
            port,
            path: path.to_string(),
            leftover: Vec::new(),
        })
    }
}

impl Transport for SerialTransport {
    fn write_all(&mut self, buf: &[u8]) -> Result<()> {
        self.port.write_all(buf)?;
        self.port.flush()?;
        Ok(())
    }

    fn read_line(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>> {
        let deadline = Instant::now() + timeout;
        let mut chunk = [0u8; 512];
        loop {
            if let Some(pos) = self.leftover.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.leftover.drain(..=pos).collect();
                return Ok(Some(line));
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            match self.port.read(&mut chunk) {
                Ok(0) => {}
                Ok(n) => self.leftover.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {}
                Err(e) => return Err(Error::Io(e)),
            }
        }
    }

    fn drain(&mut self) -> Result<()> {
        self.leftover.clear();
        self.port.clear(serialport::ClearBuffer::Input)?;
        Ok(())
    }

    fn describe(&self) -> String {
        format!("serial:{} @ {} baud", self.path, DEFAULT_BAUD)
    }

    fn reopen(&mut self) -> Result<()> {
        *self = SerialTransport::open(&self.path)?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// tcp
// ---------------------------------------------------------------------------

/// TCP stream that carries the serial bytes, typically a `ser2net` listener.
pub struct TcpTransport {
    stream: BufReader<TcpStream>,
    host: String,
    port: u16,
    leftover: Vec<u8>,
}

impl TcpTransport {
    pub fn open(host: &str, port: u16) -> Result<Self> {
        let stream = TcpStream::connect((host, port))?;
        stream.set_read_timeout(Some(Duration::from_millis(100)))?;
        stream.set_nodelay(true)?;
        Ok(Self {
            stream: BufReader::new(stream),
            host: host.to_string(),
            port,
            leftover: Vec::new(),
        })
    }
}

impl Transport for TcpTransport {
    fn write_all(&mut self, buf: &[u8]) -> Result<()> {
        self.stream.get_mut().write_all(buf)?;
        self.stream.get_mut().flush()?;
        Ok(())
    }

    fn read_line(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>> {
        let deadline = Instant::now() + timeout;
        let mut chunk = [0u8; 512];
        loop {
            if let Some(pos) = self.leftover.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.leftover.drain(..=pos).collect();
                return Ok(Some(line));
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            match self.stream.get_mut().read(&mut chunk) {
                Ok(0) => return Err(Error::Closed),
                Ok(n) => self.leftover.extend_from_slice(&chunk[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(e) => return Err(Error::Io(e)),
            }
        }
    }

    fn drain(&mut self) -> Result<()> {
        self.leftover.clear();
        let mut garbage = [0u8; 512];
        let _ = self.stream.get_mut().set_nonblocking(true);
        while let Ok(n) = self.stream.get_mut().read(&mut garbage) {
            if n == 0 {
                break;
            }
        }
        let _ = self.stream.get_mut().set_nonblocking(false);
        let _ = self
            .stream
            .get_mut()
            .set_read_timeout(Some(Duration::from_millis(100)));
        Ok(())
    }

    fn describe(&self) -> String {
        format!("tcp://{}:{}", self.host, self.port)
    }

    fn reopen(&mut self) -> Result<()> {
        *self = TcpTransport::open(&self.host, self.port)?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// ssh (ssh user@host socat - /dev/ttyACM0,raw,echo=0)
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// http (the dashboard's /api/v1/scpi passthrough)
// ---------------------------------------------------------------------------

/// Talks to a running `lcr-gui` instance instead of the serial port directly.
///
/// This is what makes the MCP server and the dashboard coexist: the dashboard
/// is the only process that opens `/dev/ttyACM0`, and everything else relays
/// single SCPI round-trips through it over HTTP.
pub struct HttpTransport {
    url: String,
    pending: Vec<u8>,
}

impl HttpTransport {
    pub fn new(url: &str) -> Self {
        Self {
            url: url.to_string(),
            pending: Vec::new(),
        }
    }
}

impl Transport for HttpTransport {
    fn write_all(&mut self, buf: &[u8]) -> Result<()> {
        self.pending.extend_from_slice(buf);
        Ok(())
    }

    fn read_line(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>> {
        let command = String::from_utf8_lossy(&self.pending)
            .trim_end_matches(['\r', '\n'])
            .to_string();
        self.pending.clear();
        if command.is_empty() {
            return Ok(None);
        }
        let body = serde_json::json!({ "command": command });
        let response = ureq::post(&self.url)
            .timeout(Duration::from_secs(30))
            .send_json(body)
            .map_err(|e| match e {
                ureq::Error::Status(code, response) => Error::Io(std::io::Error::other(format!(
                    "dashboard returned HTTP {code}: {}",
                    response.into_string().unwrap_or_default()
                ))),
                ureq::Error::Transport(t) => Error::Io(std::io::Error::other(t.to_string())),
            })?;
        let text = response
            .into_string()
            .map_err(|e| Error::Io(std::io::Error::other(e.to_string())))?;
        let value: serde_json::Value =
            serde_json::from_str(&text).map_err(|_| Error::parse("HTTP reply", text.clone()))?;
        let hex = value
            .get("hex")
            .and_then(|v| v.as_str())
            .ok_or_else(|| Error::parse("HTTP reply field hex", text.clone()))?;
        let bytes =
            decode_hex(hex).ok_or_else(|| Error::parse("HTTP reply hex", hex.to_string()))?;
        Ok(Some(bytes))
    }

    fn drain(&mut self) -> Result<()> {
        self.pending.clear();
        Ok(())
    }

    fn describe(&self) -> String {
        format!("http ({})", self.url)
    }
}

fn decode_hex(text: &str) -> Option<Vec<u8>> {
    let text = text.trim();
    if text.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() / 2);
    let bytes = text.as_bytes();
    let value = |c: u8| -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    };
    let mut index = 0;
    while index < bytes.len() {
        out.push(value(bytes[index])? << 4 | value(bytes[index + 1])?);
        index += 2;
    }
    Some(out)
}

/// Runs the byte stream through `ssh … socat - <device>`.
///
/// This is what makes the meter usable from a workstation without installing
/// anything on the machine the USB cable is plugged into (socat is part of
/// every usual Linux base install, including Arch).
pub struct SshTransport {
    child: Child,
    stdin: std::process::ChildStdin,
    lines: Receiver<Vec<u8>>,
    target: String,
    identity: Option<String>,
    port: u16,
    device: String,
    eof: bool,
}

impl SshTransport {
    pub fn spawn(
        user: &str,
        host: &str,
        port: u16,
        device: &str,
        identity: Option<&str>,
    ) -> Result<Self> {
        let identity = identity.map(str::to_string);
        let mut cmd = Command::new("ssh");
        cmd.arg("-T")
            .arg("-o")
            .arg("BatchMode=yes")
            .arg("-o")
            .arg("ConnectTimeout=8")
            .arg("-o")
            .arg("ServerAliveInterval=10")
            .arg("-o")
            .arg("ServerAliveCountMax=3")
            .arg("-o")
            .arg("StrictHostKeyChecking=accept-new")
            .arg("-p")
            .arg(port.to_string());
        if let Some(key) = &identity {
            cmd.arg("-i").arg(key);
        }
        cmd.arg(format!("{user}@{host}"))
            .arg("socat")
            .arg("-")
            .arg(format!("{device},raw,echo=0"));
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = cmd.spawn().map_err(|e| {
            Error::Io(std::io::Error::new(
                e.kind(),
                format!("failed to spawn ssh: {e}"),
            ))
        })?;
        let stdin = child.stdin.take().ok_or(Error::Closed)?;
        let stdout = child.stdout.take().ok_or(Error::Closed)?;

        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        spawn_line_reader(stdout, tx);

        Ok(Self {
            child,
            stdin,
            lines: rx,
            target: format!("{user}@{host}"),
            identity,
            port,
            device: device.to_string(),
            eof: false,
        })
    }
}

/// Reads `\n`-terminated lines from a blocking reader into a channel, so that
/// [`SshTransport::read_line`] can implement a timeout.
fn spawn_line_reader<R: Read + Send + 'static>(reader: R, tx: Sender<Vec<u8>>) {
    thread::Builder::new()
        .name("et4510-ssh-reader".into())
        .spawn(move || {
            let mut buf = BufReader::new(reader);
            let mut line = Vec::new();
            loop {
                line.clear();
                match buf.read_until(b'\n', &mut line) {
                    Ok(0) => break,
                    Ok(_) => {
                        if tx.send(line.clone()).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        })
        .expect("spawn ssh reader thread");
}

impl Transport for SshTransport {
    fn write_all(&mut self, buf: &[u8]) -> Result<()> {
        self.stdin.write_all(buf)?;
        self.stdin.flush()?;
        Ok(())
    }

    fn read_line(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>> {
        match self.lines.recv_timeout(timeout) {
            Ok(line) => Ok(Some(line)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => {
                self.eof = true;
                Ok(None)
            }
        }
    }

    fn drain(&mut self) -> Result<()> {
        while self.lines.try_recv().is_ok() {}
        Ok(())
    }

    fn describe(&self) -> String {
        format!("ssh://{}:{} -> {}", self.target, self.port, self.device)
    }

    fn reopen(&mut self) -> Result<()> {
        let (user, host) = self
            .target
            .split_once('@')
            .ok_or_else(|| Error::invalid("bad ssh target"))?;
        let user = user.to_string();
        let host = host.to_string();
        let _ = self.child.kill();
        let _ = self.child.wait();
        *self = SshTransport::spawn(
            &user,
            &host,
            self.port,
            &self.device,
            self.identity.as_deref(),
        )?;
        self.eof = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_transport_specs() {
        assert_eq!(
            TransportSpec::parse("serial:/dev/ttyACM0").unwrap(),
            TransportSpec::Serial {
                path: "/dev/ttyACM0".into()
            }
        );
        assert_eq!(
            TransportSpec::parse("/dev/ttyUSB0").unwrap(),
            TransportSpec::Serial {
                path: "/dev/ttyUSB0".into()
            }
        );
        assert_eq!(
            TransportSpec::parse("tcp://192.168.1.5:4001").unwrap(),
            TransportSpec::Tcp {
                host: "192.168.1.5".into(),
                port: 4001
            }
        );
        assert_eq!(
            TransportSpec::parse("ssh://bzbk007@192.168.10.68").unwrap(),
            TransportSpec::Ssh {
                user: "bzbk007".into(),
                host: "192.168.10.68".into(),
                port: 22,
                device: "/dev/ttyACM0".into(),
                identity: None
            }
        );
        assert_eq!(
            TransportSpec::parse("ssh://root@10.0.0.2:2222/dev/ttyUSB0").unwrap(),
            TransportSpec::Ssh {
                user: "root".into(),
                host: "10.0.0.2".into(),
                port: 2222,
                device: "/dev/ttyUSB0".into(),
                identity: None
            }
        );
        assert_eq!(
            TransportSpec::parse("http://192.168.10.68:4580").unwrap(),
            TransportSpec::Http {
                url: "http://192.168.10.68:4580/api/v1/scpi".into()
            }
        );
        assert_eq!(
            TransportSpec::parse("http://192.168.10.68:4580/").unwrap(),
            TransportSpec::Http {
                url: "http://192.168.10.68:4580/api/v1/scpi".into()
            }
        );
        assert!(matches!(
            TransportSpec::parse("sim:").unwrap(),
            TransportSpec::Sim { .. }
        ));
        assert!(TransportSpec::parse("gopher://x").is_err());
    }
}
