//! Replaces a file only while it still holds what it should. Another program
//! can write it at any moment, also while this waits for one that is reading
//! it, so what it holds is looked at again right before each attempt.
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::Path,
    time::Duration,
};
use tempfile::{NamedTempFile, TempPath};

/// What a file holds.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Holds {
    /// There is no file.
    Nothing,
    Data { size: u64, digest: [u8; 16] },
}
impl Holds {
    pub fn of(data: &[u8]) -> Self {
        Self::Data { size: data.len() as u64, digest: <md5::Md5 as md5::Digest>::digest(data).into() }
    }
    fn read(mut file: &File) -> io::Result<Self> {
        let mut hash = <md5::Md5 as md5::Digest>::new();
        let (mut part, mut size) = (vec![0; 64 * 1024], 0);
        loop {
            let n = match file.read(&mut part) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            md5::Digest::update(&mut hash, &part[..n]);
            size += n as u64;
        }
        Ok(Self::Data { size, digest: md5::Digest::finalize(hash).into() })
    }
    /// What it holds, without waiting for another program.
    pub fn now(path: &Path) -> io::Result<Self> {
        open(path, false)?.map_or(Ok(Self::Nothing), |f| Self::read(&f))
    }
    /// What the file at `path` holds now. One that another program lets
    /// nobody read is waited for.
    pub fn at(path: &Path) -> io::Result<Self> {
        for wait in 0.. {
            match Self::now(path) {
                Err(e) if wait < WAITS && in_use(path, &e) => std::thread::sleep(PAUSE),
                done => return done,
            }
        }
        unreachable!()
    }
    /// Its size and the part of its digest that a `Stamp` has.
    pub fn stands_for(self) -> Option<(u64, u64)> {
        match self {
            Self::Nothing => None,
            Self::Data { size, digest } => Some((size, u64::from_le_bytes(digest[..8].try_into().unwrap()).max(1))),
        }
    }
}

/// Up to two seconds.
const WAITS: u32 = 80;
const PAUSE: Duration = Duration::from_millis(25);

/// Whether a file can't be opened or replaced only because another window or
/// program has it open. Windows says "access denied" for that, and also for a
/// file that is read-only, which waiting doesn't help.
fn in_use(path: &Path, err: &io::Error) -> bool {
    const ACCESS_DENIED: i32 = 5;
    const SHARING_VIOLATION: i32 = 32;
    const LOCK_VIOLATION: i32 = 33;
    cfg!(windows)
        && matches!(err.raw_os_error(), Some(ACCESS_DENIED | SHARING_VIOLATION | LOCK_VIOLATION))
        && fs::metadata(path).is_ok_and(|m| m.is_file() && !m.permissions().readonly())
}
/// Opens a file to look at. On Windows, one that is `held` can't be written by
/// another program until it is closed again. None if there is no file.
fn open(path: &Path, held: bool) -> io::Result<Option<File>> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    if held {
        std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 1 | 4); // to read and to replace
    }
    #[cfg(not(windows))]
    let _ = held;
    match options.open(path) {
        Ok(f) => Ok(Some(f)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Replaces the file at `path`, or makes it. False, with nothing written, if
/// it doesn't hold `was`. One that another window or program is reading is
/// waited for.
///
/// A link stays one: the file it leads to is what gets replaced.
pub fn replace(path: &Path, bytes: &[u8], was: Holds) -> io::Result<bool> {
    let linked = fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
    // One that leads nowhere says where the file goes.
    let real = if linked { fs::canonicalize(path).ok().or_else(|| leads_to(path)) } else { None };
    put(real.as_deref().unwrap_or(path), bytes, was)
}
/// Makes a file with this name here and nowhere else: false if there is one,
/// or a link, wherever that leads.
pub fn make_new(path: &Path, bytes: &[u8]) -> io::Result<bool> {
    put(path, bytes, Holds::Nothing)
}
fn put(path: &Path, bytes: &[u8], was: Holds) -> io::Result<bool> {
    // Keep the original intact until the replacement is ready on the same volume.
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    // Temporary files are private. Give the document the permissions of
    // the file it replaces, or the ones the user's umask gives a new one.
    #[cfg(unix)]
    let mut tmp = {
        use std::os::unix::fs::PermissionsExt;
        match fs::metadata(path) {
            Ok(m) => {
                let tmp = NamedTempFile::new_in(dir)?;
                tmp.as_file().set_permissions(fs::Permissions::from_mode(m.permissions().mode() & 0o7777))?;
                tmp
            }
            Err(_) => tempfile::Builder::new().permissions(fs::Permissions::from_mode(0o666)).tempfile_in(dir)?,
        }
    };
    #[cfg(not(unix))]
    let mut tmp = NamedTempFile::new_in(dir)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    let mut tmp = tmp.into_temp_path();
    // Windows marks it as temporary, which a document isn't.
    #[cfg(windows)]
    {
        tmp = TempPath::from_path(tmp.keep().map_err(|e| e.error)?);
    }
    for wait in 0.. {
        match attempt(tmp, path, was, wait) {
            Attempt::Done => return Ok(true),
            Attempt::Changed => return Ok(false),
            Attempt::Gone(back) if wait < 3 => tmp = back,
            Attempt::Gone(_) => return Ok(false),
            Attempt::Failed(back, e) if wait < WAITS && in_use(path, &e) => tmp = back,
            Attempt::Failed(_, e) => return Err(e),
        }
        std::thread::sleep(PAUSE);
    }
    unreachable!()
}
/// Where a link leads that leads to no file.
fn leads_to(path: &Path) -> Option<std::path::PathBuf> {
    let mut at = path.to_path_buf();
    for _ in 0..40 {
        if !fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_symlink()) {
            return Some(at);
        }
        let to = fs::read_link(&at).ok()?;
        at = at.parent()?.join(to);
    }
    None
}
/// Gives a file or folder another name, if that is free: false if it isn't.
/// What has that name is never replaced, also if it comes at the last moment.
pub fn rename_new(from: &Path, to: &Path) -> io::Result<bool> {
    match rename_only(from, to) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        // This drive can't do that in one go.
        #[cfg(unix)]
        Err(e) if matches!(e.kind(), io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported) => {
            if fs::symlink_metadata(from)?.is_file() {
                match fs::hard_link(from, to) {
                    Ok(()) => return fs::remove_file(from).map(|_| true),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
                    Err(_) => {}
                }
            }
            rename_by_steps(from, to)
        }
        Err(e) => Err(e),
    }
}
/// The same where the drive has neither: the new name is made first, which
/// fails if there is one, and nothing is ever put over another file.
#[cfg(unix)]
pub(crate) fn rename_by_steps(from: &Path, to: &Path) -> io::Result<bool> {
    let taken = |e: &io::Error| matches!(e.kind(), io::ErrorKind::AlreadyExists | io::ErrorKind::DirectoryNotEmpty);
    let about = fs::symlink_metadata(from)?;
    if about.is_dir() {
        // A folder only takes the place of an empty one: if another program
        // puts something into that, it stays.
        return match fs::create_dir(to).and_then(|_| fs::rename(from, to)) {
            Ok(()) => Ok(true),
            Err(e) if taken(&e) => Ok(false),
            Err(e) => {
                let _ = fs::remove_dir(to);
                Err(e)
            }
        };
    }
    if about.file_type().is_symlink() {
        return match std::os::unix::fs::symlink(fs::read_link(from)?, to) {
            Ok(()) => fs::remove_file(from).map(|_| true),
            Err(e) if taken(&e) => Ok(false),
            Err(e) => Err(e),
        };
    }
    let mut new = match OpenOptions::new().read(true).write(true).create_new(true).open(to) {
        Ok(f) => f,
        Err(e) if taken(&e) => return Ok(false),
        Err(e) => return Err(e),
    };
    // What this has put there so far, as it was read: another program can
    // replace the new file, or write to it, before this is done.
    let (mut hash, mut size) = (<md5::Md5 as md5::Digest>::new(), 0);
    let copied = (|| {
        let (mut old, mut part) = (File::open(from)?, vec![0; 64 * 1024]);
        loop {
            let read = match old.read(&mut part) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            let mut at = 0;
            while at < read {
                let n = match new.write(&part[at..read]) {
                    Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                    Ok(n) => n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                };
                md5::Digest::update(&mut hash, &part[at..at + n]);
                (at, size) = (at + n, size + n as u64);
            }
        }
        let _ = new.set_permissions(about.permissions());
        let _ = about.modified().map(|t| new.set_modified(t));
        new.sync_all()
    })();
    let what = Holds::Data { size, digest: md5::Digest::finalize(hash).into() };
    #[cfg(test)]
    if let Some(f) = BEFORE_DONE.take() {
        f();
    }
    // The old one goes if it is still what was copied, and that is there.
    let done = copied.and_then(|_| match Holds::now(to)? == what {
        true => Ok(Some(remove_holding(from, what)?)),
        false => Ok(None),
    });
    let why = match done {
        Ok(Some(true)) => return Ok(true),
        Ok(Some(false)) => io::Error::other("another program changed it at the same moment"),
        Ok(None) => return Err(io::Error::other(format!("another program wrote to \u{201c}{}\u{201d} at the same moment, so both files were left as they are", to.display()))),
        Err(e) => e,
    };
    // The copy goes again, if it is the file that was made here and holds what
    // this has put there. Another program's stays.
    let same = |a: fs::Metadata, b: fs::Metadata| {
        use std::os::unix::fs::MetadataExt;
        (a.dev(), a.ino()) == (b.dev(), b.ino())
    };
    if fs::symlink_metadata(from).is_ok() && fs::symlink_metadata(to).ok().zip(new.metadata().ok()).is_some_and(|(a, b)| same(a, b)) {
        let _ = remove_holding(to, what);
    }
    Err(why)
}
#[cfg(all(test, unix))]
thread_local! {
    /// Done once by `rename_by_steps` between copying a file and removing the
    /// old one, for a test.
    pub static BEFORE_DONE: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
}
#[cfg(windows)]
fn rename_only(from: &Path, to: &Path) -> io::Result<()> {
    // With the whole path, which can be a long one.
    let full = |p: &Path| p.parent().and_then(|d| fs::canonicalize(d).ok()).zip(p.file_name()).map_or_else(|| p.to_path_buf(), |(d, n)| d.join(n));
    let name = |p: &Path| std::os::windows::ffi::OsStrExt::encode_wide(full(p).as_os_str()).chain([0]).collect::<Vec<u16>>();
    if unsafe { windows_sys::Win32::Storage::FileSystem::MoveFileExW(name(from).as_ptr(), name(to).as_ptr(), 0) } != 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}
#[cfg(unix)]
fn rename_only(from: &Path, to: &Path) -> io::Result<()> {
    use std::{ffi::{c_char, CString}, os::unix::ffi::OsStrExt};
    let name = |p: &Path| CString::new(p.as_os_str().as_bytes());
    let (from, to) = (name(from)?, name(to)?);
    #[cfg(target_os = "linux")]
    let done = {
        extern "C" {
            fn renameat2(from_dir: i32, from: *const c_char, to_dir: i32, to: *const c_char, flags: u32) -> i32;
        }
        // From here, and only if there is none.
        unsafe { renameat2(-100, from.as_ptr(), -100, to.as_ptr(), 1) }
    };
    #[cfg(target_os = "macos")]
    let done = {
        extern "C" {
            fn renamex_np(from: *const c_char, to: *const c_char, flags: u32) -> i32;
        }
        unsafe { renamex_np(from.as_ptr(), to.as_ptr(), 4) }
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let done = {
        let _: (*const c_char, *const c_char) = (from.as_ptr(), to.as_ptr());
        return Err(io::ErrorKind::Unsupported.into());
    };
    if done == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}
/// Removes a file that still holds this; false if it holds something else. It
/// is put aside first and looked at there, where no other program writes it,
/// and goes back if it isn't that.
pub fn remove_known(path: &Path, bytes: &[u8]) -> io::Result<bool> {
    remove_holding(path, Holds::of(bytes))
}
pub fn remove_holding(path: &Path, what: Holds) -> io::Result<bool> {
    match Holds::at(path)? {
        Holds::Nothing => return Err(io::ErrorKind::NotFound.into()),
        now if now != what => return Ok(false),
        _ => {}
    }
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let aside = tempfile::Builder::new().prefix(".wordpad-").tempdir_in(dir)?;
    let held = aside.path().join("file");
    fs::rename(path, &held)?;
    if Holds::at(&held).is_ok_and(|now| now == what) {
        return Ok(true);
    }
    if rename_new(&held, path).unwrap_or(false) {
        return Ok(false);
    }
    Err(io::Error::other(format!("another program changed it at the same moment, and what it held is kept in \u{201c}{}\u{201d}", aside.into_path().display())))
}
enum Attempt {
    Done,
    Changed,
    /// There is no file. Another window can be about to put its own there.
    Gone(TempPath),
    Failed(TempPath, io::Error),
}
fn attempt(tmp: TempPath, path: &Path, was: Holds, tries: u32) -> Attempt {
    // Some ways of replacing a file don't mind that it is read-only.
    #[cfg(windows)]
    if fs::metadata(path).is_ok_and(|m| m.permissions().readonly()) {
        const ACCESS_DENIED: i32 = 5;
        return Attempt::Failed(tmp, io::Error::from_raw_os_error(ACCESS_DENIED));
    }
    // While another program has it open, only look: holding it now would get
    // in the way of a program that wants to write it.
    #[cfg(windows)]
    if let Err(e) = replaceable(path) {
        return match Holds::now(path) {
            Ok(now) if now != was && now != Holds::Nothing => Attempt::Changed,
            _ => Attempt::Failed(tmp, e),
        };
    }
    let held = match open(path, true) {
        Ok(f) => f,
        Err(e) => return Attempt::Failed(tmp, e),
    };
    let now = match held.as_ref().map_or(Ok(Holds::Nothing), Holds::read) {
        Ok(now) => now,
        Err(e) => return Attempt::Failed(tmp, e),
    };
    if now != was {
        return if now == Holds::Nothing { Attempt::Gone(tmp) } else { Attempt::Changed };
    }
    let Some(held) = held else {
        // Made only if there is still no file.
        return match tmp.persist_noclobber(path) {
            Ok(()) => Attempt::Done,
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => Attempt::Changed,
            Err(e) => Attempt::Failed(e.path, e.error),
        };
    };
    swap(tmp, path, was, held, tries)
}
fn persist(tmp: TempPath, path: &Path) -> Attempt {
    match tmp.persist(path) {
        Ok(()) => Attempt::Done,
        Err(e) => Attempt::Failed(e.path, e.error),
    }
}

/// The new file is in place, and what it replaced isn't what was expected and
/// can't go back: it gets a name that can be found.
#[cfg(any(windows, target_os = "linux"))]
fn aside(path: &Path, old: &Path) -> io::Error {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let ext = path.extension().map_or_else(String::new, |e| format!(".{}", e.to_string_lossy()));
    let free = (1..100).map(|n| path.with_file_name(format!("{stem} (replaced{}){ext}", if n == 1 { String::new() } else { format!(" {n}") }))).find(|p| !p.exists());
    let at = free.filter(|to| fs::rename(old, to).is_ok()).unwrap_or(old.into());
    io::Error::other(format!("It was saved, but another program changed the file at the same moment. What that wrote is kept as “{}”", at.display()))
}

/// Puts the new file in place while `held` keeps other programs from writing
/// the old one. Not every drive can do that: there the old one is kept aside
/// until it is certain that nobody did.
#[cfg(windows)]
fn swap(tmp: TempPath, path: &Path, was: Holds, held: File, tries: u32) -> Attempt {
    // On an NTFS drive this replaces a file that is open.
    if fs::rename(&tmp, path).is_ok() {
        // It isn't there anymore to be removed.
        std::mem::forget(tmp);
        return Attempt::Done;
    }
    let old = tmp.with_extension("old");
    let mut done = exchange(&tmp, path, &old);
    drop(held);
    if done.is_err() {
        if let Err(e) = replaceable(path) {
            return Attempt::Failed(tmp, e);
        }
        // Nobody else has it open.
        done = exchange(&tmp, path, &old);
    }
    match done {
        Ok(()) => {
            std::mem::forget(tmp);
            // It goes back if another program wrote it at the last moment, or
            // if that can't be told.
            let held = Holds::at(&old);
            if held.as_ref().is_ok_and(|now| *now == was || *now == Holds::Nothing) {
                discard(&old);
                return Attempt::Done;
            }
            let new = old.with_extension("new");
            if exchange(&old, path, &new).is_err() {
                return Attempt::Failed(TempPath::from_path(new), aside(path, &old));
            }
            match held {
                Ok(_) => {
                    discard(&new);
                    Attempt::Changed
                }
                Err(e) => Attempt::Failed(TempPath::from_path(new), e),
            }
        }
        Err(e) if tries < 3 => Attempt::Failed(tmp, e),
        // Not on this drive: the usual way is left.
        Err(_) => persist(tmp, path),
    }
}
/// Whether no other program keeps the file from being replaced, or there is
/// none.
#[cfg(windows)]
fn replaceable(path: &Path) -> io::Result<()> {
    const DELETE: u32 = 0x10000;
    match std::os::windows::fs::OpenOptionsExt::access_mode(&mut OpenOptions::new(), DELETE).open(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}
/// Puts `new` in place of a file, which is then called `old`.
#[cfg(windows)]
fn exchange(new: &Path, path: &Path, old: &Path) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::{ReplaceFileW, REPLACEFILE_IGNORE_ACL_ERRORS, REPLACEFILE_IGNORE_MERGE_ERRORS};
    let name = |p: &Path| std::os::windows::ffi::OsStrExt::encode_wide(p.as_os_str()).chain([0]).collect::<Vec<u16>>();
    let (path_w, new, old_w) = (name(path), name(new), name(old));
    let flags = REPLACEFILE_IGNORE_MERGE_ERRORS | REPLACEFILE_IGNORE_ACL_ERRORS;
    if unsafe { ReplaceFileW(path_w.as_ptr(), new.as_ptr(), old_w.as_ptr(), flags, std::ptr::null(), std::ptr::null()) } != 0 {
        return Ok(());
    }
    let e = io::Error::last_os_error();
    // It can stop halfway, with the old file moved and the new one not.
    if old.exists() && !path.exists() {
        let _ = fs::rename(old, path);
    }
    Err(e)
}
/// Removes a file that another program can be looking at.
#[cfg(windows)]
fn discard(path: &Path) {
    for _ in 0..20 {
        match fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => std::thread::sleep(PAUSE),
            _ => break,
        }
    }
}

/// Exchanges the two files, so what was replaced can be looked at: if another
/// program wrote it at the last moment, it goes back.
#[cfg(target_os = "linux")]
fn swap(tmp: TempPath, path: &Path, was: Holds, _: File, _: u32) -> Attempt {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    extern "C" {
        fn renameat2(from_dir: i32, from: *const std::ffi::c_char, to_dir: i32, to: *const std::ffi::c_char, flags: u32) -> i32;
    }
    const HERE: i32 = -100;
    const EXCHANGE: u32 = 2;
    let name = |p: &Path| CString::new(p.as_os_str().as_bytes());
    let (Ok(from), Ok(to)) = (name(&tmp), name(path)) else { return persist(tmp, path) };
    let exchange = || unsafe { renameat2(HERE, from.as_ptr(), HERE, to.as_ptr(), EXCHANGE) == 0 };
    if !exchange() {
        // Not on this drive, or the file is gone: that is for `persist`.
        return persist(tmp, path);
    }
    let held = Holds::now(&tmp);
    if held.as_ref().is_ok_and(|now| *now == was || *now == Holds::Nothing) {
        return Attempt::Done;
    }
    if !exchange() {
        return match tmp.keep() {
            Ok(old) => Attempt::Failed(TempPath::from_path(old.with_extension("new")), aside(path, &old)),
            Err(e) => Attempt::Failed(e.path, e.error),
        };
    }
    match held {
        Ok(_) => Attempt::Changed,
        Err(e) => Attempt::Failed(tmp, e),
    }
}
#[cfg(not(any(windows, target_os = "linux")))]
fn swap(tmp: TempPath, path: &Path, _: Holds, _: File, _: u32) -> Attempt {
    persist(tmp, path)
}
