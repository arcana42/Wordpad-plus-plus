use super::*;
use windows_sys::Win32::Storage::Xps::*;

// The Windows page setup and print dialogs share the same movable handles.
// Take them out of the cells while Windows can reallocate them.
#[derive(Default)]
pub struct Preferences {
    mode: Cell<HGLOBAL>,
    names: Cell<HGLOBAL>,
    margins: Cell<Option<RECT>>,
}
impl Drop for Preferences {
    fn drop(&mut self) {
        unsafe {
            GlobalFree(self.mode.take());
            GlobalFree(self.names.take());
        }
    }
}
impl Preferences {
    fn margins(&self) -> RECT {
        self.margins.get().unwrap_or(RECT {
            left: 1000,
            top: 1000,
            right: 1000,
            bottom: 1000,
        })
    }
    pub unsafe fn setup(&self, app: &App) {
        let mut d: PAGESETUPDLGW = zeroed();
        d.lStructSize = size_of::<PAGESETUPDLGW>() as _;
        d.hwndOwner = app.hwnd;
        d.hDevMode = self.mode.take();
        d.hDevNames = self.names.take();
        d.Flags = PSD_MARGINS | PSD_INTHOUSANDTHSOFINCHES;
        d.rtMargin = self.margins();
        let ok = PageSetupDlgW(&mut d);
        self.mode.set(d.hDevMode);
        self.names.set(d.hDevNames);
        if ok != 0 {
            self.margins.set(Some(d.rtMargin));
        } else if CommDlgExtendedError() != 0 {
            app.message(
                "Page setup could not open. Check your printer settings.",
                MB_ICONWARNING,
            );
        }
    }
}
fn print_area(page: RECT, margins: RECT) -> Option<RECT> {
    let twips = |v: i32| (v.clamp(0, 100000) * 1440 + 500) / 1000;
    let area = RECT {
        left: page.left + twips(margins.left),
        top: page.top + twips(margins.top),
        right: page.right - twips(margins.right),
        bottom: page.bottom - twips(margins.bottom),
    };
    (area.right > area.left && area.bottom > area.top).then_some(area)
}

#[repr(C)]
struct FormatRange {
    dc: HDC,
    target: HDC,
    area: RECT,
    page: RECT,
    first: i32,
    last: i32,
}

pub unsafe fn print(app: &App, editor: Editor, name: &str) -> files::Result<()> {
    let hwnd = app.hwnd;
    let advanced = {
        let objects = app.objects.borrow();
        app.in_notebook()
            || objects.paper.is_some()
            || objects.margins.is_some()
            || objects.columns.is_some()
            || !objects.entries.is_empty()
    };
    let mut rendered = if advanced {
        let Content::Document(doc) = app.capture("pdf")? else {
            unreachable!()
        };
        let mut canvas = pages::Canvas::new()?;
        let list = pages::paginate(&mut canvas, &doc)?;
        Some((canvas, list))
    } else {
        None
    };
    let mut dialog: PRINTDLGW = zeroed();
    dialog.lStructSize = size_of::<PRINTDLGW>() as _;
    dialog.hwndOwner = hwnd;
    dialog.Flags = PD_RETURNDC | PD_NOPAGENUMS | PD_NOSELECTION | PD_USEDEVMODECOPIESANDCOLLATE;
    dialog.nCopies = 1;
    dialog.hDevMode = app.printer.mode.take();
    dialog.hDevNames = app.printer.names.take();
    let ok = PrintDlgW(&mut dialog);
    app.printer.mode.set(dialog.hDevMode);
    app.printer.names.set(dialog.hDevNames);
    if ok == 0 {
        if CommDlgExtendedError() != 0 {
            return Err("Printing is unavailable. Check your printer settings.".into());
        }
        return Ok(());
    }
    let dc = dialog.hDC;
    let title = wide(name);
    let info = DOCINFOW {
        cbSize: size_of::<DOCINFOW>() as _,
        lpszDocName: title.as_ptr(),
        ..zeroed()
    };
    let cap = |i| GetDeviceCaps(dc, i as i32);
    let x = |v| v * 1440 / cap(LOGPIXELSX);
    let y = |v| v * 1440 / cap(LOGPIXELSY);
    let page = RECT {
        left: -x(cap(PHYSICALOFFSETX)),
        top: -y(cap(PHYSICALOFFSETY)),
        right: x(cap(PHYSICALWIDTH) - cap(PHYSICALOFFSETX)),
        bottom: y(cap(PHYSICALHEIGHT) - cap(PHYSICALOFFSETY)),
    };
    let Some(area) = print_area(page, app.printer.margins()) else {
        DeleteDC(dc);
        return Err(
            "The margins leave no space on this paper. Open Print page setup to reduce them."
                .into(),
        );
    };
    let mut range = FormatRange {
        dc,
        target: dc,
        area,
        page,
        first: 0,
        last: -1,
    };
    let mut success = StartDocW(dc, &info) > 0;
    if let Some((canvas, list)) = &mut rendered {
        let mut info: BITMAPINFO = zeroed();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as _;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 24;
        // Preserve the preview aspect ratio when fitting a composed page.
        let mut bounds = RECT {
            left: 0,
            top: 0,
            right: cap(HORZRES),
            bottom: cap(VERTRES),
        };
        if app.printer.margins.get().is_some() {
            let dots = |v: i32, dpi: i32| (v as i64 * dpi as i64 / 1440) as i32;
            bounds.left = dots(area.left, cap(LOGPIXELSX)).max(0);
            bounds.top = dots(area.top, cap(LOGPIXELSY)).max(0);
            bounds.right = bounds.right.min(dots(area.right, cap(LOGPIXELSX)));
            bounds.bottom = bounds.bottom.min(dots(area.bottom, cap(LOGPIXELSY)));
        }
        for page in list {
            let (w, h) = page.size;
            info.bmiHeader.biWidth = w;
            info.bmiHeader.biHeight = -h;
            let height = (bounds.bottom - bounds.top).min((bounds.right - bounds.left) * h / w);
            let width = height * w / h;
            if !success || canvas.render(page).is_err() || StartPage(dc) <= 0 {
                success = false;
                break;
            }
            let lines = StretchDIBits(
                dc,
                (bounds.left + bounds.right - width) / 2,
                (bounds.top + bounds.bottom - height) / 2,
                width,
                height,
                0,
                0,
                w,
                h,
                canvas.pixels().as_ptr().cast(),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
            success = lines != 0 && lines != -1 && EndPage(dc) > 0;
        }
    } else {
        // EM_EXGETSEL after selecting all would disturb the user's selection. EM_GETTEXTLENGTHEX
        // counts internal UTF-16 positions without expanding paragraph breaks.
        let length = editor.msg(WM_USER + 95, ptr(&[8u32, 1200]) as usize, 0) as i32;
        while success && range.first < length {
            if StartPage(dc) <= 0 {
                success = false;
                break;
            }
            let end = editor.msg(WM_USER + 57, 1, mut_ptr(&mut range)) as i32;
            success = EndPage(dc) > 0 && end > range.first;
            range.first = end;
        }
        editor.msg(WM_USER + 57, 0, 0);
    }
    if success {
        success = EndDoc(dc) > 0;
    } else {
        AbortDoc(dc);
    }
    DeleteDC(dc);
    if success {
        Ok(())
    } else {
        Err("Printing was canceled or failed.".into())
    }
}
#[test]
fn printer_margins() {
    let pref = Preferences::default();
    let letter = RECT {
        left: 0,
        top: 0,
        right: 12240,
        bottom: 15840,
    };
    let area = print_area(letter, pref.margins()).unwrap();
    assert_eq!(
        (area.left, area.top, area.right, area.bottom),
        (1440, 1440, 10800, 14400)
    );
    assert!(print_area(
        letter,
        RECT {
            left: 8500,
            ..pref.margins()
        }
    )
    .is_none());
}
