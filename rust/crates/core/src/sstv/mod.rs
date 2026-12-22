//! SSTV: the mode table, the encoder (a picture as audio), the decoder (audio as pictures) and a PNG writer.
//! Audio is mono at [`RATE`] samples a second.

pub mod decode;
pub mod encode;
pub mod modes;
pub mod png;

/// Sample rate of the audio the codec reads and writes.
pub const RATE: usize = 12_000;
