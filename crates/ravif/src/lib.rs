//! Stands in for the encoder of AVIF that the crate `image` brings when it is built with all its formats, as
//! `office2pdf` has it built. Nothing here writes a picture as AVIF: the one it would compress them with is
//! that of a video format, and large. This one has what `image` calls and refuses every picture.
//!
//! It is the workspace's own (`[patch.crates-io]` in the Cargo.toml of the root): whoever gives the app a
//! way to write AVIF takes it out of there.

pub use imgref::Img;
pub use rgb::{RGB8, RGBA8};

/// Why no picture is encoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Error;

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("this program was built without an encoder for AVIF")
    }
}

impl std::error::Error for Error {}

/// How many bits a channel has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BitDepth {
    Eight,
    Ten,
    #[default]
    Auto,
}

/// What the colors are kept as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorModel {
    YCbCr,
    RGB,
}

/// A picture that was encoded: there is none.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct EncodedImage {
    pub avif_file: Vec<u8>,
}

/// Takes the settings and forgets them.
#[derive(Clone, Debug, Default)]
pub struct Encoder<'exif> {
    exif: std::marker::PhantomData<&'exif [u8]>,
}

impl<'exif> Encoder<'exif> {
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with_quality(self, _quality: f32) -> Self {
        self
    }

    #[must_use]
    pub fn with_alpha_quality(self, _quality: f32) -> Self {
        self
    }

    #[must_use]
    pub fn with_speed(self, _speed: u8) -> Self {
        self
    }

    #[must_use]
    pub fn with_bit_depth(self, _depth: BitDepth) -> Self {
        self
    }

    #[must_use]
    pub fn with_internal_color_model(self, _model: ColorModel) -> Self {
        self
    }

    #[must_use]
    pub fn with_num_threads(self, _threads: Option<usize>) -> Self {
        self
    }

    #[must_use]
    pub fn with_exif(self, _exif: impl Into<std::borrow::Cow<'exif, [u8]>>) -> Self {
        self
    }

    /// # Errors
    ///
    /// Always: see the top of this file.
    pub fn encode_rgb(&self, _picture: Img<&[RGB8]>) -> Result<EncodedImage, Error> {
        Err(Error)
    }

    /// # Errors
    ///
    /// Always: see the top of this file.
    pub fn encode_rgba(&self, _picture: Img<&[RGBA8]>) -> Result<EncodedImage, Error> {
        Err(Error)
    }
}

#[cfg(test)]
mod tests {
    use super::{Encoder, Img, RGB8};

    #[test]
    fn it_refuses_a_picture() {
        let dot = [RGB8::new(1, 2, 3)];
        let made = Encoder::new().encode_rgb(Img::new(&dot, 1, 1));
        assert!(made.is_err());
    }
}
