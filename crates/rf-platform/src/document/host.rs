#![allow(
    unsafe_code,
    reason = "a window, preview handlers and pictures of what they draw need FFI"
)]

//! Windows: a preview handler draws a document into a window that nobody sees, and pictures of the
//! window are told.
//!
//! The window is in a place that no screen shows, never comes to the front and takes no keys. The
//! handler itself runs in a process of the system's (`prevhost.exe`, which may do little) or of its
//! own, never in this one: what is in a document would have all the rights of the user here.

use std::cell::Cell;
use std::ffi::{OsStr, c_void};
use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, COLOR_WINDOW, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, EnumDisplayMonitors, GdiFlush, GetSysColorBrush,
    HBITMAP, HDC, HGDIOBJ, HMONITOR, MapWindowPoints, SelectObject,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, CLSIDFromString, CoCreateInstance, STGM_READ,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, GetDpiForWindow,
    MDT_EFFECTIVE_DPI, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Shell::PropertiesSystem::{IInitializeWithFile, IInitializeWithStream};
use windows::Win32::UI::Shell::{
    IInitializeWithItem, IPreviewHandler, IShellItem, SHCreateItemFromParsingName,
    SHCreateMemStream,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CWP_SKIPINVISIBLE, ChildWindowFromPointEx, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, GA_PARENT, GWL_STYLE, GetAncestor, GetClientRect, GetScrollInfo,
    GetWindowLongPtrW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_NOREMOVE,
    PM_REMOVE, PW_RENDERFULLCONTENT, PeekMessageW, PostMessageW, PostThreadMessageW, QS_ALLINPUT,
    RegisterClassExW, SB_BOTTOM, SB_ENDSCROLL, SB_LINEDOWN, SB_LINEUP, SB_PAGEDOWN, SB_PAGEUP,
    SB_TOP, SB_VERT, SCROLLINFO, SIF_ALL, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOSIZE,
    SWP_NOZORDER, SetWindowPos, ShowWindow, TranslateMessage, WHEEL_DELTA, WM_DISPLAYCHANGE,
    WM_MOUSEWHEEL, WM_NULL, WM_VSCROLL, WNDCLASSEXW, WS_CLIPCHILDREN, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_POPUP, WS_VSCROLL,
};
use windows::core::{BOOL, HSTRING, Interface, PCWSTR, w};

use super::beside::{Area, Screen, place};
use super::pace::Pace;
use super::{Document, Order, Size, Turn};
use crate::shell::enter_apartment;
use crate::thumbs::Thumb;
use crate::win_util::wide;

/// The class of the window.
const CLASS: PCWSTR = w!("rf-platform-document");
/// How long after the last change of the size the document gets it.
const SETTLES: Duration = Duration::from_millis(150);
/// How far a step of the wheel goes, in pixels of a screen that is not scaled: three lines.
const STEP: u32 = 48;
/// The most steps one message tells, and how many it takes from one end of a document to the other.
const MOST_STEPS: i32 = 240;
const WHOLE: i32 = MOST_STEPS * 64;
/// How many lines a step is where a bar of the system's turns the document, and the most that one
/// order has the bar say.
const LINES_IN_A_STEP: i32 = 3;
const MOST_PULLS: usize = 300;
/// How many looks in a row may see nothing at all.
const MOST_MISSED: u32 = 10;

thread_local! {
    /// How large the window of this thread is, for the time when the screens change.
    static SIZE: Cell<Option<Size>> = const { Cell::new(None) };
}

pub(super) fn see_pixels() {
    // The app sees them so too, from its first window on. It fails when that is settled already.
    // SAFETY: a constant of the system's.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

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
    let mut missed = 0;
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
            match canvas.picture_of(&window) {
                Ok(picture) => {
                    missed = 0;
                    if pace.is_wiped(&picture) {
                        shown.is_there()?;
                    }
                    if let Some(news) = pace.saw(picture, Instant::now()) {
                        on_picture(news)?;
                    }
                }
                Err(_) if missed < MOST_MISSED => {
                    missed += 1;
                    shown.is_there()?;
                    pace.missed(Instant::now());
                }
                Err(error) => return Err(error),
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
        SIZE.set(Some(size));
        let (left, top) = place(&screens(), size);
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
        SIZE.set(Some(size));
        let (left, top) = place(&screens(), size);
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
        let middle = POINT {
            x: area.right / 2,
            y: area.bottom / 2,
        };
        let (target, at) = self.under(middle);
        match self.barred(target) {
            Some(barred) => pull(barred, turn),
            None => self.wheel(turn, area.bottom, target, at),
        }
    }

    /// The window that is under the point `at` of this one, the handler's or one in it, and where the
    /// point is in that.
    fn under(&self, at: POINT) -> (HWND, POINT) {
        let (mut target, mut inside) = (self.0, at);
        loop {
            // SAFETY: a window and a point in it.
            let child = unsafe { ChildWindowFromPointEx(target, inside, CWP_SKIPINVISIBLE) };
            if child.is_invalid() || child == target {
                return (target, inside);
            }
            // SAFETY: two windows, and one live point that is changed.
            unsafe {
                MapWindowPoints(Some(target), Some(child), std::slice::from_mut(&mut inside))
            };
            target = child;
        }
    }

    /// `inner`, or the first window around it within this one, that goes up and down by a bar of the
    /// system's. What the bar tells it is sure to turn it, while the wheel does nothing on a computer
    /// whose mouse has none.
    fn barred(&self, inner: HWND) -> Option<HWND> {
        let mut window = inner;
        while window != self.0 && !window.is_invalid() {
            if bar_of(window).is_some() {
                return Some(window);
            }
            // SAFETY: a question about a window, which may be gone.
            window = unsafe { GetAncestor(window, GA_PARENT) };
        }
        None
    }

    /// Turns the wheel over the point `at` of the window `target` as far as `turn` says, where a page
    /// is `height` pixels.
    fn wheel(&self, turn: Turn, height: i32, target: HWND, at: POINT) {
        // SAFETY: the window of this struct.
        let dpi = unsafe { GetDpiForWindow(self.0) }.max(96);
        let step = i32::try_from(STEP * dpi / 96).unwrap_or(1);
        let mut steps = turn.steps((height / step - 1).max(1), WHOLE);
        let mut on_screen = at;
        // SAFETY: a window and the screen, and one live point that is changed.
        unsafe { MapWindowPoints(Some(target), None, std::slice::from_mut(&mut on_screen)) };
        // A place on the screen is told in 16 bits each way, down first.
        let half = |place| i16::try_from(place).unwrap_or(0).cast_unsigned();
        let place = (u32::from(half(on_screen.y)) << 16) | u32::from(half(on_screen.x));
        let place = LPARAM(isize::try_from(place).unwrap_or(0));
        while steps != 0 {
            let now = steps.clamp(-MOST_STEPS, MOST_STEPS);
            let turned = i16::try_from(-now * i32::try_from(WHEEL_DELTA).unwrap_or(120));
            let wheel = usize::from(turned.unwrap_or(0).cast_unsigned()) << 16;
            // SAFETY: a message with two numbers; the window may be another program's, or gone.
            let _ = unsafe { PostMessageW(Some(target), WM_MOUSEWHEEL, WPARAM(wheel), place) };
            steps -= now;
        }
    }
}

/// The bar by which `window` goes up and down, when the system draws it one and there is more in the
/// window than shows.
fn bar_of(window: HWND) -> Option<SCROLLINFO> {
    // SAFETY: a question about a window, which may be gone.
    let style = unsafe { GetWindowLongPtrW(window, GWL_STYLE) };
    let has_one = isize::try_from(WS_VSCROLL.0).is_ok_and(|bar| style & bar != 0);
    let mut bar = SCROLLINFO {
        cbSize: u32::try_from(size_of::<SCROLLINFO>()).unwrap_or(0),
        fMask: SIF_ALL,
        ..SCROLLINFO::default()
    };
    // SAFETY: a question about a window, answered in a live variable that tells its size.
    let told = has_one && unsafe { GetScrollInfo(window, SB_VERT, &raw mut bar) }.is_ok();
    let all = i64::from(bar.nMax) - i64::from(bar.nMin);
    (told && all > i64::from(bar.nPage)).then_some(bar)
}

/// Tells `window` what its bar would when somebody turned it so.
fn pull(window: HWND, turn: Turn) {
    let either = |count: i32, down, up| (if count > 0 { down } else { up }, count.unsigned_abs());
    let (told, times) = match turn {
        Turn::Steps(steps) => either(
            steps.saturating_mul(LINES_IN_A_STEP),
            SB_LINEDOWN,
            SB_LINEUP,
        ),
        Turn::Pages(pages) => either(pages, SB_PAGEDOWN, SB_PAGEUP),
        Turn::Start => (SB_TOP, 1),
        Turn::End => (SB_BOTTOM, 1),
    };
    let times = usize::try_from(times).map_or(MOST_PULLS, |times| times.min(MOST_PULLS));
    for told in std::iter::repeat_n(told, times).chain([SB_ENDSCROLL]) {
        let told = WPARAM(usize::try_from(told.0).unwrap_or(0));
        // SAFETY: a message with a number; the window may be another program's, or gone.
        let _ = unsafe { PostMessageW(Some(window), WM_VSCROLL, told, LPARAM(0)) };
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: the window this made on this thread (an `HWND` is not `Send`).
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

/// The screens there are now.
fn screens() -> Vec<Screen> {
    let mut screens: Vec<Screen> = Vec::new();
    let list = LPARAM((&raw mut screens).expose_provenance().cast_signed());
    // SAFETY: the procedure below gets a list that lives until the call returns, and nothing else
    // uses it meanwhile.
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(note), list) };
    screens
}

/// Notes one screen in the list at `list`.
unsafe extern "system" fn note(screen: HMONITOR, _: HDC, area: *mut RECT, list: LPARAM) -> BOOL {
    let (mut dpi, mut down) = (96, 96);
    // SAFETY: the screen that the system tells of, and two live variables.
    let _ = unsafe { GetDpiForMonitor(screen, MDT_EFFECTIVE_DPI, &raw mut dpi, &raw mut down) };
    let list = std::ptr::with_exposed_provenance_mut::<Vec<Screen>>(list.0.cast_unsigned());
    // SAFETY: the list of `screens`, which waits for this call, and the edges of the screen, which
    // the system gives for as long as it takes.
    let (list, area) = unsafe { (&mut *list, *area) };
    list.push(Screen {
        area: Area {
            left: area.left,
            top: area.top,
            right: area.right,
            bottom: area.bottom,
        },
        dpi: u16::try_from(dpi).unwrap_or(96),
    });
    true.into()
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_DISPLAYCHANGE
        && let Some(size) = SIZE.get()
    {
        // A screen may have come where it was.
        let (left, top) = place(&screens(), size);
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
        // SAFETY: a live class, and nobody that holds what is made.
        let handler: IPreviewHandler =
            unsafe { CoCreateInstance(&raw const class, None, CLSCTX_LOCAL_SERVER) }?;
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

    /// Tells the handler how large its window is now. An error only when its program has ended:
    /// some take no other size, and what they drew shows.
    fn fill(&self, size: Size) -> io::Result<()> {
        let area = rect(size);
        // SAFETY: a live handler and size.
        unless_gone(unsafe { self.0.SetRect(&raw const area) }).map(|_| ())
    }

    /// An error when the program of the handler has ended.
    fn is_there(&self) -> io::Result<()> {
        // SAFETY: a question to a live handler.
        unless_gone(unsafe { self.0.QueryFocus() }).map(|_| ())
    }
}

/// What a handler gave, or nothing when it could not: an error is only that its program has ended.
fn unless_gone<T>(answer: windows::core::Result<T>) -> io::Result<Option<T>> {
    match answer.map_err(told) {
        Ok(given) => Ok(Some(given)),
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Err(error),
        Err(_) => Ok(None),
    }
}

/// What a handler answers with, told apart from its program having ended under the question
/// ([`io::ErrorKind::BrokenPipe`]).
fn told(error: windows::core::Error) -> io::Error {
    /// `RPC_E_DISCONNECTED`, `RPC_E_SERVERFAULT`, `RPC_E_SERVER_DIED`, `RPC_E_SERVER_DIED_DNE`,
    /// `CO_E_OBJNOTCONNECTED`, `RPC_S_SERVER_UNAVAILABLE` and `RPC_S_CALL_FAILED`.
    const GONE: [u32; 7] = [
        0x8001_0108,
        0x8001_0105,
        0x8001_0007,
        0x8001_0012,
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
/// One whose program ends over the document is asked for no other way.
fn give(handler: &IPreviewHandler, document: &Document) -> io::Result<()> {
    if let Some(takes) = unless_gone(handler.cast::<IInitializeWithStream>())? {
        // SAFETY: the bytes, which it copies.
        let stream = unsafe { SHCreateMemStream(Some(&document.bytes)) };
        if let Some(stream) = stream {
            // SAFETY: a live handler and stream.
            let given = unsafe { takes.Initialize(&stream, STGM_READ.0) };
            if unless_gone(given)?.is_some() {
                return Ok(());
            }
        }
    }
    let copy = wide(copy_of(document)?.as_os_str());
    let copy = PCWSTR(copy.as_ptr());
    if let Some(takes) = unless_gone(handler.cast::<IInitializeWithFile>())? {
        // SAFETY: a live handler, and a path that ends in 0 and outlives the call.
        let given = unsafe { takes.Initialize(copy, STGM_READ.0) };
        if unless_gone(given)?.is_some() {
            return Ok(());
        }
    }
    let takes = handler.cast::<IInitializeWithItem>().map_err(told)?;
    // SAFETY: a path that ends in 0 and outlives the call.
    let item: IShellItem = unsafe { SHCreateItemFromParsingName(copy, None) }?;
    // SAFETY: a live handler and item.
    unsafe { takes.Initialize(&item, STGM_READ.0) }.map_err(told)
}

/// A copy of the document under its own name, in the folder that whoever asked removes.
fn copy_of(document: &Document) -> io::Result<PathBuf> {
    let name = std::path::Path::new(&document.name).file_name();
    let copy = document.copies.join(name.unwrap_or(OsStr::new("document")));
    std::fs::create_dir_all(&document.copies)?;
    std::fs::write(&copy, &document.bytes)?;
    Ok(copy)
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;
    use std::io::Write as _;

    use windows::Win32::UI::WindowsAndMessaging::{
        ES_AUTOVSCROLL, ES_MULTILINE, GW_CHILD, GW_HWNDNEXT, GetClassNameW, GetWindow,
        WINDOW_STYLE, WS_CHILD, WS_VISIBLE,
    };

    use super::super::handler_of;
    use super::*;

    /// Handles what comes until `done`, for `long` at most; whether it was.
    fn within(long: Duration, done: impl Fn() -> bool) -> bool {
        let latest = Instant::now() + long;
        while Instant::now() < latest {
            handle_messages();
            if done() {
                return true;
            }
            wait(Duration::from_millis(10));
        }
        false
    }

    /// The class and the bar of `window` and of all in it, a line each.
    fn tree(window: HWND, depth: usize) -> String {
        let mut name = [0; 100];
        // SAFETY: a live window of this test's, or one in it, and room for its class.
        let length = unsafe { GetClassNameW(window, &mut name) };
        let name = String::from_utf16_lossy(&name[..usize::try_from(length).unwrap_or(0)]);
        let bar = bar_of(window).map(|bar| (bar.nMin, bar.nMax, bar.nPage, bar.nPos));
        let mut lines = format!("{:depth$}{name} {bar:?}\n", "");
        // SAFETY: as above.
        let mut child = unsafe { GetWindow(window, GW_CHILD) };
        while let Ok(window) = child {
            let _ = write!(lines, "{}", tree(window, depth + 2));
            // SAFETY: as above.
            child = unsafe { GetWindow(window, GW_HWNDNEXT) };
        }
        lines
    }

    /// Turns what `window` shows every way, and back.
    fn turns(window: &Window, what: &str) {
        let log = |line: &str| {
            let _ = writeln!(io::stderr(), "{what}: {line}");
        };
        let middle = POINT { x: 200, y: 200 };
        let barred = || window.barred(window.under(middle).0);
        let there = within(Duration::from_secs(5), || barred().is_some());
        log(&tree(window.0, 0));
        assert!(there, "{what} has a bar");
        let bar = || barred().and_then(bar_of).unwrap_or_default();
        let at = || bar().nPos;
        // It may go there in steps, and find on its way that there is more of the document.
        let settled = || {
            let mut last = at();
            while within(Duration::from_millis(300), || at() != last) {
                last = at();
            }
            last
        };
        // A window that is still on its way may leave out what it is told; the log says so.
        let goes = |turn: Turn, is_there: &dyn Fn(i32) -> bool| {
            for time in 1..=5 {
                window.turn(turn);
                let there = within(Duration::from_secs(1), || is_there(at()));
                let place = settled();
                let all = bar().nMax;
                log(&format!("{turn:?}, time {time}: {place} of {all}"));
                if there && is_there(place) {
                    return place;
                }
            }
            panic!("{what} does not go: {turn:?}");
        };
        // The wheel is not sure to do it; the log says whether it does here.
        let (target, inside) = window.under(middle);
        window.wheel(Turn::Steps(2), 400, target, inside);
        log(&format!("the wheel turns it to {}", settled()));
        goes(Turn::Start, &|at| at == 0);
        let line = goes(Turn::Steps(1), &|at| at > 0);
        let page = goes(Turn::Pages(1), &|at| at > line);
        let end = goes(Turn::End, &|at| at > page);
        goes(Turn::Pages(-1), &|at| at < end);
        goes(Turn::Start, &|at| at == 0);
        // As fast as somebody presses the keys.
        for turn in [Turn::End, Turn::Pages(-1), Turn::Start] {
            window.turn(turn);
            within(Duration::from_millis(30), || false);
        }
        log(&format!(
            "the end, a page back and the start at once: {}",
            settled()
        ));
    }

    #[test]
    fn a_window_with_a_bar_of_the_system_s_is_turned_by_it() {
        let window = Window::new(Size::of(400, 400)).unwrap();
        let text = (1..=300).fold(String::new(), |text, row| text + &format!("row {row}\r\n"));
        let style = u32::try_from(ES_MULTILINE | ES_AUTOVSCROLL).unwrap();
        // SAFETY: a control of the system's in the window of this test, which owns it; the text ends
        // in 0 and is copied.
        let edit = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE,
                w!("EDIT"),
                &HSTRING::from(text),
                WS_CHILD | WS_VISIBLE | WS_VSCROLL | WINDOW_STYLE(style),
                0,
                0,
                400,
                400,
                Some(window.0),
                None,
                None,
                None,
            )
        };
        edit.unwrap();
        turns(&window, "a text");
    }

    #[test]
    fn rich_text_is_turned_as_the_handler_of_the_system_shows_it() {
        let _com = enter_apartment().unwrap();
        let copies = tempfile::tempdir().unwrap();
        let rows = (1..=300).fold(String::new(), |text, row| {
            text + &format!(r"Row {row} of the document\par ")
        });
        let document = Document {
            name: "a.rtf".into(),
            bytes: format!(r"{{\rtf1\ansi {rows}}}").into_bytes(),
            handler: handler_of(OsStr::new("a.rtf")).unwrap(),
            size: Size::of(600, 700),
            copies: copies.path().to_path_buf(),
        };
        let window = Window::new(document.size).unwrap();
        let _shown = Shown::new(&document, &window).unwrap();
        turns(&window, "rich text");
    }
}
