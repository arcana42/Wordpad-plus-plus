//! File → Sync: keeps the folder Ditto the same on the user's computers and
//! phones. Syncthing, which has to be on the computer, does the syncing; this
//! sets it up. Everything here happens on other threads, and the windows show
//! what `shown` says.
mod browsers;
mod code;
mod tiles;
mod ticket;
mod https;
mod internet;
mod network;
mod pair;
mod syncthing;

use code::Code;
use pair::{Caller, Joining};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed}, Mutex, MutexGuard},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use syncthing::{Syncthing, Unavailable};

type Result<T> = std::result::Result<T, String>;

/// How File → Sync stands.
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// Grayed out: a word or two for the menu, and the reason in full.
    Unavailable(&'static str, String),
    /// Syncthing is installed but isn't running: choosing it offers to start it.
    Stopped,
    /// Not set up yet: choosing it opens the window.
    New,
    Off,
    On,
}
/// What the Sync window shows.
#[derive(Clone, Debug, Default)]
pub struct Shown {
    /// This computer's Syncthing ID, for a phone to scan.
    pub id: String,
    /// Where Ditto is. None until it is made.
    pub folder: Option<PathBuf>,
    /// The code to use on the other device, and when it stops working. Empty
    /// while it leads nowhere, as without a network.
    pub code: Option<(String, u64)>,
    /// What the code is for.
    pub reach: Reach,
    /// Waiting for the computer that showed a code.
    pub joining: bool,
    /// A device that wants to connect without a code: its ID and name.
    pub caller: Option<(String, String)>,
    /// Pages on other computers of the network can connect.
    pub network: bool,
    /// With the same STUN server, pages can connect over the internet.
    pub stun: String,
    /// To be answered with `answer` before anything goes on.
    pub question: Option<String>,
    /// The devices that have Ditto, and how each is doing.
    pub peers: Vec<(String, &'static str)>,
    /// What happened last, and whether it is a problem.
    pub said: String,
    pub problem: bool,
}
impl Shown {
    /// The line at the bottom of the window.
    pub fn line(&self) -> String {
        if let Some((id, name)) = &self.caller {
            let name = if name.is_empty() { "A device".into() } else { format!("“{name}”") };
            return format!("{name} wants to connect. Allow it only if it is yours and shows this ID:\n{id}");
        }
        match &self.code {
            Some((text, _)) if text.is_empty() && !self.problem => return "Finding out how this computer can be reached. The code shows again by itself.".into(),
            Some((_, until)) if self.said.is_empty() || self.said == WAITING => return format!("{} It works once, for {} more. You can close this window, but keep Wordpad++ open, or open it again.", self.reach.next(), time_left(*until)),
            _ if !self.said.is_empty() || self.peers.is_empty() => return self.said.clone(),
            _ => {}
        }
        let mut names: Vec<String> = self.peers.iter().take(3).map(|(name, how)| format!("{name} ({how})")).collect();
        if self.peers.len() > 3 {
            names.push(format!("{} more", self.peers.len() - 3));
        }
        format!("Shared with {}. To take a device out, use Syncthing.", names.join(", "))
    }
}
impl Shown {
    pub fn tiles(&self) -> String {
        self.code.as_ref().map_or_else(String::new, |c| {
            if self.reach==Reach::Internet { tiles::internet_tiles(&c.0).unwrap_or_default() }
            // They are of no use without an address to go with them.
            else if tiles::address(&c.0).is_some() { tiles::grid(&c.0) }
            else { String::new() }
        })
    }
    pub fn tile_host(&self) -> Option<String> {
        if self.reach==Reach::Internet {
            return tiles::internet_tiles(&self.code.as_ref()?.0).map(|_|String::new());
        }
        let ip = tiles::address(&self.code.as_ref()?.0)?;
        Some(if ip.is_loopback() {String::new()} else {format!("@{ip}")})
    }
    pub fn tile_copy(&self) -> String {
        self.tile_host().map(|host|format!("{}{host}",self.tiles())).unwrap_or_default()
    }
    /// Attach a LAN WebRTC route for HTTPS phones. Keep Copy compatible with older clients.
    pub fn square(&self) -> (String, &'static str) {
        match &self.code {
            Some((text, _)) if !text.is_empty() => {
                let mut qr = text.clone();
                if self.reach == Reach::Network {
                    let full = text.split('*').next().unwrap_or("");
                    if let Some(at) = full.split_once('@').and_then(|t| internet::local(t.1)) {
                        qr = code::whole(&format!("{full}~{at}"));
                    }
                }
                let qr = tiles::compact(&qr,self.reach).unwrap_or(qr);
                (qr, match self.reach {
                    Reach::Here => "This computer only. Paste the code in the HTML version.",
                    Reach::Network => "Same network. In the HTML version open Sync and tap Scan QR.",
                    Reach::Internet => "Internet. Paste all 18 emojis in the HTML version or scan this QR.",
                })
            }
            _ => (self.id.clone(), PHONE),
        }
    }
}
/// Where the other device is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Reach {
    #[default]
    Here,
    Network,
    Internet,
}
impl Reach {
    pub const ALL: [Reach; 3] = [Reach::Here, Reach::Network, Reach::Internet];
    fn word(self) -> &'static str {
        ["here", "network", "internet"][self as usize]
    }
    fn next(self) -> &'static str {
        match self {
            Reach::Here => "Paste this in Wordpad++'s HTML version, in a browser on this computer.",
            Reach::Network if cfg!(windows) => "Paste this in Wordpad++ or its HTML version on the other computer. If Windows asks, allow Wordpad++ on the network.",
            Reach::Network => "Paste this in Wordpad++ or its HTML version on the other computer.",
            Reach::Internet => "Paste this in Wordpad++ or its HTML version there. If a browser shows a reply, paste that here.",
        }
    }
}
const WAITING: &str = "Waiting for the other computer.";
/// Said in the Sync window, on Windows and Linux.
pub const START: &str = if cfg!(windows) {
    "Syncthing is installed but isn't running. Start it?"
} else {
    "Syncthing is installed but isn't running. Start it now, and each time you sign in?"
};
pub const OTHER: &str = "Paste emojis with @address, a full code or a reply";
/// Undoes what `Reach::Network` lets in. There only while it does.
pub const KEEP_OUT: &str = "Disable LAN access";
/// Over the field for `stun`, and what is in that while it is empty.
pub const STUN: &str = "STUN server (optional, tried before LAN)";
pub const STUN_LIKE: &str = "stun.example.com:3478";
pub const PHONE: &str = "Scan this in the phone’s Syncthing app, then allow it here.";
#[derive(Default)]
struct State {
    status: Option<Status>,
    shown: Shown,
    /// For the main window.
    news: Option<String>,
    /// The code that waits to be used.
    pending: Option<Code>,
    /// The way that was chosen for it. `shown.reach` is the one that works now.
    way: Reach,
    /// Why that way didn't work when it was tried last.
    short: Option<String>,
    /// The Sync window is open.
    watched: bool,
    attending: bool,
    answer: Option<bool>,
    stop_joining: bool,
    /// Being turned on or off.
    turning: bool,
    /// Syncthing is being started, or just was and Sync can be set up.
    starting: bool,
    ready: bool,
}
static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    let mut state: MutexGuard<Option<State>> = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(state.get_or_insert_with(State::default))
}
fn say(text: impl Into<String>, problem: bool) {
    let text = text.into();
    with(|s| (s.shown.said, s.shown.problem) = (text, problem));
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

// ----- What is kept between sessions

const INVITE: &str = "sync-code.json";
const JOINING: &str = "sync-joining.json";
/// The code of a page on this computer that was typed here, while the page
/// is waited for.
const PAGE: &str = "sync-page.json";
/// The Ditto folder that Wordpad++ made or the user said yes to.
const AGREED: &str = "sync-folder.json";
/// Who else can connect than browsers on this computer: those on the network,
/// and with a STUN server those on the internet.
const NETWORK: &str = "sync-browsers.json";

fn kept(name: &str) -> Option<PathBuf> {
    crate::size_file().map(|p| p.with_file_name(name))
}
/// Writes a file that only this user can read.
fn keep(name: &str, value: &Value) -> Result<()> {
    let path = kept(name).ok_or("The settings folder can't be found.")?;
    // Each program its own, so that two never write the same one.
    let new = path.with_extension(format!("new{}", std::process::id()));
    let write = || -> std::io::Result<()> {
        fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
        let _ = fs::remove_file(&new);
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut f = options.open(&new)?;
        f.write_all(value.to_string().as_bytes())?;
        f.sync_all()?;
        fs::rename(&new, &path)
    };
    write().map_err(|e| {
        let _ = fs::remove_file(&new);
        e.to_string()
    })
}
fn read(name: &str) -> Option<Value> {
    let path = kept(name)?;
    // On Windows it can't be opened for the moment in which it is replaced.
    let data = (0..5).find_map(|_| match fs::read(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            thread::sleep(Duration::from_millis(5));
            None
        }
        read => Some(read.ok()),
    });
    serde_json::from_slice(&data??).ok()
}
/// Removes what was kept, or at least empties it. An error if it is still
/// there.
fn forget(name: &str) -> Result<()> {
    let path = kept(name).ok_or("The settings folder can't be found")?;
    match fs::remove_file(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => fs::write(&path, "{}").map_err(|_| e.to_string()),
        _ => Ok(()),
    }
}

/// A code that was shown and works.
struct Invite {
    code: Code,
    /// The computer that used it. It works for no other then.
    by: Option<String>,
    /// None until everything for it was found to work.
    reach: Option<Reach>,
    /// What the user said yes to: the folder it lets the other device have.
    terms: Value,
}
impl Invite {
    fn keep(&self) -> Result<()> {
        keep(INVITE, &json!({ "code": self.code.show(), "by": self.by, "reach": self.reach.map(Reach::word), "terms": self.terms }))
    }
    /// The same, with the devices that the user let in since.
    fn agreed(&self) -> Value {
        let mut all = self.terms.clone();
        if let Some(more) = read(AGREED).filter(|a| a["folder"] == all["folder"]) {
            if let (Some(all), Some(more)) = (all["devices"].as_array_mut(), more["devices"].as_array()) {
                all.extend(more.iter().cloned());
            }
        }
        all
    }
}
/// The code that was shown, if it still works. An error if that can't be told.
fn kept_code() -> Result<Option<Invite>> {
    let text = match fs::read(kept(INVITE).ok_or("The settings folder can't be found")?) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        text => text.map_err(|e| e.to_string())?,
    };
    let invite = || {
        let v: Value = serde_json::from_slice(&text).ok()?;
        Some(Invite { code: Code::read(v["code"].as_str()?).ok()?, by: v["by"].as_str().map(String::from), reach: Reach::ALL.into_iter().find(|r| v["reach"] == r.word()), terms: v["terms"].clone() })
    };
    Ok(invite().filter(|i| !i.code.expired(now())))
}
/// Held while a code is made, used or taken back, so that Wordpad++ windows
/// never do two of these at once.
fn code_turn() -> Result<fs::File> {
    let path = kept("sync-code.lock").ok_or("The settings folder can't be found")?;
    fs::create_dir_all(path.parent().unwrap_or(Path::new("."))).map_err(|e| e.to_string())?;
    for _ in 0..40 {
        if let Some(turn) = crate::drafts::lease(&path) {
            return Ok(turn);
        }
        thread::sleep(Duration::from_millis(50));
    }
    Err("Another Wordpad++ window is busy with it, or the settings folder can't be written".into())
}
/// Held while this window waits for the other computer, so that another
/// Wordpad++ window doesn't take that for a join that was cut off.
fn joining_turn() -> Option<fs::File> {
    let path = kept("sync-joining.lock")?;
    fs::create_dir_all(path.parent()?).ok()?;
    crate::drafts::lease(&path)
}
/// Whether there is a note of a join that isn't finished or undone.
fn cut_off() -> bool {
    kept(JOINING).is_some_and(|p| fs::read(p).map_or_else(|e| e.kind() != std::io::ErrorKind::NotFound, |t| t != b"{}"))
}
/// Undoes a join that a crash or a shutdown cut off, for who has the turn to
/// join. An error if that isn't done yet: what it needs for it stays until
/// then, and nothing new may start.
fn mend_held(st: &Syncthing) -> Result<()> {
    if !cut_off() {
        return Ok(());
    }
    let undo = || -> Result<()> {
        let path = kept(JOINING).ok_or("The settings folder can't be found")?;
        let text = fs::read(&path).map_err(|e| e.to_string())?;
        let Some(cut) = serde_json::from_slice(&text).ok().as_ref().and_then(Joining::from_json) else {
            // Nothing can be done with it, but it isn't thrown away either.
            return fs::rename(&path, path.with_extension("unreadable")).map_err(|e| e.to_string());
        };
        // Connected after all, or as it was before.
        if !pair::give_up(st, &cut)? && !pair::undone(st, &cut)? {
            return Err("Syncthing didn't keep the change".into());
        }
        forget(JOINING)
    };
    undo().map_err(|e| format!("An earlier try to connect was cut off, and what it changed can't be put back yet ({e}). Nothing new was started. Try again in a moment."))
}
/// The turn to join, with a moment for whoever has it, such as `mend_soon`.
fn my_turn() -> Result<fs::File> {
    for _ in 0..30 {
        if let Some(turn) = joining_turn() {
            return Ok(turn);
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err("Another Wordpad++ window is connecting already.".into())
}
/// Before something new starts, sees to what was cut off.
fn mend_first(st: &Syncthing) -> Result<()> {
    if !cut_off() {
        return Ok(());
    }
    let _turn = my_turn()?;
    let done = mend_held(st);
    if done.is_err() {
        mend_soon();
    }
    done
}
/// Undoes it as soon as Syncthing lets it.
fn mend_soon() {
    static ONE: AtomicBool = AtomicBool::new(false);
    if !cut_off() || ONE.swap(true, Relaxed) {
        return;
    }
    thread::spawn(|| {
        while cut_off() {
            if let (Ok(st), Some(_turn)) = (Syncthing::find(), joining_turn()) {
                let _ = mend_held(&st);
            }
            thread::sleep(Duration::from_secs(5));
        }
        ONE.store(false, Relaxed);
    });
}

// ----- For the windows

/// Where Ditto goes unless the user says otherwise.
pub fn usual_folder() -> PathBuf {
    pair::home().unwrap_or_default().join(pair::FOLDER)
}

/// The Ditto folder, if there is one.
pub fn ditto() -> Option<PathBuf> {
    syncthing::ditto()
}
/// The device that last changed or removed a file in Ditto, as far as
/// Syncthing tells: its name, and whether it is this one.
fn changed_by(file: &Path) -> Option<(String, bool)> {
    let inside = file.parent()?.canonicalize().ok()?.join(file.file_name()?);
    let inside = inside.strip_prefix(ditto()?).ok()?.to_str()?.replace('\\', "/");
    let name: String = inside.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    let st = Syncthing::find().ok()?;
    let known = st.get(&format!("/rest/db/file?folder={}&file={name}", pair::FOLDER)).ok()?;
    let by = known["local"]["modifiedBy"].as_str().filter(|d| d.len() == 7)?;
    Some((pair::name_of(&st, by).unwrap_or_default(), st.my_id.starts_with(by)))
}
/// Whether this computer made a file in Ditto.
pub fn made_here(file: &Path) -> bool {
    changed_by(file).is_some_and(|by| by.1)
}
/// What the device that did is called, if that is known.
pub fn done_by(file: &Path) -> Option<String> {
    changed_by(file).map(|by| by.0).filter(|name| !name.is_empty())
}
/// This computer's Syncthing ID, or nothing while it isn't running.
pub fn this_device() -> String {
    Syncthing::find().map(|st| st.my_id).unwrap_or_default()
}

fn look() -> Status {
    let st = match Syncthing::find() {
        Ok(st) => st,
        Err(Unavailable::NotFound | Unavailable::NotRunning) if syncthing::can_start() => return Status::Stopped,
        Err(why) => {
            let short = match why {
                Unavailable::NotFound => "not found",
                Unavailable::NotRunning => "not running",
                Unavailable::Unusable(_) => "why?",
            };
            return Status::Unavailable(short, why.to_string());
        }
    };
    mend_soon();
    match pair::state(&st) {
        Ok(state) => {
            let peers = if state.is_some() { pair::peers(&st).unwrap_or_default() } else { vec![] };
            with(|s| {
                s.shown.id = st.my_id.clone();
                s.shown.folder = state.as_ref().map(|f| f.0.clone());
                s.shown.peers = peers;
            });
            match state {
                Some((_, true, 1..)) => Status::On,
                Some((_, false, 1..)) => Status::Off,
                _ => Status::New,
            }
        }
        Err(why) => Status::Unavailable("why?", why),
    }
}
/// Looks how Sync stands, for the File menu that is about to open. Waits for
/// the answer only a moment: `status` has it when it comes.
pub fn refresh() {
    let (done, answer) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let status = look();
        with(|s| s.status = Some(status));
        let _ = done.send(());
    });
    let _ = answer.recv_timeout(Duration::from_millis(150));
}
/// None until it is known.
pub fn status() -> Option<Status> {
    with(|s| s.status.clone())
}
/// A word for the menu if Sync is on, but nothing can sync now.
pub fn idle() -> &'static str {
    with(|s| match &s.shown.peers[..] {
        _ if s.status != Some(Status::On) => "",
        peers if peers.is_empty() || peers.iter().any(|p| matches!(p.1, pair::UP_TO_DATE | pair::SYNCING)) => "",
        _ => "waiting",
    })
}
pub fn shown() -> Shown {
    with(|s| s.shown.clone())
}
/// Something to tell in the main window, once.
pub fn news() -> Option<String> {
    with(|s| s.news.take())
}
/// Whether something is going on that `news` can come from.
pub fn active() -> bool {
    with(|s| s.pending.is_some() || s.shown.joining || s.news.is_some() || s.attending || s.turning || s.starting || s.ready)
}
/// The code as it is shown: with where it works, so that no device has to
/// guess that. None if it can't work now.
fn show(code: &Code, reach: Reach) -> Option<String> {
    let near = || if network_chosen() { network::places(false).join(",") } else { String::new() };
    let at = match reach {
        Reach::Here => HERE.into(),
        Reach::Network => Some(near()).filter(|n| !n.is_empty())?,
        // Two Syncthings find each other there without this.
        Reach::Internet if stun_chosen().is_none() => return None,
        Reach::Internet => format!("{}~{}", near(), internet::known()?),
    };
    Some(code::whole(&format!("{}@{at}", code.show())))
}
/// The same for the way that works now, and why that isn't the one chosen for
/// the code. While that one is away it is the network, if others are let in, or
/// this computer. It stays the same code with the same secret, so what someone
/// has already stays good.
fn show_now(code: &Code, way: Reach, short: Option<String>) -> (Reach, Option<String>, String) {
    if let Some(text) = show(code, way) {
        return (way, Some(text), String::new());
    }
    let why = match way {
        Reach::Here => None,
        Reach::Network => Some("This computer isn't on a network now.".into()),
        Reach::Internet if stun_chosen().is_none() => Some("No STUN server is set.".into()),
        // Without either it is still being asked.
        Reach::Internet => internet::trouble().or(short),
    };
    let next = why.and_then(|why| [Reach::Network, Reach::Here].into_iter().filter(|r| *r != way).find_map(|r| Some((r, Some(show(code, r)?), why.clone()))));
    next.unwrap_or((way, None, String::new()))
}
/// A browser on the same computer.
const HERE: &str = "here";
/// Whether browsers on the network may connect, as it was last chosen in any
/// Wordpad++ window. They may not if that can't be read.
fn network_chosen() -> bool {
    read(NETWORK).is_some_and(|v| v["network"] == true)
}
/// The STUN server that was set in any Wordpad++ window, if there is one.
fn stun_chosen() -> Option<String> {
    if STUN_OFF.load(Relaxed) {
        return None;
    }
    read(NETWORK)?["stun"].as_str().and_then(|s| internet::server(s).ok()).filter(|s| !s.is_empty())
}
/// It was taken out, but that couldn't be saved. Then it is out until this
/// Wordpad++ closes.
static STUN_OFF: AtomicBool = AtomicBool::new(false);
/// Shows the choices, and the code as it is with those.
fn show_network() {
    let (on, stun) = (network_chosen(), stun_chosen().unwrap_or_default());
    with(|s| (s.shown.network, s.shown.stun) = (on, stun));
    if let Some((code, way, short)) = with(|s| s.pending.clone().map(|c| (c, s.way, s.short.clone()))) {
        let (reach, text, why) = show_now(&code, way, short);
        with(|s| if s.pending.as_ref() == Some(&code) {
            // Only in the place of what was said about this before.
            if text.is_some() && (s.shown.said == WAITING || s.shown.said.starts_with(FOR_NOW)) {
                let there = if way == Reach::Internet { "over the internet" } else { "on your network" };
                let near = if reach == Reach::Here { "on this computer" } else { "on the same network" };
                (s.shown.said, s.shown.problem) = if reach == way {
                    (WAITING.into(), false)
                } else {
                    (format!("{FOR_NOW} {near}. {why} The same code works {there} when that is back."), true)
                };
            }
            s.shown.reach = reach;
            s.shown.code = Some((text.unwrap_or_default(), code.expires));
        });
    }
}
/// Shows a code from now on, or none any more. `short` says why the way for
/// it doesn't work, if that is so.
fn put_up(code: Option<(Code, Reach)>, short: Option<String>) {
    with(|s| {
        s.way = code.as_ref().map_or(s.way, |c| c.1);
        s.shown.reach = s.way;
        s.pending = code.map(|c| c.0);
        s.short = short;
        s.shown.code = None;
    });
    show_network();
}
/// Sets one of the choices, and leaves the others.
fn choose(what: &str, value: Value) -> Result<()> {
    let mut all = read(NETWORK).filter(Value::is_object).unwrap_or_else(|| json!({}));
    all[what] = value;
    keep(NETWORK, &all)
}
/// Sets the STUN server, or none.
fn set_stun(server: &str) -> Result<()> {
    let saved = choose("stun", json!(server));
    STUN_OFF.store(saved.is_err() && server.is_empty(), Relaxed);
    show_network();
    saved
}
/// The field for the STUN server was left. An empty one ends what goes over
/// the internet; any other is used when the user chooses that.
pub fn stun(text: &str) {
    if !text.trim().is_empty() || with(|s| s.shown.stun.is_empty()) {
        return;
    }
    match set_stun("") {
        Ok(()) => say("No browser connects over the internet now.", false),
        Err(e) => say(format!("That couldn't be saved ({e}). Nothing connects over the internet until this Wordpad++ closes. Take the STUN server out again."), true),
    }
}
/// Sets up what a code needs to work, and tries it. An error if it doesn't.
fn set_up(_st: &Syncthing, reach: Reach, stun: Option<&str>, code: &Code) -> Result<()> {
    browsers::serve();
    match reach {
        Reach::Here => way_in(&[std::net::Ipv4Addr::LOCALHOST.into()], code),
        Reach::Network => {
            if !network_chosen() {
                // Only the user lets others in, not a code from before.
                stun.ok_or("Other computers are kept out now.")?;
                choose("network", json!(true)).map_err(|e| format!("Other computers can't be let in, since that couldn't be saved ({e})."))?;
            }
            if stun.is_some() {
                browsers::hold_back(false);
            }
            show_network();
            internet::serve();
            let all = network::addresses();
            if all.is_empty() {
                return Err("This computer isn't on a network now. Connect it to one, and choose this again.".into());
            }
            say("Checking that this computer can be reached…", false);
            way_in(&all, code)?;
            network::places(true);
            Ok(())
        }
        Reach::Internet => {
            let server = match stun {
                Some(text) => internet::server(text)?,
                None => stun_chosen().unwrap_or_default(),
            };
            if server.is_empty() { return Err("STUN is not configured.".into()); }
            if stun_chosen().as_deref() != Some(&server) {
                set_stun(&server).map_err(|e| format!("The STUN server couldn't be saved ({e})."))?;
            }
            internet::serve();
            say("Asking the STUN server…", false);
            for _ in 0..60 {
                if internet::known().is_some() {
                    return Ok(());
                }
                if let Some(why) = internet::trouble() {
                    return Err(why);
                }
                thread::sleep(Duration::from_millis(250));
            }
            Err(format!("UDP port {} isn't free, so browsers can't connect over the internet. Close the program that uses it.", browsers::PORT))
        }
    }
}
/// Goes in at each of these addresses as a browser would, until all work or
/// some do after a while. Another Wordpad++ can have the port, which follows
/// in a moment.
fn way_in(all: &[std::net::IpAddr], code: &Code) -> Result<()> {
    let mut fault = browsers::Fault::Silent;
    let mut left = all.to_vec();
    for turn in 0..24 {
        left.retain(|at| browsers::check(*at, &code.secret).inspect_err(|f| fault = *f).is_err());
        if left.is_empty() || turn > 9 && left.len() < all.len() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(300));
    }
    Err(match fault {
        browsers::Fault::Silent => format!("Wordpad++ can't take connections on port {} of this computer. A firewall or another program may keep it. No code was made.", browsers::PORT),
        browsers::Fault::Other => format!("Another program uses port {}, which Wordpad++ needs for this. Close it and choose this again.", browsers::PORT),
        browsers::Fault::Shut => "Syncthing doesn't take the connection. Check in its settings that it listens for connections, and choose this again.".into(),
    })
}
/// Lets only browsers on this computer connect again, and cuts the others off.
/// The window shows what is saved, and this says so if that isn't as chosen.
pub fn keep_out() {
    static TURN: AtomicUsize = AtomicUsize::new(0);
    let turn = TURN.fetch_add(1, Relaxed) + 1;
    // Without the file they are kept out too.
    let saved = choose("network", json!(false)).or_else(|e| forget(NETWORK).map_err(|_| e));
    browsers::hold_back(saved.is_err());
    show_network();
    if let Err(e) = saved {
        return say(format!("That couldn't be saved ({e}). Other computers are kept out until this Wordpad++ closes. Other open windows and the next start still let them in: choose it again."), true);
    }
    // A code for the network leads nowhere without it.
    if with(|s| s.pending.is_some() && s.way == Reach::Network) {
        cancel_invite();
    }
    // Another Wordpad++ can have the port. It follows in a moment.
    thread::spawn(move || {
        for _ in 0..40 {
            if TURN.load(Relaxed) != turn || network_chosen() || browsers::reached() != Some(true) {
                return;
            }
            thread::sleep(Duration::from_millis(250));
        }
        say(format!("Other computers can still reach port {} on this one. Close the other Wordpad++ windows, or the program that uses it.", browsers::PORT), true);
    });
}
/// Goes on with a code that was shown before Wordpad++ was closed.
pub fn resume() {
    show_network();
    if ditto().is_some() {
        browsers::serve();
        internet::serve();
    }
    mend_soon();
    match kept_code() {
        Ok(Some(Invite { code, reach: Some(reach), .. })) => {
            put_up(Some((code, reach)), None);
            attend();
            try_again();
        }
        // An expired one is of no more use, nor one that was never shown.
        Ok(Some(_)) => {
            let _ = forget(INVITE);
        }
        Ok(None) if kept(INVITE).is_some_and(|p| p.exists()) => {
            let _ = forget(INVITE);
        }
        _ => {}
    }
}
/// Tries what the code that is shown needs, since that can have changed. If
/// the way for it is away, the next one is set up beside it, and `show_now`
/// goes back by itself. Others on the network are only let in if they were.
fn try_again() {
    let Some((code, way)) = with(|s| s.pending.clone().map(|c| (c, s.way))) else { return };
    thread::spawn(move || {
        let Ok(st) = Syncthing::find() else { return };
        let done = set_up(&st, way, None, &code);
        let short = done.as_ref().err().cloned();
        let done = done.or_else(|why| {
            let next = [Reach::Network, Reach::Here].into_iter().filter(|r| *r != way && way != Reach::Here);
            next.map(|r| set_up(&st, r, None, &code)).find(Result::is_ok).unwrap_or(Err(why))
        });
        let same = with(|s| {
            let same = s.pending.as_ref() == Some(&code);
            if same {
                s.short = short;
            }
            same
        });
        if same {
            match done {
                Ok(()) => say(WAITING, false),
                Err(e) => say(format!("{NOT_NOW} {e}"), true),
            }
            show_network();
        }
    });
}
/// The Sync window opens or closes. While it is open it shows devices that
/// want to connect.
pub fn watch(open: bool) {
    with(|s| {
        s.watched = open;
        s.shown.caller = None;
        s.shown.question = None;
        if !s.shown.joining {
            (s.shown.said, s.shown.problem) = (String::new(), false);
        }
    });
    if open {
        attend();
        try_again();
    }
}
/// Syncs Ditto, or stops syncing it. The files stay where they are.
pub fn turn(on: bool) {
    with(|s| (s.status, s.turning) = (Some(if on { Status::On } else { Status::Off }), true));
    thread::spawn(move || {
        let done = Syncthing::find().map_err(|e| e.to_string()).and_then(|st| pair::turn(&st, on));
        let status = look();
        with(|s| {
            (s.status, s.turning) = (Some(status), false);
            s.news = Some(match done {
                Ok(()) if on => "Sync is on.".into(),
                Ok(()) => "Sync is off. Your files stay where they are.".into(),
                Err(e) => format!("Sync couldn't be changed: {e}"),
            });
        });
    });
}

/// Starts an installed Syncthing. `ready` tells when Sync can be set up.
pub fn start() {
    if with(|s| std::mem::replace(&mut s.starting, true)) {
        return;
    }
    with(|s| s.news = Some("Starting Syncthing…".into()));
    thread::spawn(|| {
        let done = syncthing::start();
        let status = look();
        with(|s| {
            s.starting = false;
            s.ready = done.is_ok() && status == Status::New;
            s.status = Some(status);
            s.news = match done {
                Err(e) => Some(format!("Syncthing couldn't be started: {e}")),
                Ok(()) => (!s.ready).then(|| "Syncthing is running.".into()),
            };
        });
    });
}
/// Whether the Sync window should open now, once.
pub fn ready() -> bool {
    with(|s| std::mem::take(&mut s.ready))
}

// ----- The folder

/// Puts a question to the user in the Sync window and waits for the answer.
fn ask(question: String) -> Result<()> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    with(|s| (s.shown.question, s.answer) = (Some(question), None));
    loop {
        if let Some(yes) = with(|s| if s.watched { s.answer.take() } else { Some(false) }) {
            with(|s| s.shown.question = None);
            return if yes { Ok(()) } else { Err("Nothing was changed. You can choose another folder above.".into()) };
        }
        thread::sleep(Duration::from_millis(50));
    }
}
pub fn answer(yes: bool) {
    with(|s| (s.shown.question, s.answer) = (None, Some(yes)));
}
/// Finds the Ditto folder or makes it, once the user agreed to share what is
/// there already. Returns what that covers.
fn prepare(st: &Syncthing, folder: &Path) -> Result<Value> {
    let agreed = read(AGREED).unwrap_or_default();
    let mut asked = None;
    // It can have changed while the question was there.
    while let Some(question) = pair::question(st, folder, &agreed)?.filter(|q| asked.as_ref() != Some(q)) {
        ask(question.text.clone()).map_err(|e| if question.resumes { "Nothing was changed: it stays paused.".into() } else { e })?;
        asked = Some(question);
    }
    pair::ensure_folder(st, folder, asked.as_ref().is_some_and(|q| q.resumes))?;
    let at = pair::state(st)?.ok_or("Syncthing didn't keep the folder")?.0;
    // Without it, the question comes again.
    let now = pair::agreed_terms(st, folder, &agreed, asked.as_ref())?;
    if now != agreed {
        let _ = keep(AGREED, &now);
    }
    with(|s| s.shown.folder = Some(at));
    Ok(now)
}
/// The user let this device have Ditto: no need to ask about that again.
fn agree_to(id: &str) {
    let Some(mut agreed) = read(AGREED) else { return };
    let Some(devices) = agreed["devices"].as_array_mut() else { return };
    if !devices.iter().any(|d| d == id) {
        devices.push(json!(id));
        let _ = keep(AGREED, &agreed);
    }
}

// ----- The computer that shows a code

/// The first way that works, and why the ones before it didn't.
fn automatic(stun: &str, mut attempt: impl FnMut(Reach) -> Result<()>) -> Result<(Reach, String)> {
    let mut failures = Vec::new();
    for route in [Reach::Internet, Reach::Network, Reach::Here] {
        if route == Reach::Internet && stun.trim().is_empty() { continue; }
        match attempt(route) {
            Ok(()) => return Ok((route, failures.join(" "))),
            Err(e) => failures.push(e),
        }
    }
    Err(failures.join(" "))
}

/// Makes a code for another device, and waits for that. The code only shows
/// when everything for it is set up and was found to work.
pub fn invite(stun: String, folder: PathBuf) {
    static ONE: AtomicBool = AtomicBool::new(false);
    if ONE.swap(true, Relaxed) {
        return;
    }
    say("One moment…", false);
    thread::spawn(move || {
        let make = || -> Result<()> {
            let stun = internet::server(&stun)?;
            if stun.is_empty() && stun_chosen().is_some() { set_stun("")?; }
            let st = Syncthing::find().map_err(|e| e.to_string())?;
            mend_first(&st)?;
            let terms = prepare(&st, &folder)?;
            let me = pair::my_id(&st)?;
            let code = {
                let _turn = code_turn()?;
                if kept_code()?.is_some_and(|i| i.by.is_some() || i.reach.is_none()) {
                    return Err("Another invitation is being prepared or accepted. Try again in a moment.".into());
                }
                let code = Code::new(me, now())?;
                Invite { code: code.clone(), by: None, reach: None, terms: terms.clone() }.keep()?;
                put_up(None, None);
                code
            };
            let was_on = network_chosen();
            let attempt = |route| {
                let result = set_up(&st, route, Some(&stun), &code);
                if route == Reach::Network && result.is_err() && !was_on {
                    if choose("network", json!(false)).is_err() { browsers::hold_back(true); }
                    show_network();
                }
                result
            };
            let done = automatic(&stun, attempt);
            // One for the internet has the network beside it: for a device that
            // is on the same one, and for when the STUN server is away.
            if matches!(done, Ok((Reach::Internet, _))) {
                let _ = attempt(Reach::Network);
            }
            let _turn = code_turn()?;
            let still = kept_code()?.is_some_and(|i| i.code == code && i.by.is_none());
            if let Err(e) = done {
                if still {
                    let _ = forget(INVITE);
                }
                return Err(e);
            }
            let (reach, why) = done?;
            if !still {
                return Err("The code was used or taken back meanwhile. Choose again for a new one.".into());
            }
            // With a STUN server it is one for the internet, also if that can't
            // be used just now.
            let way = if stun.is_empty() { reach } else { Reach::Internet };
            Invite { code: code.clone(), by: None, reach: Some(way), terms }.keep()?;
            put_up(Some((code, way)), (reach != way).then_some(why));
            Ok(())
        };
        match make() {
            Ok(()) => {
                say(WAITING, false);
                show_network();
                attend();
            }
            Err(e) => say(e, true),
        }
        ONE.store(false, Relaxed);
    });
}
/// Takes the code back: it stops working, or this says that it still does.
pub fn cancel_invite() {
    let take_back = || {
        let _turn = code_turn()?;
        // One that can't be read can still be removed.
        let gone = matches!(kept_code(), Ok(None));
        forget(INVITE).map(|_| gone)
    };
    match take_back() {
        Ok(gone) => {
            put_up(None, None);
            say(if gone { GONE } else { "The code no longer works." }, false);
        }
        Err(e) => say(format!("The code couldn't be taken back and still works: {e}. Try again."), true),
    }
}
const FOR_NOW: &str = "For now this code only works";
const NOT_NOW: &str = "The code can't be used now, but stays good.";
const GONE: &str = "The code was used, taken back or expired already.";
/// Connects the computer that proved it has the code. The code is made to
/// work for that one alone first, and removed after, so that it never lets in
/// a second one, whatever goes wrong in between. False if the code is gone:
/// also when the folder isn't what the user said yes to any more.
fn redeem(st: &Syncthing, code: &Code, id: &str, name: &str) -> Result<bool> {
    let _turn = code_turn()?;
    let me = pair::my_id(st)?;
    match kept_code()?.filter(|i| i.code == *code && code.id == me) {
        Some(mut invite) if invite.by.as_deref().is_none_or(|by| by == id) => {
            let (agreed, again) = (invite.agreed(), invite.by.is_some());
            if !again {
                invite.by = Some(id.into());
                invite.keep()?;
            }
            if pair::allow_if(st, id, name, &agreed, again)? {
                agree_to(id);
                let _ = forget(INVITE);
                return Ok(true);
            }
        }
        _ => return Ok(false),
    }
    // What is left of it if this fails is for a folder that isn't there.
    let _ = forget(INVITE);
    put_up(None, None);
    with(|s| if !s.watched { s.news = Some(format!("Sync: {STALE}")) });
    say(STALE, true);
    Ok(false)
}
const STALE: &str = "The synced folder was paused or changed in Syncthing after the code was made, so the code was taken back and nobody was connected. Make a new code to look at the folder again.";
/// Lets in a device that has no code, such as a phone.
pub fn allow(id: String, name: String, folder: PathBuf) {
    with(|s| s.shown.caller = None);
    say("One moment…", false);
    thread::spawn(move || {
        let done = Syncthing::find().map_err(|e| e.to_string()).and_then(|st| {
            mend_first(&st)?;
            let terms = prepare(&st, &folder)?;
            if !pair::allow_if(&st, &id, &name, &terms, false)? {
                return Err(pair::CHANGED.into());
            }
            agree_to(&id);
            Ok(())
        });
        match done {
            Ok(()) => {
                let status = look();
                with(|s| s.status = Some(status));
                say(format!("“{name}” is allowed. Now accept the folder on it."), false);
            }
            Err(e) => say(e, true),
        }
    });
}
/// Watches who wants to connect, for as long as there is a code or the window
/// is open.
fn attend() {
    if with(|s| std::mem::replace(&mut s.attending, true)) {
        return;
    }
    thread::spawn(|| {
        let mut st = None;
        let mut unread = false;
        for turn in 0u32.. {
            // Under the same lock, so that a new code isn't missed.
            let Some((watched, pending)) = with(|s| {
                s.attending = s.watched || s.pending.is_some();
                s.attending.then(|| (s.watched, s.pending.clone()))
            }) else {
                return;
            };
            // Another window can have changed it.
            show_network();
            let mut code = None;
            if let Some(pending) = pending {
                match kept_code() {
                    Ok(invite) => {
                        code = invite.map(|i| i.code).filter(|c| *c == pending);
                        if code.is_none() {
                            // Another window can have used it or taken it back.
                            put_up(None, None);
                            say(if now() >= pending.expires { "The code expired. Nobody was connected with it." } else { "The code was used or taken back in another Wordpad++ window." }, false);
                        } else if std::mem::take(&mut unread) {
                            say(WAITING, false);
                        }
                    }
                    // Nobody gets in with one that can't be checked.
                    Err(e) => {
                        unread = true;
                        say(format!("The code can't be checked now, so it lets nobody in: {e}."), true);
                    }
                }
            }
            if st.is_none() {
                st = Syncthing::find().ok();
            }
            if let Some(found) = &st {
                with(|s| s.shown.id = found.my_id.clone());
                if watched && turn % 3 == 0 {
                    let peers = pair::peers(found).unwrap_or_default();
                    with(|s| s.shown.peers = peers);
                }
                match greet(found, code.as_ref()) {
                    Ok(()) => {}
                    // It may be starting again.
                    Err(_) => st = None,
                }
            }
            thread::sleep(Duration::from_millis(1500));
        }
    });
}
fn greet(st: &Syncthing, code: Option<&Code>) -> Result<()> {
    let before = pair::others(st)?;
    let mut caller = None;
    let mut callers = pair::answer(st, code)?;
    // One that was let in right before Wordpad++ stopped, or whose answer got
    // lost, doesn't ask any more: what is left is to look and to say so.
    if let Some((code, id, agreed)) = code.and_then(|c| kept_code().ok()?.filter(|i| i.code == *c).and_then(|i| Some((c, i.by.clone()?, i.agreed())))) {
        if !callers.iter().any(|c| matches!(c, pair::Caller::Proven { id: other, .. } if *other == id)) && code.id == pair::my_id(st)? && pair::enrolled(st, &agreed, &id)? {
            callers.insert(0, pair::Caller::Proven { name: pair::name_of(st, &id).unwrap_or_default(), id });
        }
    }
    for c in callers {
        match c {
            Caller::Proven { id, name } => {
                let Some(code) = code else { continue };
                match redeem(st, code, &id, &name) {
                    Ok(true) => {
                        put_up(None, None);
                        connected(st, &name, &before);
                    }
                    Ok(false) => {}
                    Err(e) => say(format!("The other computer couldn't be connected: {e}. Wordpad++ tries again."), true),
                }
            }
            Caller::Unproven { id, name } if caller.is_none() => caller = Some((id, name)),
            Caller::Unproven { .. } => {}
        }
    }
    with(|s| s.shown.caller = caller);
    Ok(())
}
/// Says that a computer was connected, after a look at the other folders.
fn connected(st: &Syncthing, name: &str, before: &pair::Others) {
    let status = look();
    let changed = pair::others(st).map(|after| pair::disturbed(before, &after));
    let mut text = if name.is_empty() { "Connected. Your files now sync.".to_owned() } else { format!("Connected to “{name}”. Your files now sync.") };
    let fine = matches!(&changed, Ok(names) if names.is_empty());
    match changed {
        Ok(names) if !fine => text += &format!(" Other folders changed meanwhile. Please check in Syncthing who has them: {}.", names.join(", ")),
        Err(e) => text += &format!(" Whether your other Syncthing folders are as they were couldn't be checked ({e})."),
        _ => {}
    }
    with(|s| {
        s.status = Some(status);
        if !s.watched {
            s.news = Some(text.clone());
        }
    });
    say(text, !fine);
}

// ----- The computer that uses a code

/// Connects to the computer that showed `text`.
pub fn join(text: String, folder: PathBuf) {
    if with(|s| {
        s.stop_joining = false;
        std::mem::replace(&mut s.shown.joining, true)
    }) {
        return;
    }
    say("One moment…", false);
    thread::spawn(move || {
        let done = connect(&text, &folder);
        with(|s| s.shown.joining = false);
        if let Err(e) = done {
            with(|s| {
                if !s.watched && !s.stop_joining {
                    s.news = Some(format!("Sync: {e}"));
                }
            });
            say(e, true);
        }
    });
}
pub fn stop_joining() {
    with(|s| s.stop_joining = true);
}
/// Before Wordpad++ closes: a computer that is being connected gets its name
/// back.
pub fn leave() {
    stop_joining();
    for _ in 0..30 {
        if !with(|s| s.shown.joining) {
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
}
/// Removes the note of a join that is finished: with it, no other can start.
fn forget_join() -> Result<()> {
    for _ in 0..20 {
        if forget(JOINING).is_ok() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(100));
    }
    mend_soon();
    Err(format!("Wordpad++ can't remove its note about this try yet, and connects no other device until it can. It is the file {}.", kept(JOINING).unwrap_or_default().display()))
}
struct Forget(&'static str);
impl Drop for Forget {
    fn drop(&mut self) {
        let _ = forget(self.0);
    }
}
fn page_code() -> Option<Code> {
    Code::read(read(PAGE)?["code"].as_str()?).ok()
}
fn connect(text: &str, folder: &Path) -> Result<()> {
    if internet::is_reply(text) {
        internet::reply(text)?;
        internet::serve();
        say("The browser is being let in. It connects by itself in a moment. Keep both open.", false);
        return Ok(());
    }
    let code = if text.trim().starts_with(|c: char| !c.is_ascii()) {
        tiles::resolve(text)?
    } else { Code::read(text)? };
    let of_page = Code::is_of_page(text);
    if text.split('@').nth(1).is_some_and(|at| at.trim().split('*').next() == Some(HERE)) {
        return Err("Use this code in a browser on the computer that made it.".into());
    }
    if code.expired(now()) {
        return Err("This code has expired. Get a new one. If it is new, check that the clocks of both computers are right.".into());
    }
    let st = Syncthing::find().map_err(|e| e.to_string())?;
    let _turn = my_turn()?;
    // The note that a join keeps is needed until that one is undone.
    if let Err(e) = mend_held(&st) {
        mend_soon();
        return Err(e);
    }
    if code.id == pair::my_id(&st)? {
        return Err("This code is from this computer. Use it on the other one.".into());
    }
    let before = pair::others(&st)?;
    let terms = prepare(&st, folder)?;
    let other = code::show_id(&code.id);
    let name = |st: &Syncthing| pair::name_of(st, &other).unwrap_or_default();
    if pair::joined(&st, &other)? {
        connected(&st, &name(&st), &before);
        return Ok(());
    }
    let joining = pair::join(&st, &code, &terms, |j| keep(JOINING, &j.to_json())).inspect_err(|_| mend_soon())?;
    if of_page {
        browsers::serve();
        let _ = keep(PAGE, &json!({ "code": code.show() }));
    }
    let _gone = Forget(PAGE);
    say(if of_page { "Waiting for the browser. It has to be on this computer, with its page open." } else { "Waiting for the other computer. Keep Wordpad++ open on both." }, false);
    loop {
        // The proof stays until then.
        let done = pair::joined(&st, &joining.other).is_ok_and(|j| j);
        if done && pair::restore_name(&st, &joining).is_ok() && pair::restore_label(&st, &joining).is_ok() {
            agree_to(&joining.other);
            let forgotten = forget_join();
            connected(&st, &name(&st), &before);
            return forgotten;
        }
        let stopped = with(|s| s.stop_joining);
        if stopped || code.expired(now()) {
            let why = if stopped { "Stopped." } else { "The code expired before the other one answered." };
            // What is kept is for the next time if Syncthing can't be reached.
            return match pair::give_up(&st, &joining) {
                Ok(true) => {
                    agree_to(&joining.other);
                    let forgotten = forget_join();
                    connected(&st, &name(&st), &before);
                    forgotten
                }
                Ok(false) if pair::undone(&st, &joining).is_ok_and(|u| u) => {
                    forget_join()?;
                    Err(format!("{why} Nothing was connected."))
                }
                failed => {
                    mend_soon();
                    let e = failed.err().unwrap_or_else(|| "Syncthing didn't keep it".into());
                    Err(format!("{why} What was changed in Syncthing for it can't be put back now ({e}). Wordpad++ does that as soon as it can."))
                }
            };
        }
        thread::sleep(Duration::from_millis(1000));
    }
}

/// This computer's ID or a code as a QR code: the
/// squares, row by row, and how many there are in a row.
pub fn picture(text: &str) -> Option<(Vec<bool>, i32)> {
    // It takes a higher level by itself where that needs no more squares.
    let qr = qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Low).ok()?;
    let n = qr.size();
    Some(((0..n * n).map(|i| qr.get_module(i % n, i / n)).collect(), n))
}
/// How long a code still works.
pub fn time_left(until: u64) -> String {
    let left = until.saturating_sub(now()).div_ceil(60);
    match (left / 60, left % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

#[cfg(test)]
pub fn check_knocks() {
    browsers::check_knocks();
}
#[cfg(test)]
pub fn check_allowing() {
    pair::check_allowing();
}
