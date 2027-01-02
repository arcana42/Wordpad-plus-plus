//! Clipboard with formatting. Within Wordpad++ the exact document fragment
//! is kept; other applications receive RTF and plain text, and RTF, pictures
//! or text from them can be pasted here.
use crate::odt::Text;
use gtk::{gdk, gio, glib, prelude::*};
use std::cell::RefCell;

const MIME: &str = "application/x-wordpad-plus-plus";

thread_local! {
    static LOCAL: RefCell<Option<(u64, Text)>> = const { RefCell::new(None) };
}

pub enum Pasted {
    Text(String),
    Rich(Text),
    Picture(Vec<u8>),
}

/// False if the clipboard didn't take it.
pub fn put(widget: &impl IsA<gtk::Widget>, doc: Text, text: String, picture: Option<gdk::Texture>) -> bool {
    let token = glib::random_int() as u64 ^ (std::process::id() as u64) << 32;
    let rtf = super::rtf::encode(&doc);
    LOCAL.with(|l| l.replace(Some((token, doc))));
    let mut providers = vec![
        gdk::ContentProvider::for_bytes(MIME, &glib::Bytes::from_owned(token.to_le_bytes())),
        gdk::ContentProvider::for_bytes("text/rtf", &glib::Bytes::from_owned(rtf)),
    ];
    // A picture copied on its own pastes as a picture elsewhere.
    if let Some(t) = picture {
        providers.push(gdk::ContentProvider::for_value(&t.to_value()));
    }
    providers.push(gdk::ContentProvider::for_value(&text.to_value()));
    let union = gdk::ContentProvider::new_union(&providers);
    widget.clipboard().set_content(Some(&union)).is_ok()
}

async fn read_all(cb: &gdk::Clipboard, mime: &str) -> Option<Vec<u8>> {
    let (stream, _) = cb
        .read_future(&[mime], glib::Priority::DEFAULT)
        .await
        .ok()?;
    let mut out = Vec::new();
    loop {
        let bytes = stream
            .read_bytes_future(65536, glib::Priority::DEFAULT)
            .await
            .ok()?;
        if bytes.is_empty() {
            break;
        }
        out.extend_from_slice(&bytes);
        if out.len() > 64 * 1024 * 1024 {
            return None;
        }
    }
    Some(out)
}

pub fn get(widget: &impl IsA<gtk::Widget>, plain: bool, done: impl FnOnce(Pasted) + 'static) {
    let cb = widget.clipboard();
    glib::spawn_future_local(async move {
        let formats = cb.formats();
        if !plain && formats.contain_mime_type(MIME) {
            if let Some(token) = read_all(&cb, MIME).await {
                let doc = LOCAL.with(|l| {
                    l.borrow()
                        .as_ref()
                        .filter(|(t, _)| token == t.to_le_bytes())
                        .map(|(_, d)| d.clone())
                });
                if let Some(doc) = doc {
                    return done(Pasted::Rich(doc));
                }
            }
        }
        if !plain && formats.contain_mime_type("text/rtf") {
            if let Some(doc) = read_all(&cb, "text/rtf")
                .await
                .and_then(|b| super::rtf::decode(&b).ok())
            {
                return done(Pasted::Rich(doc));
            }
        }
        if !plain
            && !formats.contains_type(glib::Type::STRING)
            && formats.contains_type(gdk::Texture::static_type())
        {
            if let Ok(Some(texture)) = cb.read_texture_future().await {
                return done(Pasted::Picture(texture.save_to_png_bytes().to_vec()));
            }
        }
        if let Ok(Some(text)) = cb.read_text_future().await {
            done(Pasted::Text(text.to_string()));
        }
    });
    let _ = gio::Cancellable::NONE;
}
