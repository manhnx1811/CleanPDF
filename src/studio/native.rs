//! Windows dialogs and printing. All unsafe code of the program lives here and in `main`.
use crate::pdf::page::Rgb;
use anyhow::{Result, ensure};
use mupdf::Pixmap;
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawWindowHandle,
    Win32WindowHandle, WindowHandle,
};
use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
use std::{mem::size_of, num::NonZeroIsize, ptr::null};
use windows_sys::Win32::{
    Foundation::{GlobalFree, HWND},
    Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteDC, GetDeviceCaps, HALFTONE,
        HDC, HORZRES, SRCCOPY, SetStretchBltMode, StretchDIBits, VERTRES,
    },
    Storage::Xps::{AbortDoc, DOCINFOW, EndDoc, EndPage, StartDocW, StartPage},
    UI::{
        Controls::Dialogs::{
            CC_ANYCOLOR, CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW, ChooseColorW, PD_ALLPAGES,
            PD_NOSELECTION, PD_PAGENUMS, PD_RETURNDC, PD_USEDEVMODECOPIESANDCOLLATE, PRINTDLGW,
            PrintDlgW,
        },
        Input::KeyboardAndMouse::GetActiveWindow,
    },
};

/// The Studio window, so dialogs stay in front of it.
struct Owner(HWND);
impl Owner {
    fn current() -> Self {
        // SAFETY: no arguments. Returns null when this thread has no active window.
        Self(unsafe { GetActiveWindow() })
    }
}
impl HasWindowHandle for Owner {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let handle = NonZeroIsize::new(self.0 as isize).ok_or(HandleError::Unavailable)?;
        // SAFETY: the window belongs to this thread, which is blocked while a dialog is open.
        Ok(unsafe {
            WindowHandle::borrow_raw(RawWindowHandle::Win32(Win32WindowHandle::new(handle)))
        })
    }
}
impl HasDisplayHandle for Owner {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Ok(DisplayHandle::windows())
    }
}

pub fn file_dialog(title: &str) -> FileDialog {
    FileDialog::new()
        .set_title(title)
        .set_parent(&Owner::current())
}
fn message(title: &str, text: &str, level: MessageLevel) -> MessageDialog {
    MessageDialog::new()
        .set_title(title)
        .set_description(text)
        .set_level(level)
        .set_parent(&Owner::current())
}
pub fn inform(text: &str) {
    message("CleanPDF", text, MessageLevel::Info).show();
}
pub fn warn(title: &str, text: &str) {
    message(title, text, MessageLevel::Warning).show();
}
pub fn confirm(text: &str) -> bool {
    message("CleanPDF", text, MessageLevel::Warning)
        .set_buttons(MessageButtons::YesNo)
        .show()
        == MessageDialogResult::Yes
}

pub fn pick_color(start: Rgb) -> Option<Rgb> {
    let mut custom = [0x00ff_ffff_u32; 16];
    let mut request = CHOOSECOLORW {
        lStructSize: size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: Owner::current().0,
        rgbResult: u32::from_le_bytes([start[0], start[1], start[2], 0]),
        lpCustColors: custom.as_mut_ptr(),
        Flags: CC_RGBINIT | CC_FULLOPEN | CC_ANYCOLOR,
        // SAFETY: every other field of this plain C struct accepts zero.
        ..unsafe { std::mem::zeroed() }
    };
    // SAFETY: `request` and `custom` outlive the call.
    let chosen = unsafe { ChooseColorW(&mut request) } != 0;
    let [r, g, b, _] = request.rgbResult.to_le_bytes();
    chosen.then_some([r, g, b])
}

/// A printer chosen by the user, with one print job open.
pub struct Printer {
    dc: HDC,
    open: bool,
    /// One-based, inclusive.
    pub pages: (usize, usize),
}

impl Printer {
    /// Shows the print dialog. `None` means the user cancelled.
    pub fn choose(name: &str, pages: usize) -> Result<Option<Self>> {
        let last = u16::try_from(pages).unwrap_or(u16::MAX);
        let mut request = PRINTDLGW {
            lStructSize: size_of::<PRINTDLGW>() as u32,
            hwndOwner: Owner::current().0,
            Flags: PD_RETURNDC | PD_ALLPAGES | PD_NOSELECTION | PD_USEDEVMODECOPIESANDCOLLATE,
            nFromPage: 1,
            nToPage: last,
            nMinPage: 1,
            nMaxPage: last,
            nCopies: 1,
            // SAFETY: every other field of this plain C struct accepts zero.
            ..unsafe { std::mem::zeroed() }
        };
        // SAFETY: `request` outlives the call. The two memory handles are ours to free.
        let chosen = unsafe {
            let chosen = PrintDlgW(&mut request) != 0;
            for handle in [request.hDevMode, request.hDevNames] {
                if !handle.is_null() {
                    GlobalFree(handle);
                }
            }
            chosen
        };
        if !chosen {
            return Ok(None);
        }
        ensure!(!request.hDC.is_null(), "The printer is unavailable.");
        let mut printer = Self {
            dc: request.hDC,
            open: false,
            pages: (1, pages),
        };
        if request.Flags & PD_PAGENUMS != 0 {
            let (a, b) = (usize::from(request.nFromPage), usize::from(request.nToPage));
            printer.pages = (a.min(b).max(1), a.max(b).min(pages));
        }
        let title: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let info = DOCINFOW {
            cbSize: size_of::<DOCINFOW>() as i32,
            lpszDocName: title.as_ptr(),
            lpszOutput: null(),
            lpszDatatype: null(),
            fwType: 0,
        };
        // SAFETY: the device context is valid and `title` outlives the call.
        ensure!(
            unsafe { StartDocW(printer.dc, &info) } > 0,
            "Could not start printing."
        );
        printer.open = true;
        Ok(Some(printer))
    }

    /// Prints one page, centred and as large as the paper allows.
    pub fn page(&mut self, image: &Pixmap) -> Result<()> {
        let (w, h) = (image.width() as i32, image.height() as i32);
        // GDI wants blue first and rows padded to four bytes.
        let row = (w as usize * 3).next_multiple_of(4);
        let mut bits = vec![255_u8; row * h as usize];
        let stride = image.stride() as usize;
        for (to, from) in bits
            .chunks_exact_mut(row)
            .zip(image.samples().chunks(stride))
        {
            let pixels = to
                .as_chunks_mut::<3>()
                .0
                .iter_mut()
                .zip(from.as_chunks::<3>().0);
            for (t, [r, g, b]) in pixels {
                *t = [*b, *g, *r];
            }
        }
        // SAFETY: an all-zero BITMAPINFO is valid, and its header is filled in below.
        let mut info: BITMAPINFO = unsafe { std::mem::zeroed() };
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 24,
            biCompression: BI_RGB,
            ..info.bmiHeader
        };
        // SAFETY: the device context is open and `bits` holds `h` full rows.
        let drawn = unsafe {
            let (pw, ph) = (
                GetDeviceCaps(self.dc, HORZRES as i32),
                GetDeviceCaps(self.dc, VERTRES as i32),
            );
            let scale = (pw as f32 / w as f32).min(ph as f32 / h as f32);
            let (tw, th) = ((w as f32 * scale) as i32, (h as f32 * scale) as i32);
            ensure!(StartPage(self.dc) > 0, "Could not print this page.");
            SetStretchBltMode(self.dc, HALFTONE);
            let lines = StretchDIBits(
                self.dc,
                (pw - tw) / 2,
                (ph - th) / 2,
                tw,
                th,
                0,
                0,
                w,
                h,
                bits.as_ptr().cast(),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
            EndPage(self.dc) > 0 && lines != 0
        };
        ensure!(drawn, "Could not print this page.");
        Ok(())
    }

    pub fn finish(mut self) -> Result<()> {
        self.open = false;
        // SAFETY: the job was started in `choose`.
        ensure!(unsafe { EndDoc(self.dc) } > 0, "Could not finish printing.");
        Ok(())
    }
}

impl Drop for Printer {
    fn drop(&mut self) {
        // SAFETY: we own the device context. An unfinished job is cancelled first.
        unsafe {
            if self.open {
                AbortDoc(self.dc);
            }
            DeleteDC(self.dc);
        }
    }
}
