#![allow(
    unsafe_code,
    reason = "the Windows Imaging Component, which is COM throughout"
)]

//! The Windows Imaging Component: a decoder for the bytes, its first frame, made smaller when less
//! is wanted, as straight RGBA. The colors are the file's own numbers: its color profile is not
//! applied, as this app's own decoders do not apply one.

use std::ptr;
use std::sync::OnceLock;

use windows::Win32::Foundation::{
    E_OUTOFMEMORY, REGDB_E_CLASSNOTREG, WINCODEC_ERR_COMPONENTINITIALIZEFAILURE,
    WINCODEC_ERR_COMPONENTNOTFOUND, WINCODEC_ERR_UNKNOWNIMAGEFORMAT,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppRGBA, IWICBitmapFrameDecode, IWICBitmapSource,
    IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant,
    WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::{Error, HRESULT, Interface as _, PCWSTR, w};

use super::{Bounds, Start, SystemPicture, SystemPixels};
use crate::shell::enter_apartment;

/// `MF_E_TOPO_CODEC_NOT_FOUND` (mferror.h): the HEIF extension is there, and the one for what its
/// pictures are packed with (HEVC, AV1) is not.
const MF_E_TOPO_CODEC_NOT_FOUND: HRESULT = HRESULT(0xC00D_5212_u32.cast_signed());

/// Why no pixels came.
enum Failure {
    TooLarge,
    Broken,
    System(Error),
}

impl From<Error> for Failure {
    fn from(error: Error) -> Failure {
        Failure::System(error)
    }
}

impl From<Failure> for SystemPicture {
    fn from(failure: Failure) -> SystemPicture {
        match failure {
            Failure::TooLarge => SystemPicture::TooLarge,
            Failure::Broken => SystemPicture::Broken,
            Failure::System(error) => match error.code() {
                WINCODEC_ERR_COMPONENTNOTFOUND
                | WINCODEC_ERR_COMPONENTINITIALIZEFAILURE
                | WINCODEC_ERR_UNKNOWNIMAGEFORMAT
                | REGDB_E_CLASSNOTREG
                | MF_E_TOPO_CODEC_NOT_FOUND => SystemPicture::NoCodec,
                E_OUTOFMEMORY => SystemPicture::TooLarge,
                _ => SystemPicture::Broken,
            },
        }
    }
}

pub(super) fn read(bytes: &[u8], start: Start, bounds: Bounds) -> SystemPicture {
    // Both fail only on a system without its imaging component, or without memory.
    let Ok(_com) = enter_apartment() else {
        return SystemPicture::NoCodec;
    };
    // SAFETY: a class of the system's, made on a thread that is in an apartment.
    let factory: IWICImagingFactory =
        match unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) } {
            Ok(factory) => factory,
            Err(_) => return SystemPicture::NoCodec,
        };
    let made = decoded(&factory, bytes, bounds, |frame, size| {
        turn(&factory, frame, start, size)
    });
    // `_com` ends after the factory, declared after it.
    match made {
        Ok(pixels) => SystemPicture::Made(pixels),
        Err(failure) => failure.into(),
    }
}

/// The first frame of the picture `bytes` hold, with the turn `turn` finds for it.
fn decoded(
    factory: &IWICImagingFactory,
    bytes: &[u8],
    bounds: Bounds,
    turn: impl FnOnce(&IWICBitmapFrameDecode, (u32, u32)) -> u8,
) -> Result<SystemPixels, Failure> {
    // The stream counts its bytes in 32 bits.
    if u32::try_from(bytes.len()).is_err() {
        return Err(Failure::TooLarge);
    }
    // SAFETY: plain calls on live interfaces. The stream reads `bytes` where they are; it and all
    // that is made from it end in this function, before `bytes` does.
    let frame = unsafe {
        let stream = factory.CreateStream()?;
        stream.InitializeFromMemory(bytes)?;
        factory
            .CreateDecoderFromStream(&stream, ptr::null(), WICDecodeMetadataCacheOnDemand)?
            .GetFrame(0)?
    };
    let (mut width, mut height) = (0_u32, 0_u32);
    // SAFETY: two `u32` of this function's to write the size to.
    unsafe { frame.GetSize(&raw mut width, &raw mut height) }?;
    if width == 0 || height == 0 {
        return Err(Failure::Broken);
    }
    if !bounds.hold(width, height) {
        return Err(Failure::TooLarge);
    }
    let (shown_width, shown_height) = bounds.size(width, height);
    // SAFETY: plain calls on live interfaces; no palette is passed, and none is needed for a format
    // with whole colors.
    let converter = unsafe {
        let source: IWICBitmapSource = if (shown_width, shown_height) == (width, height) {
            frame.cast()?
        } else {
            let scaler = factory.CreateBitmapScaler()?;
            scaler.Initialize(
                &frame,
                shown_width,
                shown_height,
                WICBitmapInterpolationModeFant,
            )?;
            scaler.cast()?
        };
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(
            &source,
            &GUID_WICPixelFormat32bppRGBA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        converter
    };
    // `Bounds::hold` keeps the bytes of all pixels, and so of a row, within 32 bits.
    let stride = shown_width * 4;
    let mut rgba = vec![0_u8; stride as usize * shown_height as usize];
    // SAFETY: no rectangle asks for all of the picture: `shown_height` rows of `stride` bytes, which
    // `rgba` holds.
    unsafe { converter.CopyPixels(ptr::null(), stride, &mut rgba) }?;
    Ok(SystemPixels {
        width: shown_width,
        height: shown_height,
        rgba,
        whole: (width, height),
        turn: turn(&frame, (width, height)),
    })
}

/// How the pixels of `frame`, `size` as they come, have to be turned.
fn turn(
    factory: &IWICImagingFactory,
    frame: &IWICBitmapFrameDecode,
    start: Start,
    size: (u32, u32),
) -> u8 {
    match start {
        Start::Heif | Start::Avif => {
            if turns_itself(factory, start) {
                1
            } else {
                // `WICHeifOrientation`.
                noted(frame, w!("/heifProps/{ushort=1}")).unwrap_or(1)
            }
        }
        // A camera's sensor is wider than high. Pixels that are higher than wide have been turned by
        // the codec; whether it turned ones by half is not to be seen, and it is left at that.
        Start::Raw => noted(frame, w!("System.Photo.Orientation"))
            .or_else(|| noted(frame, w!("/ifd/{ushort=274}")))
            .filter(|turn| (5..=8).contains(turn) && size.0 > size.1)
            .unwrap_or(1),
        Start::Tiff => noted(frame, w!("/ifd/{ushort=274}")).unwrap_or(1),
        // JPEG XL's own library turns what it gives.
        Start::JpegXl => 1,
    }
}

/// The turn `frame` notes at `query`, if it does.
fn noted(frame: &IWICBitmapFrameDecode, query: PCWSTR) -> Option<u8> {
    let mut value = PROPVARIANT::default();
    // SAFETY: `query` is a NUL-terminated constant, and `value` an empty variant of this function's,
    // which clears what it is given when it is dropped.
    unsafe {
        frame
            .GetMetadataQueryReader()
            .ok()?
            .GetMetadataByName(query, &raw mut value)
            .ok()?;
    }
    let turn = u8::try_from(u16::try_from(&value).ok()?).ok()?;
    (1..=8).contains(&turn).then_some(turn)
}

/// Whether the system's HEIF decoder turns the pixels itself. What is written about it says both, so
/// it is asked once with a small picture that has to be turned: stored as it is, its upper right
/// quarter is green, and upright it is not.
fn turns_itself(factory: &IWICImagingFactory, start: Start) -> bool {
    static HEVC: OnceLock<bool> = OnceLock::new();
    static AV1: OnceLock<bool> = OnceLock::new();
    let (known, sample): (_, &[u8]) = if start == Start::Avif {
        (&AV1, include_bytes!("turned.avif"))
    } else {
        (&HEVC, include_bytes!("turned.heic"))
    };
    if let Some(turns) = known.get() {
        return *turns;
    }
    let bounds = Bounds {
        side: 128,
        pixels: 128 * 128,
        shown: None,
    };
    // A sample that cannot be read says nothing, and is asked again the next time.
    let Ok(sample) = decoded(factory, sample, bounds, |_, _| 1) else {
        return true;
    };
    let (x, y) = (sample.width as usize * 3 / 4, sample.height as usize / 4);
    let at = (y * sample.width as usize + x) * 4;
    let stored = matches!(sample.rgba.get(at..at + 3), Some(&[red, green, blue])
        if green > red && green > blue);
    *known.get_or_init(|| !stored)
}
