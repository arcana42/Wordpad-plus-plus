//! Screen Clipping for the GTK frontend. The desktop takes the screenshot:
//! on macOS the system's own `screencapture` tool, and on Linux the
//! desktop's Screenshot portal, which lets the user pick the area.
use gtk::{gio, glib, prelude::*};
use std::{cell::RefCell, path::PathBuf, rc::Rc};

type Done = Box<dyn FnOnce(Result<Option<Vec<u8>>, String>)>;

/// The portal's request path for a connection's unique name and a token.
pub fn request_path(unique_name: &str, token: &str) -> String {
    format!(
        "/org/freedesktop/portal/desktop/request/{}/{token}",
        unique_name.trim_start_matches(':').replace('.', "_")
    )
}

/// Asks the desktop for a clipping of the screen. `done` gets the PNG, or
/// None if the user cancelled.
pub fn clip(done: impl FnOnce(Result<Option<Vec<u8>>, String>) + 'static) {
    let done: Done = Box::new(done);
    if cfg!(target_os = "macos") {
        return screencapture(done);
    }
    portal(done);
}

/// macOS: `screencapture -i` lets the user drag across an area, or press
/// Space for a window, and writes a PNG.
fn screencapture(done: Done) {
    let path = std::env::temp_dir().join(format!("wordpad-clip-{}.png", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let args = [std::ffi::OsStr::new("/usr/sbin/screencapture"), "-i".as_ref(), "-x".as_ref(), path.as_os_str()];
    let process = match gio::Subprocess::newv(&args, gio::SubprocessFlags::NONE) {
        Ok(p) => p,
        Err(e) => return done(Err(format!("Screen Clipping isn't available: {e}"))),
    };
    process.wait_async(gio::Cancellable::NONE, move |_| done(read_clipping(&path, true)));
}

/// Reads the clipping the desktop saved; nothing there means cancelled.
fn read_clipping(path: &std::path::Path, remove: bool) -> Result<Option<Vec<u8>>, String> {
    let data = match std::fs::read(path) {
        Ok(d) if !d.is_empty() => d,
        _ => return Ok(None),
    };
    if remove {
        let _ = std::fs::remove_file(path);
    }
    Ok(Some(data))
}

/// Linux: org.freedesktop.portal.Screenshot, interactive, so the desktop
/// shows its own area picker.
fn portal(done: Done) {
    let bus = match gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) {
        Ok(b) => b,
        Err(e) => return done(Err(format!("Screen Clipping needs the desktop's screenshot service: {e}"))),
    };
    let Some(name) = bus.unique_name() else {
        return done(Err("Screen Clipping needs the desktop's screenshot service.".into()));
    };
    let token = format!("wordpad{}", glib::random_int());
    let path = request_path(&name, &token);
    let done = Rc::new(RefCell::new(Some(done)));
    let finish = {
        let done = done.clone();
        move |r: Result<Option<Vec<u8>>, String>| {
            if let Some(f) = done.borrow_mut().take() {
                f(r)
            }
        }
    };
    let subscription: Rc<RefCell<Option<gio::SignalSubscriptionId>>> = Rc::default();
    #[allow(deprecated)]
    let id = bus.signal_subscribe(
        Some("org.freedesktop.portal.Desktop"),
        Some("org.freedesktop.portal.Request"),
        Some("Response"),
        Some(&path),
        None,
        gio::DBusSignalFlags::NONE,
        {
            let finish = finish.clone();
            let subscription = subscription.clone();
            move |bus, _, _, _, _, params| {
                #[allow(deprecated)]
                if let Some(id) = subscription.borrow_mut().take() {
                    bus.signal_unsubscribe(id);
                }
                let response = params.child_value(0).get::<u32>().unwrap_or(2);
                if response != 0 {
                    return finish(Ok(None));
                }
                let results = glib::VariantDict::new(Some(&params.child_value(1)));
                let file: Option<PathBuf> = results
                    .lookup::<String>("uri")
                    .ok()
                    .flatten()
                    .and_then(|uri| gio::File::for_uri(&uri).path());
                match file {
                    Some(p) => finish(read_clipping(&p, false)),
                    None => finish(Err("The desktop didn't return a screenshot.".into())),
                }
            }
        },
    );
    subscription.replace(Some(id));
    let options = glib::VariantDict::new(None);
    options.insert("handle_token", &token);
    options.insert("interactive", true);
    options.insert("modal", true);
    let params = glib::Variant::tuple_from_iter(["".to_variant(), options.end()]);
    let caller = bus.clone();
    caller.call(
        Some("org.freedesktop.portal.Desktop"),
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Screenshot",
        "Screenshot",
        Some(&params),
        None,
        gio::DBusCallFlags::NONE,
        -1,
        gio::Cancellable::NONE,
        move |r| {
            if let Err(e) = r {
                #[allow(deprecated)]
                if let Some(id) = subscription.borrow_mut().take() {
                    bus.signal_unsubscribe(id);
                }
                finish(Err(format!("Screen Clipping needs the desktop's screenshot service: {}", e.message())));
            }
        },
    );
}

#[test]
fn portal_request_paths() {
    assert_eq!(request_path(":1.42", "wordpad7"), "/org/freedesktop/portal/desktop/request/1_42/wordpad7");
    let dir = tempfile::tempdir().unwrap();
    let png = dir.path().join("clip.png");
    assert_eq!(read_clipping(&png, true).unwrap(), None, "no file: cancelled");
    std::fs::write(&png, b"\x89PNG").unwrap();
    assert_eq!(read_clipping(&png, true).unwrap().as_deref(), Some(&b"\x89PNG"[..]));
    assert!(!png.exists());
}
