#![allow(
    unsafe_code,
    reason = "a window, preview handlers and pictures of what they draw need FFI"
)]

//! Windows: a preview handler draws a document into a window that nobody sees, and pictures of the
//! window are told.
//!
//! The window is in a place that no screen shows, never comes to the front and takes no keys. The
//! handler itself runs in a process of the system's (`prevhost.exe`) or of its own.

use std::ffi::{OsStr, c_void};
use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, COLOR_WINDOW, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetSysColorBrush, HBITMAP, HDC, HGDIOBJ,
    MapWindowPoints, SelectObject,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER, CLSIDFromString, CoCreateInstance, STGM_READ,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::PropertiesSystem::{IInitializeWithFile, IInitializeWithStream};
use windows::Win32::UI::Shell::{
    IInitializeWithItem, IPreviewHandler, IShellItem, SHCreateItemFromParsingName,
    SHCreateMemStream,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CWP_SKIPINVISIBLE, ChildWindowFromPointEx, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, GetClientRect, GetSystemMetrics, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PM_NOREMOVE, PM_REMOVE, PW_RENDERFULLCONTENT, PeekMessageW,
    PostMessageW, PostThreadMessageW, QS_ALLINPUT, RegisterClassExW, SM_CXVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOSIZE,
    SWP_NOZORDER, SetWindowPos, ShowWindow, TranslateMessage, WHEEL_DELTA, WM_DISPLAYCHANGE,
    WM_MOUSEWHEEL, WM_NULL, WNDCLASSEXW, WS_CLIPCHILDREN, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_POPUP,
};
use windows::core::{HSTRING, Interface, PCWSTR, w};

use super::pace::Pace;
use super::{Document, Order, Size, Turn};
use crate::shell::enter_apartment;
use crate::thumbs::Thumb;
use crate::win_util::wide;

/// The class of the window.
const CLASS: PCWSTR = w!("rf-platform-document");
/// How long after the last change of the size the document gets it.
const SETTLES: Duration = Duration::from_millis(150);
/// How far right of every screen the window is.
const APART: i32 = 200;
/// How far a step of the wheel goes, in pixels of a screen that is not scaled: three lines.
const STEP: u32 = 48;
/// The most steps one message tells, and how many it takes from one end of a document to the other.
const MOST_STEPS: i32 = 240;
const WHOLE: i32 = MOST_STEPS * 8;

/// Wakes the thread that shows the document.
#[derive(Clone, Copy, Debug)]
pub(super) struct Waker(u32);

impl Waker {
    /// Of the calling thread.
    pub(super) fn new() -> Waker {
        let mut message = MSG::default();
        // SAFETY: a look at this thread's own messages, which gives it a queue; `message` is live.
        let _ = unsafe { PeekMessageW(&raw mut message, None, 0, 0, PM_NOREMOVE) };
        // SAFETY: it has no preconditions.
        Waker(unsafe { GetCurrentThreadId() })
    }

    pub(super) fn wake(self) {
        // It may have ended.
        // SAFETY: a number of a thread and a message that says nothing.
        let _ = unsafe { PostThreadMessageW(self.0, WM_NULL, WPARAM(0), LPARAM(0)) };
    }
}

pub(super) fn show(
    document: &Document,
    orders: &Receiver<Order>,
    on_picture: &mut dyn FnMut(&Thumb) -> io::Result<()>,
) -> io::Result<()> {
    let _com = enter_apartment()?;
    let window = Window::new(document.size)?;
    let mut canvas = Canvas::new(document.size)?;
    let shown = Shown::new(document, &window)?;
    let mut pace = Pace::new(Instant::now());
    // The last size that was asked for, and since when: while an edge is dragged there are many.
    let mut wanted: Option<(Size, Instant)> = None;
    loop {
        handle_messages();
        loop {
            match orders.try_recv() {
                Ok(Order::Turn(turn)) => {
                    window.turn(turn);
                    pace.turned(Instant::now());
                }
                Ok(Order::Size(size)) => wanted = Some((size, Instant::now() + SETTLES)),
                Ok(Order::End) | Err(TryRecvError::Disconnected) => return Ok(()),
                Err(TryRecvError::Empty) => break,
            }
        }
        if let Some((size, _)) = wanted.take_if(|(_, due)| *due <= Instant::now()) {
            window.resize(size)?;
            canvas = Canvas::new(size)?;
            shown.fill(size)?;
            pace.resized(Instant::now());
        }
        if pace.wait(Instant::now()).is_zero() {
            let picture = canvas.picture_of(&window)?;
            if pace.is_wiped(&picture) {
                shown.is_there()?;
            }
            if let Some(news) = pace.saw(picture, Instant::now()) {
                on_picture(news)?;
            }
        }
        let now = Instant::now();
        let settles = wanted.map(|(_, due)| due.saturating_duration_since(now));
        let look = pace.wait(now);
        wait(settles.map_or(look, |settles| settles.min(look)));
    }
}

/// Handles the messages that wait: those of the window, and what COM tells this thread.
fn handle_messages() {
    let mut message = MSG::default();
    // SAFETY: the messages of this thread, written to a live variable and handled as they come.
    unsafe {
        while PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&raw const message);
            DispatchMessageW(&raw const message);
        }
    }
}

/// Waits for a message, `latest` at most.
fn wait(latest: Duration) {
    let latest = u32::try_from(latest.as_millis()).unwrap_or(u32::MAX);
    // SAFETY: it waits for no handles, only for messages.
    unsafe { MsgWaitForMultipleObjectsEx(None, latest, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
}

fn rect(size: Size) -> RECT {
    RECT {
        left: 0,
        top: 0,
        right: i32::from(size.width()),
        bottom: i32::from(size.height()),
    }
}

/// The window that the handler draws in.
struct Window(HWND);

impl Window {
    fn new(size: Size) -> io::Result<Window> {
        // SAFETY: the handle of the program itself, which stays loaded.
        let program = unsafe { GetModuleHandleW(None) }?;
        let class = WNDCLASSEXW {
            cbSize: u32::try_from(size_of::<WNDCLASSEXW>()).unwrap_or(0),
            lpfnWndProc: Some(procedure),
            hInstance: program.into(),
            // SAFETY: a brush of the system's, which nobody deletes.
            hbrBackground: unsafe { GetSysColorBrush(COLOR_WINDOW) },
            lpszClassName: CLASS,
            ..WNDCLASSEXW::default()
        };
        // SAFETY: the class names a procedure of this program and a constant, both of which outlive
        // it. A second try fails, and the window is made of the first.
        unsafe { RegisterClassExW(&raw const class) };
        let (left, top) = nowhere();
        // SAFETY: a window of the class above, which this thread owns; the call keeps nothing.
        let window = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                CLASS,
                PCWSTR::null(),
                WS_POPUP | WS_CLIPCHILDREN,
                left,
                top,
                i32::from(size.width()),
                i32::from(size.height()),
                None,
                None,
                Some(program.into()),
                None,
            )
        }?;
        // The system draws only windows that show. SAFETY: the window made above.
        let _ = unsafe { ShowWindow(window, SW_SHOWNOACTIVATE) };
        Ok(Window(window))
    }

    fn resize(&self, size: Size) -> io::Result<()> {
        let (left, top) = nowhere();
        let (width, height) = (i32::from(size.width()), i32::from(size.height()));
        // SAFETY: the window of this struct, on the thread that owns it.
        unsafe {
            SetWindowPos(
                self.0,
                None,
                left,
                top,
                width,
                height,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
        }?;
        Ok(())
    }

    fn turn(&self, turn: Turn) {
        let mut area = RECT::default();
        // SAFETY: the window of this struct, and a live variable for its size.
        let _ = unsafe { GetClientRect(self.0, &raw mut area) };
        // SAFETY: the window of this struct.
        let dpi = unsafe { GetDpiForWindow(self.0) }.max(96);
        let step = i32::try_from(STEP * dpi / 96).unwrap_or(1);
        let mut steps = turn.steps((area.bottom / step - 1).max(1), WHOLE);
        while steps != 0 {
            let now = steps.clamp(-MOST_STEPS, MOST_STEPS);
            self.wheel(
                now,
                POINT {
                    x: area.right / 2,
                    y: area.bottom / 2,
                },
            );
            steps -= now;
        }
    }

    /// Turns the wheel by `steps`, down when they are more than 0, over the point `at`.
    fn wheel(&self, steps: i32, at: POINT) {
        let mut target = self.0;
        let mut inside = at;
        // The window that is under the point: the handler's, or one in it.
        loop {
            // SAFETY: a window and a point in it.
            let child = unsafe { ChildWindowFromPointEx(target, inside, CWP_SKIPINVISIBLE) };
            if child.is_invalid() || child == target {
                break;
            }
            // SAFETY: two windows, and one live point that is changed.
            unsafe {
                MapWindowPoints(Some(target), Some(child), std::slice::from_mut(&mut inside))
            };
            target = child;
        }
        // SAFETY: a window and the screen, and one live point that is changed.
        unsafe { MapWindowPoints(Some(target), None, std::slice::from_mut(&mut inside)) };
        let turned = i16::try_from(-steps * i32::try_from(WHEEL_DELTA).unwrap_or(120));
        let wheel = usize::from(turned.unwrap_or(0).cast_unsigned()) << 16;
        // A place on the screen is told in 16 bits each way, down first.
        let half = |place| i16::try_from(place).unwrap_or(0).cast_unsigned();
        let place = (u32::from(half(inside.y)) << 16) | u32::from(half(inside.x));
        let place = LPARAM(isize::try_from(place).unwrap_or(0));
        // SAFETY: a message with two numbers; the window may be another program's, or gone.
        let _ = unsafe { PostMessageW(Some(target), WM_MOUSEWHEEL, WPARAM(wheel), place) };
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: the window this made on this thread (an `HWND` is not `Send`).
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

/// A place right of every screen.
fn nowhere() -> (i32, i32) {
    // SAFETY: they have no preconditions.
    let (left, width, top) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
        )
    };
    (left + width + APART, top)
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_DISPLAYCHANGE {
        let (left, top) = nowhere();
        // A screen may have come where it was.
        // SAFETY: the window whose procedure this is, on its thread.
        let _ = unsafe {
            SetWindowPos(
                window,
                None,
                left,
                top,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSIZE,
            )
        };
    }
    // SAFETY: the message as the system gave it.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

/// Where the pictures of the window are drawn.
struct Canvas {
    context: HDC,
    bitmap: HBITMAP,
    /// What was in the context before the bitmap.
    before: HGDIOBJ,
    pixels: *const u8,
    size: Size,
}

impl Canvas {
    fn new(size: Size) -> io::Result<Canvas> {
        // SAFETY: a context like the screen's.
        let context = unsafe { CreateCompatibleDC(None) };
        if context.is_invalid() {
            return Err(io::Error::other("no device context"));
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: u32::try_from(size_of::<BITMAPINFOHEADER>()).unwrap_or(0),
                biWidth: i32::from(size.width()),
                // From the top.
                biHeight: -i32::from(size.height()),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..BITMAPINFOHEADER::default()
            },
            ..BITMAPINFO::default()
        };
        let mut pixels: *mut c_void = std::ptr::null_mut();
        // SAFETY: a live description, and a live variable for where the pixels are.
        let made = unsafe {
            CreateDIBSection(
                Some(context),
                &raw const info,
                DIB_RGB_COLORS,
                &raw mut pixels,
                None,
                0,
            )
        };
        let bitmap = match made {
            Ok(bitmap) if !pixels.is_null() => bitmap,
            _ => {
                // SAFETY: the context made above, which nothing uses.
                let _ = unsafe { DeleteDC(context) };
                return Err(io::Error::other("no bitmap"));
            }
        };
        // SAFETY: both were made above and are live.
        let before = unsafe { SelectObject(context, bitmap.into()) };
        Ok(Canvas {
            context,
            bitmap,
            before,
            pixels: pixels.cast_const().cast(),
            size,
        })
    }

    fn picture_of(&mut self, window: &Window) -> io::Result<Thumb> {
        // With what other programs drew in it, by whatever means.
        let all = PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT);
        // SAFETY: a live window of this thread, and the context of this struct.
        if !unsafe { PrintWindow(window.0, self.context, all) }.as_bool() {
            return Err(io::Error::other("the window could not be drawn"));
        }
        // SAFETY: it has no preconditions; what was drawn is in the bitmap after it.
        let _ = unsafe { GdiFlush() };
        let (width, height) = (u32::from(self.size.width()), u32::from(self.size.height()));
        let bytes = usize::from(self.size.width()) * usize::from(self.size.height()) * 4;
        // SAFETY: the bitmap has 4 bytes for each of its pixels, without anything between its rows,
        // lives as long as this struct, and nothing draws in it now.
        let bgra = unsafe { std::slice::from_raw_parts(self.pixels, bytes) };
        let pixels = bgra.as_chunks::<4>().0.iter();
        Ok(Thumb {
            width,
            height,
            // What the last byte says is no transparency of a window's.
            rgba: pixels
                .flat_map(|&[blue, green, red, _]| [red, green, blue, 255])
                .collect(),
        })
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: what `new` made, given back in the other order; nothing uses it any more.
        unsafe {
            SelectObject(self.context, self.before);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.context);
        }
    }
}

/// A handler that has the document.
struct Shown(IPreviewHandler);

impl Shown {
    fn new(document: &Document, window: &Window) -> io::Result<Shown> {
        let class = HSTRING::from(document.handler.class());
        // SAFETY: a string that ends in 0 and outlives the call.
        let class = unsafe { CLSIDFromString(&class) }?;
        // Most run in a process of the system's. One that does not is no worse off here, where nothing
        // but the document is.
        // SAFETY: a live class, and nobody that holds what is made.
        let apart = unsafe { CoCreateInstance(&raw const class, None, CLSCTX_LOCAL_SERVER) };
        let handler: IPreviewHandler = match apart {
            Ok(handler) => handler,
            // SAFETY: as above.
            Err(_) => unsafe { CoCreateInstance(&raw const class, None, CLSCTX_INPROC_SERVER) }?,
        };
        give(&handler, document)?;
        let shown = Shown(handler);
        let area = rect(document.size);
        // SAFETY: a live handler, which has its document, and a live window and size.
        unsafe {
            shown.0.SetWindow(window.0, &raw const area).map_err(told)?;
            shown.0.DoPreview().map_err(told)?;
        }
        Ok(shown)
    }

    fn fill(&self, size: Size) -> io::Result<()> {
        let area = rect(size);
        // SAFETY: a live handler and size.
        unsafe { self.0.SetRect(&raw const area) }.map_err(told)
    }

    /// An error when the program of the handler has ended.
    fn is_there(&self) -> io::Result<()> {
        // SAFETY: a question to a live handler.
        match unsafe { self.0.QueryFocus() }.map_err(told) {
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Err(error),
            _ => Ok(()),
        }
    }
}

/// What a handler answers with, told apart from its program having ended under the question
/// ([`io::ErrorKind::BrokenPipe`]).
fn told(error: windows::core::Error) -> io::Error {
    /// `RPC_E_DISCONNECTED`, `RPC_E_SERVERFAULT`, `CO_E_OBJNOTCONNECTED`, `RPC_S_SERVER_UNAVAILABLE`
    /// and `RPC_S_CALL_FAILED`.
    const GONE: [u32; 5] = [
        0x8001_0108,
        0x8001_0105,
        0x8004_01FD,
        0x8007_06BA,
        0x8007_06BE,
    ];
    if GONE.contains(&error.code().0.cast_unsigned()) {
        return io::Error::new(io::ErrorKind::BrokenPipe, error);
    }
    error.into()
}

impl Drop for Shown {
    fn drop(&mut self) {
        // SAFETY: a live handler, which gives back the document and its window.
        let _ = unsafe { self.0.Unload() };
    }
}

/// Hands `document` to `handler` in the first way that it takes: its bytes, or a copy of the file.
fn give(handler: &IPreviewHandler, document: &Document) -> io::Result<()> {
    if let Ok(takes) = handler.cast::<IInitializeWithStream>() {
        // SAFETY: the bytes, which it copies.
        let stream = unsafe { SHCreateMemStream(Some(&document.bytes)) };
        // SAFETY: a live handler and stream.
        let given = stream.map(|stream| unsafe { takes.Initialize(&stream, STGM_READ.0) });
        if matches!(given, Some(Ok(()))) {
            return Ok(());
        }
    }
    let copy = wide(copy_of(document)?.as_os_str());
    let copy = PCWSTR(copy.as_ptr());
    if let Ok(takes) = handler.cast::<IInitializeWithFile>() {
        // SAFETY: a live handler, and a path that ends in 0 and outlives the call.
        if unsafe { takes.Initialize(copy, STGM_READ.0) }.is_ok() {
            return Ok(());
        }
    }
    let takes = handler.cast::<IInitializeWithItem>()?;
    // SAFETY: a path that ends in 0 and outlives the call, and a live handler.
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(copy, None)?;
        takes.Initialize(&item, STGM_READ.0)?;
    }
    Ok(())
}

/// A copy of the document under its own name, in the folder that whoever asked removes.
fn copy_of(document: &Document) -> io::Result<PathBuf> {
    let name = std::path::Path::new(&document.name).file_name();
    let copy = document.copies.join(name.unwrap_or(OsStr::new("document")));
    std::fs::create_dir_all(&document.copies)?;
    std::fs::write(&copy, &document.bytes)?;
    Ok(copy)
}
