//! Tracks and what the file tells about them.

use crate::ebml::{self, Master};
use crate::error::Result;
use crate::id;
use crate::inflate;

/// What the codec configuration may grow to when it is decompressed.
const PRIVATE_LIMIT: usize = 16 << 20;

/// A video, audio, subtitle or other track.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Track {
    /// The number that [`Frame::track`](crate::Frame::track) refers to.
    pub number: u64,
    /// The number that tags and chapters refer to.
    pub uid: u64,
    /// What the track contains.
    pub kind: TrackKind,
    /// The codec, such as `V_MPEG4/ISO/AVC`, `V_VP9`, `A_OPUS` or
    /// `S_TEXT/UTF8`. The
    /// [Matroska codec specification](https://www.matroska.org/technical/codec_specs.html)
    /// lists them and tells what their frames and `codec_private` look like.
    pub codec_id: String,
    /// What the decoder needs before the first frame.
    pub codec_private: Option<Vec<u8>>,
    /// A name for people to read.
    pub name: Option<String>,
    /// The language as a BCP 47 tag, such as `pt-BR`, if the file has one, or
    /// else as an ISO 639-2 code, such as `por`. `und` stands for unknown.
    pub language: String,
    /// Whether the track can be used at all.
    pub is_enabled: bool,
    /// Whether the track can be chosen without the user asking for it.
    pub is_default: bool,
    /// Whether these are subtitles to show even if the user wants none, for
    /// example because they translate a foreign language.
    pub is_forced: bool,
    /// Whether the track is suitable for users with hearing impairments.
    pub is_for_hearing_impaired: bool,
    /// Whether the track is suitable for users with visual impairments.
    pub is_for_visual_impaired: bool,
    /// Whether the track describes the video in text.
    pub is_text_description: bool,
    /// Whether the track is in the original language of the content.
    pub is_original: bool,
    /// Whether the track contains commentary.
    pub is_commentary: bool,
    /// How long each frame lasts, in nanoseconds.
    pub default_duration: Option<i64>,
    /// How much of the start of the decoded audio is not meant to be heard, in
    /// nanoseconds. It is subtracted from the times of the frames already.
    pub codec_delay: i64,
    /// How much has to be decoded before the output is right after a seek, in
    /// nanoseconds.
    pub seek_pre_roll: i64,
    /// Details of a video track.
    pub video: Option<Video>,
    /// Details of an audio track.
    pub audio: Option<Audio>,
    /// What the [additions](crate::Frame::additions) of the frames are, and
    /// other data for the whole track, such as a Dolby Vision configuration.
    pub addition_mappings: Vec<AdditionMapping>,
    /// Why the frames of this track cannot be read, for example because they
    /// are encrypted. They are left out then.
    pub unsupported: Option<&'static str>,
    /// Factor for the times in blocks, except for that of the cluster.
    pub(crate) timestamp_scale: f64,
    encodings: Vec<Encoding>,
}

/// What a track contains.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[allow(missing_docs)]
pub enum TrackKind {
    Video,
    Audio,
    /// Several kinds in one.
    Complex,
    Logo,
    Subtitle,
    Buttons,
    Control,
    Metadata,
    /// None of those in the specification.
    Other(u64),
}

/// Details of a video track.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Video {
    /// Width of the coded pictures.
    pub pixel_width: u64,
    /// Height of the coded pictures.
    pub pixel_height: u64,
    /// How many pixels to leave out.
    pub crop: Crop,
    /// Width to show the pictures at, after cropping, in `display_unit`.
    pub display_width: Option<u64>,
    /// Height to show the pictures at, after cropping, in `display_unit`.
    pub display_height: Option<u64>,
    /// 0: pixels, 1: centimetres, 2: inches, 3: aspect ratio, 4: unknown.
    pub display_unit: u64,
    /// Whether the video is interlaced, if the file tells.
    pub is_interlaced: Option<bool>,
    /// The order of the fields of interlaced video, as `FieldOrder` in the
    /// specification. 2 stands for unknown.
    pub field_order: u64,
    /// How the pictures for both eyes are stored, as `StereoMode` in the
    /// specification. 0 stands for ordinary video.
    pub stereo_mode: u64,
    /// Whether the frames have an [addition](crate::Frame::additions) with ID 1
    /// that contains transparency, coded like the video itself.
    pub has_alpha: bool,
    /// The pixel format of `V_UNCOMPRESSED`.
    pub fourcc: Option<[u8; 4]>,
    /// How to interpret colours.
    pub colour: Option<Colour>,
    /// How to project the video, for example for 360° video. Its `roll` also
    /// tells how ordinary video has to be rotated.
    pub projection: Option<Projection>,
}

/// Pixels to leave out at each side.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[allow(missing_docs)]
pub struct Crop {
    pub left: u64,
    pub top: u64,
    pub right: u64,
    pub bottom: u64,
}

/// How to interpret colours. The first three are code points of ITU-T H.273,
/// where 2 stands for unspecified.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Colour {
    /// The colours of red, green and blue.
    pub primaries: u64,
    /// The transfer function (gamma).
    pub transfer: u64,
    /// The matrix from RGB to YCbCr.
    pub matrix: u64,
    /// 0: unspecified, 1: limited, 2: full, 3: given by the matrix and the
    /// transfer function.
    pub range: u64,
    /// Bits per sample, or 0 for unspecified.
    pub bits_per_channel: u64,
    /// Horizontal place of chroma samples. 0: unspecified, 1: left, 2: half.
    pub chroma_siting_horizontal: u64,
    /// Vertical place of chroma samples. 0: unspecified, 1: top, 2: half.
    pub chroma_siting_vertical: u64,
    /// The brightest pixel, in cd/m².
    pub max_content_light_level: Option<u64>,
    /// The highest average brightness of a frame, in cd/m².
    pub max_frame_average_light_level: Option<u64>,
    /// The display that the video was mastered on.
    pub mastering: Option<Mastering>,
}

/// The display that a video was mastered on (SMPTE ST 2086).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Mastering {
    /// Chromaticity (x, y) of red, green and blue.
    pub primaries: Option<[(f64, f64); 3]>,
    /// Chromaticity (x, y) of white.
    pub white_point: Option<(f64, f64)>,
    /// Highest luminance in cd/m².
    pub max_luminance: Option<f64>,
    /// Lowest luminance in cd/m².
    pub min_luminance: Option<f64>,
}

/// How to project a video.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Projection {
    /// 0: rectangular, 1: equirectangular, 2: cube map, 3: mesh.
    pub kind: u64,
    /// Data that depends on the kind.
    pub private: Option<Vec<u8>>,
    /// Rotation around the vertical axis, in degrees.
    pub yaw: f64,
    /// Rotation around the horizontal axis, in degrees.
    pub pitch: f64,
    /// Rotation of the picture counter-clockwise, in degrees.
    pub roll: f64,
}

/// Details of an audio track.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Audio {
    /// Samples per second.
    pub sample_rate: f64,
    /// Samples per second after decoding. This is different from `sample_rate`
    /// with spectral band replication (HE-AAC).
    pub output_sample_rate: f64,
    /// Number of channels.
    pub channels: u64,
    /// Bits per sample.
    pub bit_depth: Option<u64>,
}

/// Tells what a kind of [addition](crate::Frame::additions) is.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct AdditionMapping {
    /// The ID of the additions. `None` if this concerns the whole track.
    pub id: Option<u64>,
    /// A name for people to read.
    pub name: Option<String>,
    /// The type, as registered for `BlockAddIDType`.
    pub kind: u64,
    /// Data that depends on the type.
    pub extra_data: Option<Vec<u8>>,
}

/// Something done to the data that has to be undone.
#[derive(Debug, Clone)]
struct Encoding {
    is_for_frames: bool,
    is_for_private: bool,
    method: Method,
}

#[derive(Debug, Clone)]
enum Method {
    /// These bytes were removed from the start.
    Stripped(Vec<u8>),
    Zlib,
}

impl Encoding {
    /// The limit is for the size of decompressed data.
    fn undo(&self, data: Vec<u8>, limit: usize) -> Result<Vec<u8>> {
        match &self.method {
            Method::Stripped(start) => Ok([&start[..], &data].concat()),
            Method::Zlib => inflate::zlib(&data, limit),
        }
    }
}

/// Reads `ContentEncodings`, in the order in which to undo them.
fn encodings(entry: Master) -> std::result::Result<Vec<Encoding>, &'static str> {
    let list = entry.master(id::CONTENT_ENCODINGS).unwrap_or(Master(&[]));
    let mut encodings = Vec::new();
    for encoding in list.masters(id::CONTENT_ENCODING) {
        if encoding.unsigned(id::CONTENT_ENCODING_TYPE).unwrap_or(0) != 0 {
            return Err("encrypted");
        }
        let compression = encoding
            .master(id::CONTENT_COMPRESSION)
            .unwrap_or(Master(&[]));
        let method = match compression.unsigned(id::CONTENT_COMP_ALGO).unwrap_or(0) {
            0 => Method::Zlib,
            1 => return Err("compressed with bzip2"),
            2 => return Err("compressed with LZO"),
            3 => {
                let start = compression.binary(id::CONTENT_COMP_SETTINGS);
                Method::Stripped(start.unwrap_or(&[]).to_vec())
            }
            _ => return Err("compressed in an unknown way"),
        };
        let order = encoding.unsigned(id::CONTENT_ENCODING_ORDER).unwrap_or(0);
        let scope = encoding.unsigned(id::CONTENT_ENCODING_SCOPE).unwrap_or(1);
        let encoding = Encoding {
            is_for_frames: scope & 1 != 0,
            is_for_private: scope & 2 != 0,
            method,
        };
        encodings.push((order, encoding));
    }
    encodings.sort_by_key(|(order, _)| std::cmp::Reverse(*order));
    Ok(encodings.into_iter().map(|(_, e)| e).collect())
}

/// Times are kept as signed numbers, and nothing lasts for 292 years.
pub(crate) fn nanoseconds(value: u64) -> i64 {
    value.try_into().unwrap_or(i64::MAX)
}

impl Track {
    /// Reads the contents of `Tracks`.
    pub(crate) fn read_all(tracks: &[u8]) -> Vec<Track> {
        let mut found: Vec<Track> = Vec::new();
        for track in Master(tracks)
            .masters(id::TRACK_ENTRY)
            .filter_map(Track::read)
        {
            if found.iter().all(|other| other.number != track.number) {
                found.push(track);
            }
        }
        found
    }

    /// Reads a `TrackEntry`. Returns `None` if there is no way to use it.
    fn read(entry: Master) -> Option<Track> {
        let (encodings, mut unsupported) = match encodings(entry) {
            Ok(encodings) => (encodings, None),
            Err(reason) => (Vec::new(), Some(reason)),
        };
        let mut codec_private = entry.binary(id::CODEC_PRIVATE).map(<[u8]>::to_vec);
        for encoding in encodings.iter().filter(|encoding| encoding.is_for_private) {
            codec_private = match codec_private
                .map(|data| encoding.undo(data, PRIVATE_LIMIT))
                .transpose()
            {
                Ok(data) => data,
                Err(_) => {
                    unsupported = Some("damaged codec configuration");
                    None
                }
            };
        }
        let language = entry
            .string(id::LANGUAGE_BCP47)
            .or_else(|| entry.string(id::LANGUAGE));
        let nanoseconds_in = |id| entry.unsigned(id).map(nanoseconds);
        let scale = entry.float(id::TRACK_TIMESTAMP_SCALE);
        let mappings = entry.masters(id::BLOCK_ADDITION_MAPPING);
        Some(Track {
            number: entry.unsigned(id::TRACK_NUMBER)?,
            uid: entry.unsigned(id::TRACK_UID).unwrap_or(0),
            kind: TrackKind::new(entry.unsigned(id::TRACK_TYPE)?),
            codec_id: entry.string(id::CODEC_ID).unwrap_or_default(),
            codec_private,
            name: entry.string(id::NAME),
            language: language.unwrap_or_else(|| "eng".into()),
            is_enabled: entry.flag(id::FLAG_ENABLED, true),
            is_default: entry.flag(id::FLAG_DEFAULT, true),
            is_forced: entry.flag(id::FLAG_FORCED, false),
            is_for_hearing_impaired: entry.flag(id::FLAG_HEARING_IMPAIRED, false),
            is_for_visual_impaired: entry.flag(id::FLAG_VISUAL_IMPAIRED, false),
            is_text_description: entry.flag(id::FLAG_TEXT_DESCRIPTIONS, false),
            is_original: entry.flag(id::FLAG_ORIGINAL, false),
            is_commentary: entry.flag(id::FLAG_COMMENTARY, false),
            default_duration: nanoseconds_in(id::DEFAULT_DURATION).filter(|&time| time != 0),
            codec_delay: nanoseconds_in(id::CODEC_DELAY).unwrap_or(0),
            seek_pre_roll: nanoseconds_in(id::SEEK_PRE_ROLL).unwrap_or(0),
            video: entry.master(id::VIDEO).map(Video::read),
            audio: entry.master(id::AUDIO).map(Audio::read),
            addition_mappings: mappings.map(AdditionMapping::read).collect(),
            unsupported,
            timestamp_scale: scale.filter(|&scale| scale > 0.0).unwrap_or(1.0),
            encodings,
        })
    }

    /// Whether the frames are stored in another way than decoders need them.
    pub(crate) fn has_encoded_frames(&self) -> bool {
        self.encodings.iter().any(|e| e.is_for_frames)
    }

    /// Undoes compression of a frame, up to a limit for its size.
    pub(crate) fn decode(&self, mut data: Vec<u8>, limit: usize) -> Result<Vec<u8>> {
        for encoding in self.encodings.iter().filter(|e| e.is_for_frames) {
            data = encoding.undo(data, limit)?;
        }
        Ok(data)
    }
}

impl TrackKind {
    fn new(number: u64) -> TrackKind {
        match number {
            1 => TrackKind::Video,
            2 => TrackKind::Audio,
            3 => TrackKind::Complex,
            16 => TrackKind::Logo,
            17 => TrackKind::Subtitle,
            18 => TrackKind::Buttons,
            32 => TrackKind::Control,
            33 => TrackKind::Metadata,
            number => TrackKind::Other(number),
        }
    }
}

impl Video {
    fn read(video: Master) -> Video {
        let or_zero = |id| video.unsigned(id).unwrap_or(0);
        let pixel_width = or_zero(id::PIXEL_WIDTH);
        let pixel_height = or_zero(id::PIXEL_HEIGHT);
        let crop = Crop {
            left: or_zero(id::PIXEL_CROP_LEFT),
            top: or_zero(id::PIXEL_CROP_TOP),
            right: or_zero(id::PIXEL_CROP_RIGHT),
            bottom: or_zero(id::PIXEL_CROP_BOTTOM),
        };
        let display_unit = or_zero(id::DISPLAY_UNIT);
        // The default only makes sense in pixels.
        let shown = |size: u64, before: u64, after: u64| {
            let size = size.checked_sub(before)?.checked_sub(after)?;
            (display_unit == 0 && size != 0).then_some(size)
        };
        let display = |id| video.unsigned(id).filter(|&size| size != 0);
        let fourcc = video.binary(id::UNCOMPRESSED_FOURCC);
        Video {
            pixel_width,
            pixel_height,
            crop,
            display_width: display(id::DISPLAY_WIDTH)
                .or_else(|| shown(pixel_width, crop.left, crop.right)),
            display_height: display(id::DISPLAY_HEIGHT)
                .or_else(|| shown(pixel_height, crop.top, crop.bottom)),
            display_unit,
            is_interlaced: match or_zero(id::FLAG_INTERLACED) {
                1 => Some(true),
                2 => Some(false),
                _ => None,
            },
            field_order: video.unsigned(id::FIELD_ORDER).unwrap_or(2),
            stereo_mode: or_zero(id::STEREO_MODE),
            has_alpha: video.flag(id::ALPHA_MODE, false),
            fourcc: fourcc.and_then(|code| code.try_into().ok()),
            colour: video.master(id::COLOUR).map(Colour::read),
            projection: video.master(id::PROJECTION).map(Projection::read),
        }
    }
}

impl Colour {
    fn read(colour: Master) -> Colour {
        const UNSPECIFIED: u64 = 2;
        let or_zero = |id| colour.unsigned(id).unwrap_or(0);
        let code = |id| colour.unsigned(id).unwrap_or(UNSPECIFIED);
        Colour {
            primaries: code(id::PRIMARIES),
            transfer: code(id::TRANSFER_CHARACTERISTICS),
            matrix: code(id::MATRIX_COEFFICIENTS),
            range: or_zero(id::RANGE),
            bits_per_channel: or_zero(id::BITS_PER_CHANNEL),
            chroma_siting_horizontal: or_zero(id::CHROMA_SITING_HORZ),
            chroma_siting_vertical: or_zero(id::CHROMA_SITING_VERT),
            max_content_light_level: colour.unsigned(id::MAX_CLL),
            max_frame_average_light_level: colour.unsigned(id::MAX_FALL),
            mastering: colour.master(id::MASTERING_METADATA).map(Mastering::read),
        }
    }
}

impl Mastering {
    fn read(mastering: Master) -> Mastering {
        let point = |x, y| Some((mastering.float(x)?, mastering.float(y)?));
        let primaries = || {
            Some([
                point(id::PRIMARY_R_X, id::PRIMARY_R_Y)?,
                point(id::PRIMARY_G_X, id::PRIMARY_G_Y)?,
                point(id::PRIMARY_B_X, id::PRIMARY_B_Y)?,
            ])
        };
        Mastering {
            primaries: primaries(),
            white_point: point(id::WHITE_POINT_X, id::WHITE_POINT_Y),
            max_luminance: mastering.float(id::LUMINANCE_MAX),
            min_luminance: mastering.float(id::LUMINANCE_MIN),
        }
    }
}

impl Projection {
    fn read(projection: Master) -> Projection {
        let angle = |id| projection.float(id).unwrap_or(0.0);
        let private = projection.binary(id::PROJECTION_PRIVATE);
        Projection {
            kind: projection.unsigned(id::PROJECTION_TYPE).unwrap_or(0),
            private: private.map(<[u8]>::to_vec),
            yaw: angle(id::PROJECTION_POSE_YAW),
            pitch: angle(id::PROJECTION_POSE_PITCH),
            roll: angle(id::PROJECTION_POSE_ROLL),
        }
    }
}

impl Audio {
    fn read(audio: Master) -> Audio {
        let rate = |id| audio.float(id).filter(|&rate| rate > 0.0);
        let sample_rate = rate(id::SAMPLING_FREQUENCY).unwrap_or(8000.0);
        Audio {
            sample_rate,
            output_sample_rate: rate(id::OUTPUT_SAMPLING_FREQUENCY).unwrap_or(sample_rate),
            channels: audio.unsigned(id::CHANNELS).unwrap_or(1),
            bit_depth: audio.unsigned(id::BIT_DEPTH),
        }
    }
}

impl AdditionMapping {
    fn read(mapping: Master) -> AdditionMapping {
        let extra_data = mapping.binary(id::BLOCK_ADD_ID_EXTRA_DATA);
        AdditionMapping {
            id: mapping.unsigned(id::BLOCK_ADD_ID_VALUE),
            name: mapping.binary(id::BLOCK_ADD_ID_NAME).map(ebml::string),
            kind: mapping.unsigned(id::BLOCK_ADD_ID_TYPE).unwrap_or(0),
            extra_data: extra_data.map(<[u8]>::to_vec),
        }
    }
}
