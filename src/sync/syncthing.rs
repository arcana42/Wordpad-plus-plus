//! Finds the Syncthing installed on this computer and talks to it. Only ever
//! connects to this computer; nothing here reaches the network itself.
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Why Sync is grayed out.
#[derive(Debug, PartialEq)]
pub enum Unavailable {
    NotFound,
    NotRunning,
    /// Found, but its settings rule this out (the reason is for the user).
    Unusable(String),
}

impl std::fmt::Display for Unavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::NotFound => f.write_str("Syncthing not found"),
            Self::NotRunning => f.write_str("Syncthing isn't running"),
            Self::Unusable(why) => f.write_str(why),
        }
    }
}

/// The command that starts a Syncthing which is installed the usual way: the
/// service that Linux packages bring, or what Syncthing Windows Setup adds.
fn starter() -> Option<std::process::Command> {
    if cfg!(windows) {
        let control = var("LOCALAPPDATA")?.join(r"Programs\Syncthing\stctl.exe");
        control.is_file().then(|| {
            let mut c = std::process::Command::new(control);
            c.args(["--start", "-q"]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
            c
        })
    } else {
        let units = ["/etc/systemd/user", "/usr/local/lib/systemd/user", "/usr/lib/systemd/user", "/lib/systemd/user"];
        let service = units.iter().any(|d| Path::new(d).join("syncthing.service").is_file());
        (service && Path::new("/run/systemd/system").is_dir()).then(|| {
            let mut c = std::process::Command::new("systemctl");
            // Now, and whenever this user signs in.
            c.args(["--user", "enable", "--now", "syncthing.service"]);
            c
        })
    }
}
pub fn can_start() -> bool {
    starter().is_some()
}
/// Starts it and waits until it answers. The first time, it makes its keys.
pub fn start() -> Result<(), String> {
    let mut command = starter().ok_or("Syncthing not found")?;
    let out = command.stdin(std::process::Stdio::null()).output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        return Err(why.lines().find(|l| !l.trim().is_empty()).map_or_else(|| out.status.to_string(), |l| l.trim().into()));
    }
    let mut last = Unavailable::NotRunning;
    for _ in 0..60 {
        match Syncthing::find() {
            Ok(_) => return Ok(()),
            Err(why @ Unavailable::Unusable(_)) => last = why,
            Err(_) => {}
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Err(last.to_string())
}

/// Where Ditto is, from Syncthing's settings: also while it isn't running.
pub fn ditto() -> Option<PathBuf> {
    let path = config_dirs().into_iter().map(|d| d.join("config.xml")).find(|p| p.is_file())?;
    let text = std::fs::read_to_string(path).ok()?;
    let doc = roxmltree::Document::parse(&text).ok()?;
    let is = |n: &roxmltree::Node| n.has_tag_name("folder") && n.attribute("id") == Some(super::pair::FOLDER);
    let folder = doc.root_element().children().find(is)?;
    super::pair::expand(folder.attribute("path")?).canonicalize().ok()
}

pub struct Syncthing {
    address: SocketAddr,
    key: String,
    /// Syncthing's own certificate, where its control page uses HTTPS.
    certificate: Option<PathBuf>,
    pub my_id: String,
}

fn var(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The folders Syncthing keeps its settings in, the likeliest first.
pub(super) fn config_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = ["STCONFDIR", "STHOMEDIR"].iter().filter_map(|v| var(v)).collect();
    if cfg!(windows) {
        dirs.extend(var("LOCALAPPDATA").map(|d| d.join("Syncthing")));
    } else if cfg!(target_os = "macos") {
        dirs.extend(var("HOME").map(|d| d.join("Library/Application Support/Syncthing")));
    } else {
        dirs.extend(var("XDG_STATE_HOME").map(|d| d.join("syncthing")));
        dirs.extend(var("HOME").map(|d| d.join(".local/state/syncthing")));
        // Before Syncthing 1.27.
        dirs.extend(var("XDG_CONFIG_HOME").map(|d| d.join("syncthing")));
        dirs.extend(var("HOME").map(|d| d.join(".config/syncthing")));
    }
    dirs
}

/// The address and access key in a `config.xml`, and the certificate if the
/// control page uses HTTPS.
fn read_config(path: &Path) -> Result<(SocketAddr, String, Option<PathBuf>), Unavailable> {
    let unusable = |why: &str| Unavailable::Unusable(why.into());
    let text = std::fs::read_to_string(path).map_err(|_| unusable("Syncthing's settings can't be read"))?;
    let doc = roxmltree::Document::parse(&text).map_err(|_| unusable("Syncthing's settings can't be read"))?;
    let gui = doc.root_element().children().find(|n| n.has_tag_name("gui")).ok_or_else(|| unusable("Syncthing's control page is off"))?;
    if gui.attribute("enabled") == Some("false") {
        return Err(unusable("Syncthing's control page is off"));
    }
    let certificate = (gui.attribute("tls") == Some("true")).then(|| path.with_file_name("https-cert.pem"));
    let text = |tag: &str| gui.children().find(|n| n.has_tag_name(tag)).and_then(|n| n.text()).unwrap_or("").trim().to_string();
    let key = text("apikey");
    if key.is_empty() || key.contains(|c: char| c.is_control()) {
        return Err(unusable("Syncthing has no access key"));
    }
    let address = local(&text("address")).ok_or_else(|| unusable("Syncthing's control page isn't on this computer's usual address"))?;
    Ok((address, key, certificate))
}

/// Where to reach a listening address from this computer. The access key is
/// sent there, so anything but this computer itself is refused.
fn local(address: &str) -> Option<SocketAddr> {
    let (host, port) = address.rsplit_once(':')?;
    let port = port.parse().ok()?;
    let ip = match host.trim_matches(['[', ']']) {
        "" | "0.0.0.0" | "localhost" => IpAddr::V4(Ipv4Addr::LOCALHOST),
        "::" => IpAddr::V6(Ipv6Addr::LOCALHOST),
        host => host.parse().ok()?,
    };
    ip.is_loopback().then(|| SocketAddr::new(ip, port))
}

impl Syncthing {
    pub fn find() -> Result<Self, Unavailable> {
        let path = config_dirs().into_iter().map(|d| d.join("config.xml")).find(|p| p.is_file()).ok_or(Unavailable::NotFound)?;
        let (address, key, certificate) = read_config(&path)?;
        let mut found = Self { address, key, certificate, my_id: String::new() };
        let status = match found.request("GET", "/rest/system/status", None) {
            Ok(v) => v,
            Err(Failure::Connect) => return Err(Unavailable::NotRunning),
            Err(Failure::Certificate) => return Err(Unavailable::Unusable("The program on Syncthing's address isn't your Syncthing".into())),
            Err(Failure::NoHttps(why)) => return Err(Unavailable::Unusable(format!("Syncthing's control page uses HTTPS, which didn't work here ({why})"))),
            Err(Failure::Status(401 | 403, _)) => return Err(Unavailable::Unusable("Syncthing refused the access key in its settings".into())),
            Err(e) => return Err(Unavailable::Unusable(format!("Syncthing didn't answer properly ({e})"))),
        };
        found.my_id = status["myID"].as_str().unwrap_or("").into();
        if found.my_id.is_empty() {
            return Err(Unavailable::Unusable("Syncthing didn't answer properly".into()));
        }
        Ok(found)
    }

    #[cfg(test)]
    pub fn at(address: SocketAddr, my_id: &str) -> Self {
        Self { address, key: String::new(), certificate: None, my_id: my_id.into() }
    }
    /// Where it takes connections from other devices, as seen from here.
    pub fn listens(&self) -> Option<SocketAddr> {
        let status = self.get("/rest/system/status").ok()?;
        let on = status["connectionServiceStatus"].as_object()?;
        on.iter().filter(|(_, about)| about["error"].is_null()).find_map(|(at, _)| {
            let at = ["tcp://", "tcp4://", "tcp6://"].iter().find_map(|s| at.strip_prefix(s))?;
            let (host, port) = at.split(['/', '?']).next()?.rsplit_once(':')?;
            let host = host.trim_matches(['[', ']']);
            let ip = match host {
                "" | "0.0.0.0" => IpAddr::V4(Ipv4Addr::LOCALHOST),
                "::" => IpAddr::V6(Ipv6Addr::LOCALHOST),
                host => host.parse().ok()?,
            };
            Some(SocketAddr::new(ip, port.parse().ok()?))
        })
    }

    pub fn get(&self, path: &str) -> Result<Value, Failure> {
        self.request("GET", path, None)
    }
    pub fn post(&self, path: &str, body: &Value) -> Result<Value, Failure> {
        self.request("POST", path, Some(body))
    }
    pub fn patch(&self, path: &str, body: &Value) -> Result<Value, Failure> {
        self.request("PATCH", path, Some(body))
    }
    pub fn delete(&self, path: &str) -> Result<Value, Failure> {
        self.request("DELETE", path, None)
    }

    fn request(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, Failure> {
        let stream = TcpStream::connect_timeout(&self.address, Duration::from_millis(500)).map_err(|_| Failure::Connect)?;
        let io = |e: std::io::Error| Failure::Broken(e.to_string());
        stream.set_read_timeout(Some(Duration::from_secs(20))).map_err(io)?;
        stream.set_write_timeout(Some(Duration::from_secs(20))).map_err(io)?;
        let body = body.map(Value::to_string).unwrap_or_default();
        // HTTP/1.0 keeps the answer in one piece and closes after it.
        let message = format!(
            "{method} {path} HTTP/1.0\r\nHost: {}\r\nX-API-Key: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            self.address, self.key, body.len()
        );
        let answer = match &self.certificate {
            None => talk(stream, message.as_bytes()).map_err(io)?,
            // Read each time: Syncthing makes a new one now and then.
            Some(path) => super::https::talk(self.address, stream, path, message.as_bytes())?,
        };
        let split = answer.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(|| Failure::Broken("no answer".into()))?;
        let status: u16 = std::str::from_utf8(&answer[..split]).ok()
            .and_then(|h| h.split(' ').nth(1)).and_then(|s| s.parse().ok())
            .ok_or_else(|| Failure::Broken("not HTTP".into()))?;
        let body = &answer[split + 4..];
        if !(200..300).contains(&status) {
            return Err(Failure::Status(status, super::pair::clean(&String::from_utf8_lossy(body), 200)));
        }
        if body.iter().all(u8::is_ascii_whitespace) {
            return Ok(Value::Null);
        }
        serde_json::from_slice(body).map_err(|e| Failure::Broken(e.to_string()))
    }
}

/// Sends a request and reads the whole answer.
pub fn talk(mut stream: impl Read + Write, message: &[u8]) -> std::io::Result<Vec<u8>> {
    stream.write_all(message)?;
    stream.flush()?;
    let mut answer = Vec::new();
    stream.take(64 << 20).read_to_end(&mut answer)?;
    Ok(answer)
}

#[derive(Debug)]
pub enum Failure {
    Connect,
    /// Someone else answered. Nothing was sent to them.
    Certificate,
    NoHttps(String),
    Status(u16, String),
    Broken(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::Connect => f.write_str("Syncthing isn't running"),
            Self::Certificate => f.write_str("the program on Syncthing's address isn't your Syncthing"),
            Self::NoHttps(why) => write!(f, "HTTPS didn't work ({why})"),
            Self::Status(code, why) => write!(f, "Syncthing answered {code} {why}"),
            Self::Broken(why) => write!(f, "Syncthing's answer was cut off ({why})"),
        }
    }
}

impl From<Failure> for String {
    fn from(f: Failure) -> String {
        f.to_string()
    }
}
