//! The Ditto folder and trusting the other computer, on both sides.
use super::code::{plain_name, read_id, show_id, Code, Id};
use super::syncthing::Syncthing;
use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf};

/// The same on every computer, with this capital D.
pub const FOLDER: &str = "Ditto";

type Result<T> = std::result::Result<T, String>;

pub fn home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).filter(|p| p.is_absolute())
}

fn list(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

pub(super) fn expand(path: &str) -> PathBuf {
    match path.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) =>
            home().map_or_else(|| path.into(), |h| h.join(rest.trim_start_matches(['/', '\\']))),
        _ => path.into(),
    }
}

/// A path to compare: links followed as far as it exists.
fn real(path: &Path) -> PathBuf {
    let mut missing = Vec::new();
    let mut at = path;
    loop {
        if let Ok(p) = at.canonicalize() {
            return missing.iter().rev().fold(p, |p, m| p.join(m));
        }
        match (at.components().next_back(), at.parent()) {
            (Some(Component::Normal(name)), Some(up)) => { missing.push(name); at = up }
            _ => return path.into(),
        }
    }
}

/// Text from elsewhere, fit to show: nothing that hides or turns around what
/// is beside it, and not without end.
pub fn clean(text: &str, most: usize) -> String {
    let odd = |c: char| c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}');
    text.trim().chars().filter(|c| !odd(*c)).take(most).collect()
}
fn title(folder: &Value) -> String {
    clean(folder["label"].as_str().filter(|l| !l.is_empty()).or(folder["id"].as_str()).unwrap_or(""), 60)
}

/// Why Ditto can't be at `path`.
fn unfit(folders: &Value, path: &Path) -> Result<()> {
    if !path.is_absolute() {
        return Err("The folder needs a full path.".into());
    }
    let place = real(path);
    let overlaps = |other: &Path| {
        let other = real(other);
        place.starts_with(&other) || other.starts_with(&place)
    };
    let shown = path.display();
    for f in list(folders) {
        if overlaps(&expand(f["path"].as_str().unwrap_or(""))) {
            return Err(format!("{shown} overlaps the folder “{}” that Syncthing already syncs. Choose another place.", title(f)));
        }
    }
    // Two sync programs on one folder get in each other's way.
    for cloud in ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"] {
        if std::env::var_os(cloud).is_some_and(|c| !c.is_empty() && overlaps(Path::new(&c))) {
            return Err(format!("{shown} overlaps OneDrive, which syncs already. Choose another place."));
        }
    }
    // These hold keys, and files that belong to this computer alone.
    let own = crate::size_file().and_then(|p| p.parent().map(Path::to_path_buf));
    if own.into_iter().chain(super::syncthing::config_dirs().into_iter().filter(|d| d.is_dir())).any(|d| overlaps(&d)) {
        return Err(format!("{shown} holds settings of Wordpad++ or Syncthing, or is in them. Choose another place."));
    }
    Ok(())
}

/// Syncthing's own files, which it never syncs: these three where the folder
/// begins, and what it is still receiving anywhere.
fn housekeeping(name: &str, top: bool) -> bool {
    top && matches!(name, ".stfolder" | ".stversions" | ".stignore")
        || name.ends_with(".tmp") && (name.starts_with(".syncthing.") || name.starts_with("~syncthing~"))
}
/// How many files a folder has, as far as `MANY`.
const MANY: usize = 10_000;
fn files(path: &Path) -> std::io::Result<usize> {
    let (mut found, mut dirs) = (0, vec![path.to_path_buf()]);
    while let Some(dir) = dirs.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            entries => entries?,
        };
        for e in entries {
            let e = e?;
            if housekeeping(&e.file_name().to_string_lossy(), dir == path) {
                continue;
            }
            if e.file_type()?.is_dir() {
                dirs.push(e.path());
            } else {
                found += 1;
                if found == MANY {
                    return Ok(found);
                }
            }
        }
    }
    Ok(found)
}

/// What the user says yes to: where Ditto is, who has it, which way it syncs,
/// and whether files that others replace are kept.
fn terms(st: &Syncthing, f: &Value) -> Value {
    json!({
        "folder": expand(f["path"].as_str().unwrap_or("")).to_string_lossy(),
        "devices": list(&f["devices"]).filter_map(|d| d["deviceID"].as_str()).filter(|d| *d != st.my_id).collect::<Vec<_>>(),
        "type": f["type"].as_str().unwrap_or("sendreceive"),
        "kept": !f["versioning"]["type"].as_str().unwrap_or("").is_empty(),
    })
}
pub fn terms_now(st: &Syncthing) -> Result<Value> {
    Ok(terms(st, &ditto(st)?))
}
/// Whether `agreed` still covers how things are: fewer devices are fine.
fn covers(agreed: &Value, now: &Value) -> bool {
    agreed["devices"].is_array()
        && agreed["folder"] == now["folder"]
        && agreed["type"] == now["type"]
        && (now["kept"] == true || agreed["kept"] == false)
        && list(&now["devices"]).all(|d| list(&agreed["devices"]).any(|a| a == d))
}
/// Whether Ditto syncs, and is still as the user said yes to in `agreed` when
/// the device `id` has it too.
fn still(st: &Syncthing, agreed: &Value, id: &str) -> Result<bool> {
    Ok(standing(st, agreed, id)?.0)
}
/// The same, and whether the device has it. Both as of one moment: two looks
/// could each see a half of it that was never there together.
fn standing(st: &Syncthing, agreed: &Value, id: &str) -> Result<(bool, bool)> {
    let folder = ditto(st)?;
    let mut now = terms(st, &folder);
    if let Some(devices) = now["devices"].as_array_mut() {
        devices.retain(|d| d != id);
    }
    Ok((folder["paused"] != true && covers(agreed, &now), with(&folder, id)))
}
/// Whether the device `id` has Ditto now, as `agreed` says.
pub fn enrolled(st: &Syncthing, agreed: &Value, id: &str) -> Result<bool> {
    Ok(standing(st, agreed, id)? == (true, true))
}
/// Something to ask, and whether yes means that a paused Ditto syncs again.
#[derive(Clone, PartialEq, Debug)]
pub struct Question {
    pub text: String,
    pub resumes: bool,
    /// The terms it is about. Null for a folder that Syncthing doesn't have.
    terms: Value,
}
/// The terms of the Ditto that `prepare` just had made or asked about. An
/// error if they are others than what the user knows.
pub fn agreed_terms(st: &Syncthing, path: &Path, agreed: &Value, asked: Option<&Question>) -> Result<Value> {
    let now = terms_now(st)?;
    let known = asked.map(|q| &q.terms).filter(|t| t.is_object()).unwrap_or(agreed);
    let made = asked.is_none_or(|q| q.terms.is_null()) && now["folder"].as_str().is_some_and(|f| Path::new(f) == path) && list(&now["devices"]).next().is_none();
    if made || covers(known, &now) { Ok(now) } else { Err(CHANGED.into()) }
}
pub const CHANGED: &str = "The folder was changed in Syncthing just now, so nothing was shared. Try again.";

/// What to ask before Ditto is shared, if it is a folder with files or one
/// that Syncthing has already. `agreed` is what the user said yes to before.
pub fn question(st: &Syncthing, path: &Path, agreed: &Value) -> Result<Option<Question>> {
    let folders = st.get("/rest/config/folders")?;
    let there = list(&folders).find(|f| f["id"] == FOLDER);
    let at = there.map_or(path.to_path_buf(), |f| expand(f["path"].as_str().unwrap_or("")));
    let resumes = there.is_some_and(|f| f["paused"] == true);
    let known = there.is_some_and(|f| covers(agreed, &terms(st, f)));
    if known && !resumes {
        return Ok(None);
    }
    if there.is_none() {
        unfit(&folders, path)?;
    }
    let shown = at.display();
    let count = match files(&at).map_err(|e| format!("The files in {shown} can't be listed: {e}"))? {
        0 => "no files".into(),
        1 => "1 file".into(),
        MANY => format!("{MANY} files or more"),
        n => format!("{n} files"),
    };
    let Some(f) = there else {
        return Ok((count != "no files").then(|| Question {
            text: format!("{shown} already has {count}. Every device you connect gets all of them, and can change and delete them. Use this folder?"),
            resumes,
            terms: Value::Null,
        }));
    };
    let terms = terms(st, f);
    let names: Vec<String> = list(&f["devices"]).filter_map(|d| d["deviceID"].as_str()).filter(|d| *d != st.my_id)
        .map(|d| name_of(st, d).filter(|n| !n.is_empty()).unwrap_or_else(|| d.get(..7).unwrap_or(d).into())).collect();
    if known {
        let with = if names.is_empty() { "the device you connect".into() } else { format!("{} and the device you connect", names.join(", ")) };
        return Ok(Some(Question { text: format!("{shown} is paused in Syncthing, so nothing in it syncs now.\n\nConnecting a device makes it sync again, with {with}. Go on?"), resumes, terms }));
    }
    let mut text = format!("Syncthing already has the folder that Wordpad++ syncs: {shown}, with {count}.\n\n");
    text += &if names.is_empty() { "It isn't shared yet.".into() } else { format!("It is shared with {}.", names.join(", ")) };
    text += match f["type"].as_str() {
        Some("sendonly") => " It only sends: changes from other devices don't reach this computer.",
        Some("receiveonly") => " It only receives: changes made here don't reach other devices.",
        _ => "",
    };
    if resumes {
        text += " It is paused, and will sync again.";
    }
    if f["versioning"]["type"].as_str().unwrap_or("").is_empty() {
        text += " Files that other devices replace or delete aren't kept.";
    }
    Ok(Some(Question { text: text + "\n\nEvery device you connect gets all of its files. Use this folder?", resumes, terms }))
}

/// The files Wordpad++ writes before it puts them in place.
const PASSING: [&str; 3] = ["(?d).tmp??????", "(?d).tmp??????.old", "(?d).tmp??????.new"];
/// Has Syncthing leave them out, after any rules that are there.
fn leave_out(st: &Syncthing) -> Result<()> {
    let place = format!("/rest/db/ignores?folder={FOLDER}");
    let rules = || -> Result<Vec<Value>> {
        let there = st.get(&place)?;
        match there["error"].as_str() {
            Some(why) if !why.is_empty() => Err(clean(why, 200)),
            _ => Ok(there["ignore"].as_array().cloned().unwrap_or_default()),
        }
    };
    let set = || -> Result<()> {
        let mut now = rules()?;
        let missing: Vec<_> = PASSING.iter().filter(|p| !now.iter().any(|r| r == *p)).map(|p| json!(p)).collect();
        if missing.is_empty() {
            return Ok(());
        }
        now.extend(missing);
        st.post(&place, &json!({ "ignore": now }))?;
        if rules()? == now { Ok(()) } else { Err("Syncthing didn't keep them".into()) }
    };
    // A folder that was only just added can take a moment.
    let mut done = set();
    for _ in 0..4 {
        if done.is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
        done = set();
    }
    done.map_err(|e| format!("Syncthing doesn't leave out the files Wordpad++ writes while saving, so nothing was shared: {e}. Try again."))
}

/// Finds the Ditto folder, or makes it at `path`, ready to be shared.
/// Returns where it is. Makes a paused one sync again only if the user was
/// asked about that (`resume`).
pub fn ensure_folder(st: &Syncthing, path: &Path, resume: bool) -> Result<PathBuf> {
    let folders = st.get("/rest/config/folders")?;
    if let Some(f) = list(&folders).find(|f| f["id"] == FOLDER) {
        if f["type"] == "receiveencrypted" {
            return Err("The synced folder on this computer only holds encrypted files for others.".into());
        }
        if f["paused"] == true && !resume {
            return Err("The folder was paused in Syncthing just now, so nothing was shared. Try again.".into());
        }
        leave_out(st)?;
        if f["paused"] == true {
            turn(st, true)?;
        }
        return Ok(expand(f["path"].as_str().unwrap_or("")));
    }
    unfit(&folders, path)?;
    std::fs::create_dir_all(path).map_err(|e| format!("{} can't be created: {e}", path.display()))?;
    let mut folder = st.get("/rest/config/defaults/folder")?;
    folder["id"] = json!(FOLDER);
    folder["label"] = json!(FOLDER);
    folder["path"] = json!(path.to_str().ok_or("The path to the folder has characters Syncthing can't use.")?);
    folder["type"] = json!("sendreceive");
    folder["paused"] = json!(false);
    folder["devices"] = json!([{ "deviceID": st.my_id }]);
    // What other devices delete or replace: the last 10 of each file, for 30 days.
    folder["versioning"] = json!({ "type": "simple", "params": { "keep": "10", "cleanoutDays": "30" }, "cleanupIntervalS": 3600 });
    st.post("/rest/config/folders", &folder)?;
    leave_out(st)?;
    Ok(path.into())
}

fn known(st: &Syncthing, id: &str) -> Result<Option<Value>> {
    let devices = st.get("/rest/config/devices")?;
    let found = list(&devices).find(|d| d["deviceID"] == id).cloned();
    Ok(found)
}

/// Adds a device, leaving one that's there already as it is. A new one never
/// becomes an introducer: that would add devices to every folder it shares.
fn add_device(st: &Syncthing, id: &str, name: &str) -> Result<()> {
    if known(st, id)?.is_some() {
        return Ok(());
    }
    let mut device = st.get("/rest/config/defaults/device")?;
    device["deviceID"] = json!(id);
    // Without a name, Syncthing fills in the one the device sends.
    device["name"] = json!(name);
    device["introducer"] = json!(false);
    device["autoAcceptFolders"] = json!(false);
    device["paused"] = json!(false);
    st.post("/rest/config/devices", &device)?;
    Ok(())
}

/// What a device is called here. The start of its ID will do.
pub fn name_of(st: &Syncthing, id: &str) -> Option<String> {
    let devices = st.get("/rest/config/devices").ok()?;
    let found = list(&devices).find(|d| d["deviceID"].as_str().is_some_and(|d| d.starts_with(id)))?;
    Some(clean(plain_name(found["name"].as_str()?), 60))
}

fn change_device(st: &Syncthing, id: &str, change: Value) -> Result<()> {
    st.patch(&format!("/rest/config/devices/{id}"), &change)?;
    Ok(())
}

fn change_folder(st: &Syncthing, change: Value) -> Result<()> {
    st.patch(&format!("/rest/config/folders/{FOLDER}"), &change)?;
    Ok(())
}

fn ditto(st: &Syncthing) -> Result<Value> {
    Ok(st.get(&format!("/rest/config/folders/{FOLDER}"))?)
}

fn with(folder: &Value, id: &str) -> bool {
    list(&folder["devices"]).any(|d| d["deviceID"] == id)
}

/// The IDs of the other devices that have Ditto, as bytes.
pub fn sharing(st: &Syncthing) -> Vec<Vec<u8>> {
    let Ok(folder) = ditto(st) else { return vec![] };
    list(&folder["devices"]).filter_map(|d| d["deviceID"].as_str()).filter(|d| *d != st.my_id).filter_map(read_id).map(|id| id.to_vec()).collect()
}

/// Every folder but Ditto: its ID, its name, and where it is and who it's
/// shared with.
pub type Others = Vec<(String, String, Value)>;
pub fn others(st: &Syncthing) -> Result<Others> {
    let folders = st.get("/rest/config/folders")?;
    Ok(list(&folders).filter(|f| f["id"] != FOLDER).map(|f| {
        let mut with: Vec<&str> = list(&f["devices"]).filter_map(|d| d["deviceID"].as_str()).collect();
        with.sort_unstable();
        (f["id"].as_str().unwrap_or("").into(), title(f), json!([f["path"], with]))
    }).collect())
}

/// The names of the folders of `before` that aren't as they were: gone,
/// somewhere else, or shared with more or fewer devices.
pub fn disturbed(before: &Others, after: &Others) -> Vec<String> {
    before.iter().filter(|b| !after.iter().any(|a| a.0 == b.0 && a.2 == b.2)).map(|b| b.1.clone()).collect()
}

/// How Ditto is shared with a device, if it is.
fn entry(folder: &Value, id: &str) -> Option<Value> {
    list(&folder["devices"]).find(|d| d["deviceID"] == id).cloned()
}
fn plain_entry(id: &str) -> Value {
    json!({ "deviceID": id, "introducedBy": "", "encryptionPassword": "" })
}
fn share(st: &Syncthing, how: &Value) -> Result<()> {
    let folder = ditto(st)?;
    if how["deviceID"].as_str().is_none_or(|id| with(&folder, id)) {
        return Ok(());
    }
    // The other entries go back whole, so none loses a setting.
    let mut devices = folder["devices"].as_array().cloned().unwrap_or_default();
    devices.push(how.clone());
    change_folder(st, json!({ "devices": devices }))
}

fn unshare(st: &Syncthing, id: &str) -> Result<()> {
    let folder = ditto(st)?;
    if !with(&folder, id) {
        return Ok(());
    }
    let devices: Vec<&Value> = list(&folder["devices"]).filter(|d| d["deviceID"] != id).collect();
    change_folder(st, json!({ "devices": devices }))
}

/// Whether Ditto is there, syncs, and with how many other devices.
pub fn state(st: &Syncthing) -> Result<Option<(PathBuf, bool, usize)>> {
    let folders = st.get("/rest/config/folders")?;
    let found = list(&folders).find(|f| f["id"] == FOLDER);
    Ok(found.map(|f| {
        let others = list(&f["devices"]).filter(|d| d["deviceID"] != st.my_id.as_str()).count();
        (expand(f["path"].as_str().unwrap_or("")), f["paused"] != true, others)
    }))
}
/// How each other device that has Ditto is doing.
pub fn peers(st: &Syncthing) -> Result<Vec<(String, &'static str)>> {
    let folder = ditto(st)?;
    let online = st.get("/rest/system/connections")?;
    let devices = st.get("/rest/config/devices")?;
    let mut out = vec![];
    for id in list(&folder["devices"]).filter_map(|d| d["deviceID"].as_str()).filter(|d| *d != st.my_id) {
        let device = list(&devices).find(|d| d["deviceID"] == id);
        let name = device.map(|d| clean(plain_name(d["name"].as_str().unwrap_or("")), 40)).filter(|n| !n.is_empty());
        let how = if device.is_some_and(|d| d["paused"] == true) {
            "paused in Syncthing"
        } else if online["connections"][id]["connected"] != true {
            "not connected"
        } else {
            let about = st.get(&format!("/rest/db/completion?folder={FOLDER}&device={id}"))?;
            let none = |k: &str| about[k].as_u64().unwrap_or(0) == 0;
            match about["remoteState"].as_str() {
                Some("paused") => "paused on that device",
                Some("notSharing") => "hasn't accepted the folder",
                Some("valid") if none("needBytes") && none("needItems") && none("needDeletes") => UP_TO_DATE,
                Some("valid") => SYNCING,
                _ => "connecting",
            }
        };
        out.push((name.unwrap_or_else(|| id.get(..7).unwrap_or(id).into()), how));
    }
    Ok(out)
}
pub const UP_TO_DATE: &str = "up to date";
pub const SYNCING: &str = "syncing";
/// Pauses or resumes Ditto. The files stay on every device.
pub fn turn(st: &Syncthing, on: bool) -> Result<()> {
    change_folder(st, json!({ "paused": !on }))
}

pub fn my_id(st: &Syncthing) -> Result<Id> {
    read_id(&st.my_id).ok_or_else(|| "Syncthing gave an ID that can't be read".into())
}

// --- The computer that shows the code

/// Someone at the door.
#[derive(PartialEq, Debug)]
pub enum Caller {
    /// Has the code. It still has to be allowed.
    Proven { id: String, name: String },
    /// Hasn't: a phone, or a stranger.
    Unproven { id: String, name: String },
}

/// Looks for new devices: the first with the right proof, or else all of
/// them, the latest first.
pub fn answer(st: &Syncthing, code: Option<&Code>) -> Result<Vec<Caller>> {
    let mut callers = Vec::new();
    let pending = st.get("/rest/cluster/pending/devices")?;
    let mut pending: Vec<_> = pending.as_object().into_iter().flatten().collect();
    pending.sort_by_key(|(_, about)| std::cmp::Reverse(about["time"].as_str().unwrap_or("").to_owned()));
    for (id, about) in pending {
        let name = about["name"].as_str().unwrap_or("");
        let plain = clean(plain_name(name), 40);
        // Syncthing checked that the caller owns this ID.
        if read_id(id).is_some_and(|raw| code.is_some_and(|c| c.proves(name, &raw))) {
            return Ok(vec![Caller::Proven { id: id.clone(), name: plain }]);
        }
        callers.push(Caller::Unproven { id: id.clone(), name: plain });
    }
    // Syncthing lets in a device that's trusted for other folders, so that
    // one has the proof in the name of the folder it offers.
    let offers = st.get("/rest/cluster/pending/folders")?;
    for (id, offer) in offers[FOLDER]["offeredBy"].as_object().into_iter().flatten() {
        let Some(device) = known(st, id)? else { continue };
        let name = clean(device["name"].as_str().unwrap_or(""), 40);
        let label = offer["label"].as_str().unwrap_or("");
        // An untrusted device only ever gets encrypted copies.
        if device["untrusted"] != true && read_id(id).is_some_and(|raw| code.is_some_and(|c| c.proves(label, &raw))) {
            return Ok(vec![Caller::Proven { id: id.clone(), name }]);
        }
        callers.push(Caller::Unproven { id: id.clone(), name });
    }
    Ok(callers)
}

/// Trusts a device and shares Ditto with it.
pub fn allow(st: &Syncthing, id: &str, name: &str) -> Result<()> {
    add_device(st, id, name)?;
    share(st, &plain_entry(id))
}
/// The same only if Ditto is still what the user said yes to. That is looked
/// at again right after, as Syncthing can't check and change at once. False if
/// it isn't: the device has nothing then. An error if the device isn't in it
/// after that, as it can be tried again. `again` says that an earlier try can
/// have been cut off between the two.
pub fn allow_if(st: &Syncthing, id: &str, name: &str, agreed: &Value, again: bool) -> Result<bool> {
    if !still(st, agreed, id)? {
        if again && !list(&agreed["devices"]).any(|d| d == id) {
            unshare(st, id)?;
        }
        return Ok(false);
    }
    let new = known(st, id)?.is_none();
    let had = with(&ditto(st)?, id);
    // From here on the device can have the folder, also if this fails.
    let done = allow(st, id, name).and_then(|_| match standing(st, agreed, id)? {
        (true, false) => Err("something else in Syncthing took it out of the folder again".into()),
        (still, _) => Ok(still),
    });
    if let Ok(true) = done {
        return Ok(true);
    }
    match (take_back(st, id, had, new), done) {
        (Ok(()), done) => done,
        // Neither done nor undone for certain.
        (Err(e), _) => Err(format!("{e}. It isn't certain whether “{}” has the folder now: look at who it is shared with in Syncthing, or try again", if name.is_empty() { id.get(..7).unwrap_or(id) } else { name })),
    }
}
/// Undoes `allow` for a device that didn't have the folder, or wasn't known.
fn take_back(st: &Syncthing, id: &str, had: bool, new: bool) -> Result<()> {
    if !had {
        unshare(st, id)?;
    }
    // Removing a device takes it out of every folder, so not if someone has
    // shared another with it since.
    if new && !list(&st.get("/rest/config/folders")?).any(|f| with(f, id)) {
        st.delete(&format!("/rest/config/devices/{id}"))?;
    }
    Ok(())
}

// --- The computer that takes the code

/// What has to be put back if joining stops halfway.
#[derive(Clone, Debug, Default)]
pub struct Joining {
    pub other: String,
    name: String,
    tagged_name: String,
    label: String,
    tagged_label: String,
    /// This join added the device.
    added: bool,
    /// How Ditto was shared with it before, if it was.
    entry: Option<Value>,
}

impl Joining {
    pub fn to_json(&self) -> Value {
        json!({ "other": self.other, "name": self.name, "taggedName": self.tagged_name, "label": self.label,
            "taggedLabel": self.tagged_label, "added": self.added, "entry": self.entry })
    }
    pub fn from_json(v: &Value) -> Option<Self> {
        let text = |k: &str| v[k].as_str().map(String::from);
        Some(Self {
            other: text("other")?, name: text("name")?, tagged_name: text("taggedName")?, label: text("label")?,
            tagged_label: text("taggedLabel")?, added: v["added"].as_bool()?, entry: Some(v["entry"].clone()).filter(Value::is_object),
        })
    }
}

/// Starts joining. `keep` stores what to put back, before anything changes.
pub fn join(st: &Syncthing, code: &Code, agreed: &Value, keep: impl FnOnce(&Joining) -> Result<()>) -> Result<Joining> {
    let me = my_id(st)?;
    if code.id == me {
        return Err("This code is from this computer. Use it on the other one.".into());
    }
    let other = show_id(&code.id);
    let there = known(st, &other)?;
    if let Some(device) = &there {
        let name = device["name"].as_str().unwrap_or("");
        if device["paused"] == true {
            return Err(format!("“{name}” is paused in Syncthing. Resume it there first."));
        }
        if device["untrusted"] == true {
            return Err(format!("“{name}” is marked untrusted in Syncthing, so nothing can be shared with it."));
        }
    }
    if !still(st, agreed, &other)? {
        return Err(CHANGED.into());
    }
    let folder = ditto(st)?;
    let entry = entry(&folder, &other);
    if entry.as_ref().is_some_and(|e| e["encryptionPassword"].as_str().is_some_and(|p| !p.is_empty())) {
        return Err("Syncthing shares the folder with that computer encrypted, so it can't open the files. Change that in Syncthing first.".into());
    }
    let own = known(st, &st.my_id)?.ok_or("Syncthing doesn't list this computer")?;
    let name = plain_name(own["name"].as_str().unwrap_or("")).to_string();
    let label = plain_name(folder["label"].as_str().unwrap_or("")).to_string();
    let joining = Joining {
        // One that knows this one already sees the proof on the folder.
        tagged_name: if knows_this(st, &other)? { name.clone() } else { code.tagged(&name, &me) },
        tagged_label: code.tagged(&label, &me),
        added: there.is_none(),
        entry,
        other: other.clone(), name, label,
    };
    keep(&joining)?;
    // The proof first, so the very first call carries it.
    if joining.tagged_name != joining.name {
        change_device(st, &st.my_id, json!({ "name": joining.tagged_name }))?;
    }
    change_folder(st, json!({ "label": joining.tagged_label }))?;
    add_device(st, &other, "")?;
    // Offers it again if it was already, since only that sends the proof.
    unshare(st, &other)?;
    share(st, &joining.entry.clone().unwrap_or_else(|| plain_entry(&other)))?;
    Ok(joining)
}

/// What another device says about a folder that is shared with it. "unknown"
/// until it has let this one in: being connected doesn't tell, since that
/// lasts a second even with a device that turns this one away.
fn told(st: &Syncthing, folder: &str, other: &str) -> Result<String> {
    // Folder IDs can have any character.
    let id: String = folder.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    let state = st.get(&format!("/rest/db/completion?folder={id}&device={other}"))?;
    Ok(state["remoteState"].as_str().unwrap_or("unknown").into())
}
/// Whether another device has let this one in for some other folder.
fn knows_this(st: &Syncthing, other: &str) -> Result<bool> {
    let folders = st.get("/rest/config/folders")?;
    let shared = list(&folders).filter(|f| f["id"] != FOLDER && f["paused"] != true && with(f, other));
    // One that can't be asked about tells nothing.
    let known = shared.filter_map(|f| f["id"].as_str()).any(|id| told(st, id, other).is_ok_and(|s| s != "unknown"));
    Ok(known)
}
/// Whether the other computer has let this one in and shares Ditto back.
pub fn joined(st: &Syncthing, other: &str) -> Result<bool> {
    Ok(with(&ditto(st)?, other) && told(st, FOLDER, other)? == "valid")
}

/// Puts this computer's name back, unless someone changed it meanwhile.
pub fn restore_name(st: &Syncthing, joining: &Joining) -> Result<()> {
    let own = known(st, &st.my_id)?.ok_or("Syncthing doesn't list this computer")?;
    if joining.tagged_name != joining.name && own["name"] == joining.tagged_name.as_str() {
        change_device(st, &st.my_id, json!({ "name": joining.name }))?;
    }
    Ok(())
}

pub fn restore_label(st: &Syncthing, joining: &Joining) -> Result<()> {
    if list(&st.get("/rest/config/folders")?).any(|f| f["id"] == FOLDER && f["label"] == joining.tagged_label.as_str()) {
        change_folder(st, json!({ "label": joining.label }))?;
    }
    Ok(())
}

/// Whether nothing of an undone join is left: not its proofs, and not the
/// device if the join had added it.
pub fn undone(st: &Syncthing, joining: &Joining) -> Result<bool> {
    let own = known(st, &st.my_id)?.ok_or("Syncthing doesn't list this computer")?;
    let folders = st.get("/rest/config/folders")?;
    let mine = list(&folders).find(|f| f["id"] == FOLDER);
    let proof = joining.tagged_name != joining.name && own["name"] == joining.tagged_name.as_str() || mine.is_some_and(|f| f["label"] == joining.tagged_label.as_str());
    let shared = joining.entry.is_none() && mine.is_some_and(|f| entry(f, &joining.other) == Some(plain_entry(&joining.other)));
    Ok(!proof && !shared)
}

/// Undoes a join that didn't finish: only what it did itself, as far as nobody
/// has changed that since. True if it turns out to be connected after all.
pub fn give_up(st: &Syncthing, joining: &Joining) -> Result<bool> {
    restore_name(st, joining)?;
    restore_label(st, joining)?;
    let folders = st.get("/rest/config/folders")?;
    let mine = list(&folders).find(|f| f["id"] == FOLDER);
    if known(st, &joining.other)?.is_none() {
        return Ok(false);
    }
    if mine.is_some() && joined(st, &joining.other)? {
        return Ok(true);
    }
    match (mine, &joining.entry) {
        // It can have stopped between taking the entry out and putting it back.
        (Some(_), Some(before)) => share(st, before)?,
        (Some(f), None) if entry(f, &joining.other) == Some(plain_entry(&joining.other)) => unshare(st, &joining.other)?,
        _ => {}
    }
    if joining.added && !list(&folders).any(|f| f["id"] != FOLDER && with(f, &joining.other)) {
        // Removing a device takes it out of every folder, so not if someone
        // has shared another with it since.
        st.delete(&format!("/rest/config/devices/{}", joining.other))?;
    }
    Ok(false)
}

/// Lets a device in at a Syncthing that stops answering at any moment, or
/// where something else changes meanwhile.
#[cfg(test)]
pub fn check_allowing() {
    use std::{io::{Read, Write}, net::TcpListener, sync::{Arc, Mutex}};
    struct Fake {
        config: Value,
        asked: usize,
        /// The requests whose answers are lost, though they are done.
        lost: std::ops::Range<usize>,
        /// What happens once the device has the folder.
        then: fn(&mut Value),
        /// What happens once, right after the folder was looked at.
        after: Option<fn(&mut Value)>,
    }
    let (me, new, other) = ("ME", "NEW", "OTHER");
    let fresh = || json!({
        "devices": [{ "deviceID": me }, { "deviceID": other }],
        "folders": [
            { "id": FOLDER, "path": "/d", "label": "Ditto", "paused": false, "type": "sendreceive", "devices": [{ "deviceID": me }, { "deviceID": other }] },
            { "id": "music", "path": "/m", "paused": false, "devices": [{ "deviceID": me }] },
        ],
    });
    let fake = Arc::new(Mutex::new(Fake { config: fresh(), asked: 0, lost: 0..0, then: |_| {}, after: None }));
    let door = TcpListener::bind("127.0.0.1:0").unwrap();
    let st = Syncthing::at(door.local_addr().unwrap(), me);
    let inside = fake.clone();
    std::thread::spawn(move || {
        for stream in door.incoming() {
            let mut stream = stream.unwrap();
            let (mut text, mut part) = (String::new(), [0; 4096]);
            let body = loop {
                let n = stream.read(&mut part).unwrap();
                text.push_str(std::str::from_utf8(&part[..n]).unwrap());
                let Some((head, body)) = text.split_once("\r\n\r\n") else { continue };
                let long: usize = head.split("Content-Length: ").nth(1).unwrap().lines().next().unwrap().parse().unwrap();
                if body.len() >= long {
                    break serde_json::from_str::<Value>(body).unwrap_or_default();
                }
            };
            let mut f = inside.lock().unwrap();
            let mut words = text.split(' ');
            let (method, path) = (words.next().unwrap(), words.next().unwrap());
            let c = &mut f.config;
            let id = path.rsplit('/').next().unwrap();
            let answer = match (method, path.split('/').nth(3).unwrap()) {
                ("GET", "defaults") => json!({}),
                ("GET", "devices") => c["devices"].clone(),
                ("GET", "folders") if id == "folders" => c["folders"].clone(),
                ("GET", "folders") => {
                    let now = c["folders"][0].clone();
                    if let Some(after) = f.after.take() {
                        after(&mut f.config);
                    }
                    now
                }
                ("POST", "devices") => { c["devices"].as_array_mut().unwrap().push(body); Value::Null }
                ("PATCH", "folders") => {
                    body.as_object().unwrap().iter().for_each(|(k, v)| c["folders"][0][k] = v.clone());
                    if with(&c["folders"][0], "NEW") {
                        (f.then)(&mut f.config);
                    }
                    Value::Null
                }
                ("DELETE", "devices") => {
                    let out = |list: &mut Value| list.as_array_mut().unwrap().retain(|d| d["deviceID"] != id);
                    out(&mut c["devices"]);
                    c["folders"].as_array_mut().unwrap().iter_mut().for_each(|f| out(&mut f["devices"]));
                    Value::Null
                }
                what => panic!("{what:?}"),
            };
            f.asked += 1;
            if !f.lost.contains(&(f.asked - 1)) {
                let _ = write!(stream, "HTTP/1.0 200 OK\r\n\r\n{answer}");
            }
        }
    });
    let run = |lost: std::ops::Range<usize>, then: fn(&mut Value)| {
        *fake.lock().unwrap() = Fake { config: fresh(), asked: 0, lost: 0..0, then, after: None };
        let agreed = terms_now(&st).unwrap();
        fake.lock().unwrap().asked = 0;
        fake.lock().unwrap().lost = lost;
        let done = allow_if(&st, new, "Laptop", &agreed, false);
        let f = fake.lock().unwrap();
        let known = list(&f.config["devices"]).any(|d| d["deviceID"] == new);
        assert!(with(&f.config["folders"][0], other), "nobody else is taken out");
        (done, with(&f.config["folders"][0], new), known, f.asked)
    };
    let (done, shared, _, all) = run(0..0, |_| {});
    assert!(done == Ok(true) && shared);
    for at in 0..all {
        // One answer is lost: all of it is undone.
        let (done, shared, known, _) = run(at..at + 1, |_| {});
        assert!(done.is_err() && !shared && !known, "{at}: {done:?} {shared} {known}");
        // It stays away: that is said, if the device can have the folder.
        let (done, shared, known, _) = run(at..1000, |_| {});
        let why = done.unwrap_err();
        assert!(!(shared || known) || why.contains("isn't certain"), "{at}: {why}");
    }
    // The folder was paused meanwhile, and the device got another one.
    let (done, shared, known, _) = run(0..0, |c| {
        c["folders"][0]["paused"] = json!(true);
        c["folders"][1]["devices"].as_array_mut().unwrap().push(json!({ "deviceID": "NEW" }));
    });
    assert!(done == Ok(false) && !shared && known);
    let (done, shared, known, _) = run(0..0, |c| c["folders"][0]["paused"] = json!(true));
    assert!(done == Ok(false) && !shared && !known);
    // Another program took the device out again: it isn't connected, and that
    // isn't about the folder, so the code stays good.
    let (done, shared, known, _) = run(0..0, |c| c["folders"][0]["devices"].as_array_mut().unwrap().retain(|d| d["deviceID"] != "NEW"));
    assert!(done.unwrap_err().contains("took it out") && !shared && !known);
    // Whether one has it can be looked at again after a crash.
    *fake.lock().unwrap() = Fake { config: fresh(), asked: 0, lost: 0..0, then: |_| {}, after: None };
    let agreed = terms_now(&st).unwrap();
    assert_eq!(enrolled(&st, &agreed, new), Ok(false));
    allow(&st, new, "Laptop").unwrap();
    assert_eq!(enrolled(&st, &agreed, new), Ok(true));
    // It has the paused folder, and then the folder syncs without it: at no
    // moment it had one that syncs.
    let mut f = fake.lock().unwrap();
    f.config["folders"][0]["paused"] = json!(true);
    f.after = Some(|c| {
        c["folders"][0]["paused"] = json!(false);
        c["folders"][0]["devices"].as_array_mut().unwrap().retain(|d| d["deviceID"] != "NEW");
    });
    drop(f);
    assert_eq!(enrolled(&st, &agreed, new), Ok(false));
}
