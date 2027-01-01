//! Reads Matroska (MKV) and WebM files.
//!
//! The library takes the files apart into tracks and frames. It does not decode
//! the frames.
//!
//! ```no_run
//! use mkv_tracer::{MkvFile, TrackKind};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let mut file = MkvFile::open(std::fs::File::open("clip.mkv")?)?;
//! let video = file.tracks().iter().find(|t| t.kind == TrackKind::Video);
//! let video = video.ok_or("no video")?.number;
//! file.select_tracks(|track| track.number == video);
//! // Start a minute into the file.
//! file.seek(video, 60_000_000_000)?;
//! while let Some(frame) = file.next_frame()? {
//!     println!("{:?}: {} bytes", frame.time(), frame.data().len());
//! }
//! # Ok(())
//! # }
//! ```
//!
//! All times and durations are in nanoseconds.
//!
//! Damaged files give an [`Error`] for each damaged part. Reading can go on
//! after it with the next call of [`MkvFile::next_frame`].

mod block;
mod ebml;
mod error;
mod frame;
mod id;
mod inflate;
mod metadata;
mod reader;
mod source;
mod track;

pub use error::{Error, Result};
pub use frame::{Addition, Frame, FrameInfo};
pub use metadata::{Attachment, Chapter, ChapterName, Edition, Info, Tag, TagEntry};
pub use reader::MkvFile;
pub use track::{
    AdditionMapping, Audio, Colour, Crop, Mastering, Projection, Track, TrackKind, Video,
};
