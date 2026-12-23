#![allow(
    unsafe_code,
    reason = "Media Foundation and the Windows Imaging Component, which are COM throughout"
)]

//! The Media Engine of Media Foundation in its "frame server" mode: it plays the sound itself, and
//! gives each picture into a bitmap when it is asked.
//!
//! A thread of each player's own makes the engine, hands it what is asked, and looks for a new
//! picture between. The engine tells what happens to it on threads of the system, which hand that to
//! this one.
//!
//! `mfplat.dll` is looked for while the app runs, and not when it starts: a Windows without it (the
//! N editions) would not start an app that names it. Once the first player has started Media
//! Foundation it runs until the app ends: starting it takes long, and one player follows another as
//! the user goes from file to file.

use std::cell::Cell;
use std::ffi::c_void;
use std::fs::File;
use std::io;
use std::path::Path;
use std::ptr;
use std::slice;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use windows::Win32::Foundation::{RECT, REGDB_E_CLASSNOTREG, S_OK};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGR, IWICBitmap, IWICImagingFactory,
    WICBitmapCacheOnLoad, WICBitmapLockRead,
};
use windows::Win32::Media::MediaFoundation::{
    CLSID_MFMediaEngineClassFactory, IMFAttributes, IMFByteStream, IMFMediaEngineClassFactory,
    IMFMediaEngineEx, IMFMediaEngineNotify, MF_E_AUDIO_PLAYBACK_DEVICE_IN_USE,
    MF_E_AUDIO_PLAYBACK_DEVICE_INVALIDATED, MF_E_AUDIO_SERVICE_NOT_RUNNING,
    MF_E_CANNOT_CREATE_SINK, MF_E_INVALIDMEDIATYPE, MF_E_NO_AUDIO_PLAYBACK_DEVICE,
    MF_E_TOPO_CODEC_NOT_FOUND, MF_E_UNSUPPORTED_BYTESTREAM_TYPE, MF_E_UNSUPPORTED_FORMAT,
    MF_MEDIA_ENGINE_CALLBACK, MF_MEDIA_ENGINE_EVENT_ENDED, MF_MEDIA_ENGINE_EVENT_ERROR,
    MF_MEDIA_ENGINE_EVENT_FORMATCHANGE, MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA,
    MF_MEDIA_ENGINE_FORCEMUTE, MF_MEDIA_ENGINE_PRELOAD_AUTOMATIC,
    MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, MF_VERSION, MFSTARTUP_NOSOCKET,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoIncrementMTAUsage,
    CoInitializeEx, CoUninitialize, IStream,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::System::Power::{
    ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
};
use windows::core::{BSTR, HRESULT, Interface as _, PCSTR, s, w};

use self::objects::{FileStream, Notify};
use super::{Bgrx, MAX_SIDE, NoPlay, Now, PlayerFrame, Stage, Start, length_of};
use crate::thumbs::fit_within;

mod objects;

/// `DXGI_FORMAT_B8G8R8A8_UNORM`: blue, green, red and a fourth byte.
const BGRA: u32 = 87;
/// How often a new picture is looked for, and how often the place is, when there is none to come.
const PICTURE: Duration = Duration::from_millis(8);
const PLACE: Duration = Duration::from_millis(80);

/// What the thread of a player is asked, and what its engine tells it.
enum Ask {
    Play,
    Pause,
    Seek(Duration),
    Volume(f32),
    Mute(bool),
    Told(Told),
    End,
}

/// An event of the engine that was made as the `engine`th, with what comes with it.
struct Told {
    engine: u32,
    event: u32,
    code: HRESULT,
}

/// What the thread of a player leaves for the others.
#[derive(Default)]
struct Shared {
    now: Mutex<Now>,
    code: Mutex<Option<HRESULT>>,
    frame: Mutex<Option<PlayerFrame>>,
}

impl Shared {
    /// Keeps the code of what went wrong, and says what it means.
    fn failed(&self, code: HRESULT) -> NoPlay {
        *lock(&self.code) = Some(code);
        reason(code)
    }
}

fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) struct Player {
    asks: Sender<Ask>,
    shared: Arc<Shared>,
}

impl Player {
    pub(super) fn open(path: &Path, start: Start) -> Player {
        let (asks, asked) = mpsc::channel();
        let shared = Arc::new(Shared::default());
        *lock(&shared.now) = Now {
            at: start.at,
            ..Now::default()
        };
        let tell = asks.clone();
        let theirs = Arc::clone(&shared);
        let path = path.to_owned();
        let thread = std::thread::Builder::new().name("rf-platform-player".into());
        let begun = thread.spawn(move || {
            if let Err(why) = run(&path, start, &asked, &tell, &theirs) {
                let mut now = lock(&theirs.now);
                now.stage = Stage::Failed(why);
                now.playing = false;
            }
        });
        if begun.is_err() {
            lock(&shared.now).stage = Stage::Failed(NoPlay::Broken);
        }
        Player { asks, shared }
    }

    /// Nobody hears it any more once the player has failed.
    fn ask(&self, ask: Ask) {
        let _ = self.asks.send(ask);
    }

    pub(super) fn play(&self) {
        self.ask(Ask::Play);
    }

    pub(super) fn pause(&self) {
        self.ask(Ask::Pause);
    }

    pub(super) fn seek(&self, at: Duration) {
        self.ask(Ask::Seek(at));
    }

    pub(super) fn set_volume(&self, volume: f32) {
        self.ask(Ask::Volume(volume));
    }

    pub(super) fn set_muted(&self, muted: bool) {
        self.ask(Ask::Mute(muted));
    }

    pub(super) fn now(&self) -> Now {
        *lock(&self.shared.now)
    }

    pub(super) fn code(&self) -> Option<i64> {
        lock(&self.shared.code).map(|code| i64::from(code.0))
    }

    pub(super) fn frame(&self) -> Option<PlayerFrame> {
        lock(&self.shared.frame).take()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.ask(Ask::End);
    }
}

/// COM on this thread in the multithreaded apartment, until the scope ends.
struct Apartment;

impl Apartment {
    fn enter() -> Result<Apartment, NoPlay> {
        // SAFETY: no reserved pointer, on a thread of the player's own, which has no apartment yet.
        let entered = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if entered.is_err() {
            return Err(NoPlay::Broken);
        }
        Ok(Apartment)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: only made after `CoInitializeEx` succeeded on this thread.
        unsafe { CoUninitialize() };
    }
}

type Startup = unsafe extern "system" fn(u32, u32) -> HRESULT;
type CreateAttributes = unsafe extern "system" fn(*mut *mut c_void, u32) -> HRESULT;
type CreateByteStream = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT;

/// The functions of `mfplat.dll`.
#[derive(Clone, Copy)]
struct Feature {
    startup: Startup,
    create_attributes: CreateAttributes,
    create_byte_stream: CreateByteStream,
}

impl Feature {
    /// `None` on a Windows without Media Foundation.
    fn get() -> Option<Feature> {
        static FEATURE: OnceLock<Option<Feature>> = OnceLock::new();
        *FEATURE.get_or_init(|| {
            type Found = unsafe extern "system" fn() -> isize;
            // SAFETY: a library of the system's own folder, which stays loaded.
            let library =
                unsafe { LoadLibraryExW(w!("mfplat.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
                    .ok()?;
            // SAFETY: a live library and a name that ends.
            let find = |name: PCSTR| unsafe { GetProcAddress(library, name) };
            // SAFETY: the functions as mfapi.h declares them.
            unsafe {
                Some(Feature {
                    startup: std::mem::transmute::<Found, Startup>(find(s!("MFStartup"))?),
                    create_attributes: std::mem::transmute::<Found, CreateAttributes>(find(s!(
                        "MFCreateAttributes"
                    ))?),
                    create_byte_stream: std::mem::transmute::<Found, CreateByteStream>(find(s!(
                        "MFCreateMFByteStreamOnStream"
                    ))?),
                })
            }
        })
    }

    /// The functions once Media Foundation runs, which it does until the app ends. A start that
    /// failed is tried again by the next player.
    fn running() -> Result<Feature, NoPlay> {
        static RUNS: Mutex<bool> = Mutex::new(false);
        let feature = Feature::get().ok_or(NoPlay::NoFeature)?;
        let mut runs = lock(&RUNS);
        if !*runs {
            // SAFETY: the version these bindings are of. The multithreaded apartment stays as long
            // as Media Foundation does, whichever threads come and go.
            let started = unsafe {
                CoIncrementMTAUsage()
                    .map_err(|_| NoPlay::Broken)
                    .map(|_| (feature.startup)(MF_VERSION, MFSTARTUP_NOSOCKET))?
            };
            if started.is_err() {
                return Err(NoPlay::NoFeature);
            }
            *runs = true;
        }
        Ok(feature)
    }

    fn attributes(&self) -> windows::core::Result<IMFAttributes> {
        let mut made = ptr::null_mut();
        // SAFETY: a pointer of this function's to write to, which holds an interface that is
        // counted once when it succeeds.
        unsafe {
            (self.create_attributes)(&raw mut made, 2).ok()?;
            Ok(IMFAttributes::from_raw(made))
        }
    }

    fn byte_stream(&self, stream: &IStream) -> windows::core::Result<IMFByteStream> {
        let mut made = ptr::null_mut();
        // SAFETY: as above; the byte stream counts the stream it keeps.
        unsafe {
            (self.create_byte_stream)(stream.as_raw(), &raw mut made).ok()?;
            Ok(IMFByteStream::from_raw(made))
        }
    }
}

/// What the player is asked for so far: another engine begins with it.
#[derive(Clone, Copy)]
struct Wish {
    playing: bool,
    at: Duration,
    volume: f32,
    muted: bool,
}

/// The pictures of a video: the bitmap the engine gives them into, and their size there.
struct Pictures {
    bitmap: IWICBitmap,
    width: u32,
    height: u32,
    /// The engine has one that nobody has been given yet.
    owed: Cell<bool>,
}

/// The player's thread.
struct Work<'a> {
    engine: IMFMediaEngineEx,
    number: u32,
    /// The engine plays no sound: there is no device for one.
    silent: bool,
    loaded: bool,
    ended: bool,
    pictures: Option<Pictures>,
    wish: Wish,
    source: &'a Source<'a>,
    shared: &'a Shared,
}

/// Where an engine comes from, and what it plays.
struct Source<'a> {
    feature: Feature,
    factory: IMFMediaEngineClassFactory,
    imaging: IWICImagingFactory,
    file: Arc<File>,
    length: u64,
    /// A name with the file's extension, by which the system knows what it is.
    name: BSTR,
    tell: &'a Sender<Ask>,
}

/// Why the system does not play what it was given, by the code it fails with.
fn reason(code: HRESULT) -> NoPlay {
    match code {
        REGDB_E_CLASSNOTREG => NoPlay::NoFeature,
        MF_E_TOPO_CODEC_NOT_FOUND
        | MF_E_UNSUPPORTED_BYTESTREAM_TYPE
        | MF_E_UNSUPPORTED_FORMAT
        | MF_E_INVALIDMEDIATYPE => NoPlay::NoCodec,
        code if is_deaf(code) => NoPlay::NoSoundDevice,
        _ => NoPlay::Broken,
    }
}

/// Whether `code` says that there is nothing to hear a sound on.
fn is_deaf(code: HRESULT) -> bool {
    [
        MF_E_NO_AUDIO_PLAYBACK_DEVICE,
        MF_E_AUDIO_PLAYBACK_DEVICE_IN_USE,
        MF_E_AUDIO_PLAYBACK_DEVICE_INVALIDATED,
        MF_E_AUDIO_SERVICE_NOT_RUNNING,
        // What a sound alone ends with where there is no device: the engine makes no other sink.
        MF_E_CANNOT_CREATE_SINK,
    ]
    .contains(&code)
}

fn run(
    path: &Path,
    start: Start,
    asked: &Receiver<Ask>,
    tell: &Sender<Ask>,
    shared: &Shared,
) -> Result<(), NoPlay> {
    // Others may write to it, rename it and delete it meanwhile, as `File` opens files.
    let file = File::open(path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => NoPlay::Gone,
        io::ErrorKind::PermissionDenied => NoPlay::NotAllowed,
        _ => NoPlay::Broken,
    })?;
    let length = file.metadata().map_err(|_| NoPlay::Broken)?.len();
    let extension = path.extension().unwrap_or_default().to_string_lossy();
    let _apartment = Apartment::enter()?;
    let feature = Feature::running()?;
    // SAFETY: classes of the system's, made on a thread that is in an apartment.
    let (factory, imaging) = unsafe {
        (
            CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|_| NoPlay::NoFeature)?,
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|_| NoPlay::NoFeature)?,
        )
    };
    let source = Source {
        feature,
        factory,
        imaging,
        file: Arc::new(file),
        length,
        name: BSTR::from(format!("media.{extension}")),
        tell,
    };
    let wish = Wish {
        playing: start.playing,
        at: start.at,
        volume: start.volume,
        muted: start.muted,
    };
    let mut work = Work {
        engine: source
            .engine(0, false, wish)
            .map_err(|error| shared.failed(error.code()))?,
        number: 0,
        silent: false,
        loaded: false,
        ended: false,
        pictures: None,
        wish,
        source: &source,
        shared,
    };
    let mut is_awake = false;
    loop {
        let mut ask = asked.recv_timeout(if work.is_moving() { PICTURE } else { PLACE });
        loop {
            match ask {
                Ok(Ask::End) | Err(RecvTimeoutError::Disconnected) => return Ok(()),
                Ok(Ask::Told(told)) => work.told(&told)?,
                Ok(ask) => work.asked(&ask),
                Err(RecvTimeoutError::Timeout) => break,
            }
            ask = asked.try_recv().map_err(|_| RecvTimeoutError::Timeout);
        }
        work.look();
        keep_awake(work.pictures.is_some() && work.wish.playing, &mut is_awake);
    }
}

/// The screen stays on while a video plays (`wanted`), and not after: what is asked for here ends
/// with the thread. `is_awake` is what was asked for last.
fn keep_awake(wanted: bool, is_awake: &mut bool) {
    if std::mem::replace(is_awake, wanted) == wanted {
        return;
    }
    let state = if wanted {
        ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED
    } else {
        ES_CONTINUOUS
    };
    // SAFETY: a plain call, about this thread alone.
    unsafe { SetThreadExecutionState(state) };
}

impl Source<'_> {
    /// An engine that opens the file, as the `number`th of the player.
    fn engine(
        &self,
        number: u32,
        silent: bool,
        wish: Wish,
    ) -> windows::core::Result<IMFMediaEngineEx> {
        let notify: IMFMediaEngineNotify = Notify::new(number, self.tell.clone()).into();
        let stream: IStream = FileStream::new(Arc::clone(&self.file), self.length).into();
        let bytes = self.feature.byte_stream(&stream)?;
        let attributes = self.feature.attributes()?;
        let flags = if silent {
            MF_MEDIA_ENGINE_FORCEMUTE.0.cast_unsigned()
        } else {
            0
        };
        // SAFETY: plain calls on live interfaces, which count what they keep.
        unsafe {
            attributes.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)?;
            attributes.SetUINT32(&MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, BGRA)?;
            let engine: IMFMediaEngineEx =
                self.factory.CreateInstance(flags, &attributes)?.cast()?;
            engine.SetVolume(f64::from(wish.volume))?;
            engine.SetMuted(wish.muted)?;
            // The first picture shows before it plays.
            engine.SetPreload(MF_MEDIA_ENGINE_PRELOAD_AUTOMATIC)?;
            engine.SetSourceFromByteStream(&bytes, &self.name)?;
            Ok(engine)
        }
    }
}

impl Work<'_> {
    /// Whether another picture may come at any time.
    fn is_moving(&self) -> bool {
        // SAFETY: a plain question to a live engine.
        self.pictures.is_some()
            && (self.wish.playing || unsafe { self.engine.IsSeeking() }.as_bool())
    }

    fn asked(&mut self, ask: &Ask) {
        // What the engine refuses, it does not do: `look` tells what it does.
        // SAFETY: plain calls on a live engine.
        unsafe {
            match *ask {
                Ask::Play => {
                    if self.ended {
                        self.ended = false;
                        self.go_to(Duration::ZERO);
                    }
                    self.wish.playing = true;
                    if self.loaded {
                        let _ = self.engine.Play();
                    }
                }
                Ask::Pause => {
                    self.wish.playing = false;
                    if self.loaded {
                        let _ = self.engine.Pause();
                    }
                }
                Ask::Seek(at) => {
                    self.ended = false;
                    self.go_to(at);
                }
                Ask::Volume(volume) => {
                    self.wish.volume = volume;
                    let _ = self.engine.SetVolume(f64::from(volume));
                }
                Ask::Mute(muted) => {
                    self.wish.muted = muted;
                    let _ = self.engine.SetMuted(muted);
                }
                Ask::Told(_) | Ask::End => {}
            }
        }
    }

    fn go_to(&mut self, at: Duration) {
        self.wish.at = at;
        // Another engine may have to begin there.
        lock(&self.shared.now).at = at;
        if self.loaded {
            // SAFETY: a plain call on a live engine.
            let _ = unsafe { self.engine.SetCurrentTime(at.as_secs_f64()) };
        }
    }

    fn told(&mut self, told: &Told) -> Result<(), NoPlay> {
        if told.engine != self.number {
            return Ok(());
        }
        let event = told.event.cast_signed();
        if event == MF_MEDIA_ENGINE_EVENT_ERROR.0 {
            let why = self.shared.failed(told.code);
            if why == NoPlay::NoSoundDevice && !self.silent {
                return self.go_on_silently();
            }
            return Err(why);
        }
        if event == MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA.0 {
            self.loaded()?;
        } else if event == MF_MEDIA_ENGINE_EVENT_FORMATCHANGE.0 && self.pictures.is_some() {
            self.pictures = self.make_pictures();
        } else if event == MF_MEDIA_ENGINE_EVENT_ENDED.0 {
            // SAFETY: plain calls on a live engine.
            unsafe {
                // It may have been sent elsewhere since.
                if self.engine.IsEnded().as_bool() {
                    self.ended = true;
                    self.wish.playing = false;
                    // Else it would play on from the next place it is sent to.
                    let _ = self.engine.Pause();
                }
            }
        }
        Ok(())
    }

    /// Another engine takes the place of the one that found no device for its sound. A sound alone
    /// is not played by it.
    fn go_on_silently(&mut self) -> Result<(), NoPlay> {
        self.shut_down();
        self.wish.at = lock(&self.shared.now).at;
        self.silent = true;
        self.number += 1;
        self.loaded = false;
        self.pictures = None;
        self.engine = self
            .source
            .engine(self.number, true, self.wish)
            .map_err(|error| self.shared.failed(error.code()))?;
        Ok(())
    }

    /// The engine knows what the file holds.
    fn loaded(&mut self) -> Result<(), NoPlay> {
        self.loaded = true;
        // SAFETY: plain questions to a live engine.
        let (sound, video) = unsafe {
            (
                self.engine.HasAudio().as_bool(),
                self.engine.HasVideo().as_bool(),
            )
        };
        if !sound && !video {
            return Err(NoPlay::NoCodec);
        }
        if self.silent && !video {
            return Err(NoPlay::NoSoundDevice);
        }
        if video {
            self.pictures = self.make_pictures();
        }
        if !self.wish.at.is_zero() {
            self.go_to(self.wish.at);
        }
        if self.wish.playing {
            // SAFETY: a plain call on a live engine.
            let _ = unsafe { self.engine.Play() };
        }
        let mut now = lock(&self.shared.now);
        now.stage = Stage::Ready;
        now.video = self.pictures.as_ref().map(|p| (p.width, p.height));
        now.silent = self.silent && sound;
        Ok(())
    }

    /// The size a picture is to show in, and a bitmap for it, made smaller to [`MAX_SIDE`].
    fn make_pictures(&self) -> Option<Pictures> {
        let (mut width, mut height, mut across, mut down) = (0_u32, 0_u32, 0_u32, 0_u32);
        // SAFETY: plain calls on a live engine, with numbers of this function's to write to.
        unsafe {
            self.engine
                .GetNativeVideoSize(Some(&raw mut width), Some(&raw mut height))
                .ok()?;
            let _ = self
                .engine
                .GetVideoAspectRatio(Some(&raw mut across), Some(&raw mut down));
        }
        if width == 0 || height == 0 {
            return None;
        }
        // Pixels that are not square: as wide as the picture is meant to be.
        if across > 0 && down > 0 {
            let wide = u64::from(height) * u64::from(across) / u64::from(down);
            width = u32::try_from(wide).ok().filter(|wide| *wide > 0)?;
        }
        let (width, height) = fit_within(width, height, MAX_SIDE);
        // SAFETY: a live factory, and a format it knows.
        let bitmap = unsafe {
            self.source.imaging.CreateBitmap(
                width,
                height,
                &GUID_WICPixelFormat32bppBGR,
                WICBitmapCacheOnLoad,
            )
        }
        .ok()?;
        Some(Pictures {
            bitmap,
            width,
            height,
            owed: Cell::new(false),
        })
    }

    /// Leaves where the engine is, and its picture when there is another one and the last was taken.
    fn look(&mut self) {
        if !self.loaded {
            return;
        }
        if let Some(pictures) = &self.pictures {
            // The engine is asked for each picture, taken or not: it ends once the last one was.
            if self.has_new_picture() {
                pictures.owed.set(true);
            }
            if lock(&self.shared.frame).is_none() && pictures.owed.replace(false) {
                match self.picture(pictures) {
                    Ok(frame) => *lock(&self.shared.frame) = frame,
                    Err(error) => *lock(&self.shared.code) = Some(error.code()),
                }
            }
        }
        // SAFETY: plain questions to a live engine.
        let (seeking, paused, at, length) = unsafe {
            (
                self.engine.IsSeeking().as_bool(),
                self.engine.IsPaused().as_bool(),
                self.engine.GetCurrentTime(),
                self.engine.GetDuration(),
            )
        };
        let mut now = lock(&self.shared.now);
        // Of some files it is known only after the rest.
        now.length = length_of(length).or(now.length);
        now.stage = if self.ended {
            Stage::Ended
        } else {
            Stage::Ready
        };
        now.playing = self.wish.playing && !paused && !self.ended;
        now.at = if seeking {
            self.wish.at
        } else {
            Duration::try_from_secs_f64(at).unwrap_or_default()
        };
        if self.ended
            && let Some(length) = now.length
        {
            now.at = length;
        }
    }

    fn has_new_picture(&self) -> bool {
        let mut shown_at = 0_i64;
        // SAFETY: a live engine, and a number of this function's to write to. The call is made by
        // its table, as the wrapped one does not tell "none yet" (`S_FALSE`) from "one more".
        let answer = unsafe {
            (self.engine.vtable().base__.OnVideoStreamTick)(self.engine.as_raw(), &raw mut shown_at)
        };
        answer == S_OK
    }

    fn picture(&self, pictures: &Pictures) -> windows::core::Result<Option<PlayerFrame>> {
        let size = |side: u32| i32::try_from(side).unwrap_or(i32::MAX);
        let long = |count: u32| usize::try_from(count).unwrap_or(0);
        let whole = RECT {
            left: 0,
            top: 0,
            right: size(pictures.width),
            bottom: size(pictures.height),
        };
        // SAFETY: plain calls on live interfaces; the engine writes within the bitmap's size. The
        // bytes are read while the bitmap is locked, and are as many as the lock says.
        unsafe {
            self.engine
                .TransferVideoFrame(&pictures.bitmap, None, &raw const whole, None)?;
            let locked = pictures
                .bitmap
                .Lock(ptr::null(), WICBitmapLockRead.0.cast_unsigned())?;
            let stride = locked.GetStride()?;
            let (mut count, mut bytes) = (0_u32, ptr::null_mut());
            locked.GetDataPointer(&raw mut count, &raw mut bytes)?;
            if bytes.is_null() {
                return Ok(None);
            }
            let rows = Bgrx {
                bytes: slice::from_raw_parts(bytes, long(count)),
                stride: long(stride),
                width: long(pictures.width),
                height: long(pictures.height),
            };
            Ok(rows.frame(0))
        }
    }

    fn shut_down(&self) {
        // SAFETY: a plain call on a live engine, which does nothing more after it.
        let _ = unsafe { self.engine.Shutdown() };
    }
}

impl Drop for Work<'_> {
    fn drop(&mut self) {
        self.shut_down();
    }
}
