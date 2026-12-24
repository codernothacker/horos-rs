//! What a film needs from the system. Windows has one implementation, and the
//! tests have one that behaves as badly as they want.

use crate::Result;
use crate::picture::Layout;

/// A coded picture, without decoding it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Packet {
    /// When it is shown, in units of 100 ns. `None` when the stream does not
    /// say.
    pub time: Option<i64>,
    /// Decoding can start here.
    pub key: bool,
}

/// A decoded picture as the system gives it.
#[derive(Clone, Debug)]
pub struct RawPicture {
    /// The time of its packet.
    pub time: i64,
    /// The decoder has filled in parts that were missing in the stream.
    pub corrupt: bool,
    pub layout: Layout,
    /// NV12: the luma rows, then rows of Cb and Cr in turn.
    pub data: Vec<u8>,
}

/// What is certain about a stream without the system.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Known {
    pub count: u32,
    /// First and last numbers of pictures for which data is missing, in order.
    pub broken: Vec<(u32, u32)>,
}

/// One open stream. It is made, used and dropped on the same thread.
pub trait Decoder {
    /// When this is given, the packets have to agree with it.
    fn known(&self) -> Option<Known> {
        None
    }

    /// The next packet in the order of the stream, `None` at the end. Used once
    /// after opening, up to the end or to the first packet without a time.
    fn packet(&mut self) -> Result<Option<Packet>>;

    /// Go to the start of decoding at or before `time`. Any place is allowed:
    /// the caller looks at the times of the pictures that come. Only `None`,
    /// the beginning of the film, must be found.
    fn seek(&mut self, time: Option<i64>) -> Result<()>;

    /// The next picture in the order of showing, `None` at the end. After an
    /// end only [`Self::seek`] is called.
    fn picture(&mut self) -> Result<Option<RawPicture>>;
}
