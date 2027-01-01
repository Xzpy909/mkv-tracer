/// A coded frame: a picture, a piece of audio, a subtitle or something else.
#[derive(Debug, Clone)]
pub struct Frame {
    pub(crate) track: u64,
    pub(crate) time: Option<i64>,
    pub(crate) duration: Option<i64>,
    pub(crate) is_key: bool,
    pub(crate) is_invisible: bool,
    pub(crate) is_discardable: bool,
    pub(crate) discard_padding: i64,
    pub(crate) data: Vec<u8>,
    pub(crate) additions: Vec<Addition>,
}

/// What is known about a frame without its data, from
/// [`MkvFile::next_frame_info`](crate::MkvFile::next_frame_info).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct FrameInfo {
    /// Like [`Frame::track`].
    pub track: u64,
    /// Like [`Frame::time`].
    pub time: Option<i64>,
    /// Like [`Frame::duration`].
    pub duration: Option<i64>,
    /// Like [`Frame::is_key`].
    pub is_key: bool,
    /// Like [`Frame::is_invisible`].
    pub is_invisible: bool,
    /// How many bytes [`Frame::data`] would have.
    pub size: u64,
}

/// More data for a frame, such as transparency or HDR10+ metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Addition {
    /// What it is. 1 is up to the codec, and transparency for VP8 and VP9. 4 is
    /// an ITU-T T.35 message, such as HDR10+.
    /// [`Track::addition_mappings`](crate::Track::addition_mappings) can tell
    /// more.
    pub id: u64,
    /// The data itself.
    pub data: Vec<u8>,
}

impl Frame {
    pub(crate) fn info(&self) -> FrameInfo {
        FrameInfo {
            track: self.track,
            time: self.time,
            duration: self.duration,
            is_key: self.is_key,
            is_invisible: self.is_invisible,
            size: self.data.len() as u64,
        }
    }

    /// The [number](crate::Track::number) of the track.
    pub fn track(&self) -> u64 {
        self.track
    }

    /// When to show or play the frame, in nanoseconds from the start of the
    /// file. Frames before 0 are decoded but not shown.
    ///
    /// This is `None` if the file does not tell. That happens for audio when
    /// several frames are packed together: the frame then follows the one
    /// before it without a gap.
    pub fn time(&self) -> Option<i64> {
        self.time
    }

    /// How long to show or play the frame, in nanoseconds, if the file tells.
    /// Subtitles always have a duration in a good file.
    pub fn duration(&self) -> Option<i64> {
        self.duration
    }

    /// Whether decoding can start here.
    pub fn is_key(&self) -> bool {
        self.is_key
    }

    /// Whether to decode the frame but not show it.
    pub fn is_invisible(&self) -> bool {
        self.is_invisible
    }

    /// Whether the frame can be left out if decoding is too slow.
    pub fn is_discardable(&self) -> bool {
        self.is_discardable
    }

    /// How much decoded audio of this frame to throw away, in nanoseconds: at
    /// its end if this is positive, at its start if it is negative.
    pub fn discard_padding(&self) -> i64 {
        self.discard_padding
    }

    /// The data for the decoder, as the codec stores it in Matroska.
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Like [`Frame::data`], without a copy.
    pub fn into_data(self) -> Vec<u8> {
        self.data
    }

    /// More data that belongs to the frame.
    pub fn additions(&self) -> &[Addition] {
        &self.additions
    }
}
