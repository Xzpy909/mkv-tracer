//! Opening files, reading their frames and seeking.

use std::collections::{HashSet, VecDeque};
use std::io::{Read, Seek};

use crate::block::{Block, Cluster, Walker};
use crate::ebml::{self, Master};
use crate::error::{Error, Result};
use crate::frame::{Addition, Frame, FrameInfo};
use crate::id;
use crate::metadata::{Attachment, Edition, Info, Tag};
use crate::source::{Element, Source};
use crate::track::{Track, TrackKind};

/// What the frames of a block may grow to when they are decompressed.
const DECOMPRESSED_LIMIT: usize = 256 << 20;

/// A Matroska or WebM file.
///
/// Reads are buffered, so there is no need for a
/// [`BufReader`](std::io::BufReader).
pub struct MkvFile<R> {
    source: Source<R>,
    doc_type: String,
    /// Start of the contents of the segment, from which positions count.
    segment: u64,
    /// Nanoseconds per unit of time.
    scale: u64,
    info: Info,
    tracks: Vec<Track>,
    /// For each track, which frames to return.
    states: Vec<State>,
    editions: Vec<Edition>,
    tags: Vec<Tag>,
    attachments: Vec<Attachment>,
    first_cluster: u64,
    cues: Cues,
    walker: Walker,
    /// Frames that were in the same block as the last one.
    pending: VecDeque<Frame>,
}

#[derive(Clone, Copy)]
struct State {
    is_selected: bool,
    start: Start,
}

/// Where the frames of a track start after seeking.
#[derive(Clone, Copy)]
enum Start {
    /// They have started already.
    Now,
    AtKeyFrame,
    /// At the block at this place in the file.
    At(u64),
}

/// The index of the file.
enum Cues {
    None,
    /// Not loaded yet, because it is only needed for seeking.
    At(u64),
    Loaded(Vec<Cue>),
}

/// Tells in which cluster there is a key frame.
#[derive(Clone, Copy)]
struct Cue {
    track: u64,
    /// In units of the file.
    time: u64,
    cluster: u64,
}

/// What is found around the clusters.
#[derive(Default)]
struct Parts {
    info: Option<(Info, u64)>,
    tracks: Option<Vec<Track>>,
    editions: Vec<Edition>,
    tags: Vec<Tag>,
    attachments: Vec<Attachment>,
    cues: Option<u64>,
    /// Places of elements to look at, from `SeekHead`.
    places: Vec<u64>,
    /// Places of elements that were read.
    known: HashSet<u64>,
}

impl Parts {
    /// Reads an element of the segment.
    fn read<R: Read + Seek>(
        &mut self,
        source: &mut Source<R>,
        segment: u64,
        place: u64,
        element: Element,
    ) -> Result<()> {
        if !self.known.insert(place) {
            return Ok(());
        }
        match element.id {
            id::SEEK_HEAD => {
                let data = source.contents(element)?;
                let seeks = Master(&data).masters(id::SEEK);
                // Old files may list all clusters.
                let parts = seeks.filter(|s| s.unsigned(id::SEEK_ID) != Some(id::CLUSTER.into()));
                let positions = parts.filter_map(|seek| seek.unsigned(id::SEEK_POSITION));
                let places = positions.filter_map(|position| segment.checked_add(position));
                self.places.extend(places);
            }
            id::INFO if self.info.is_none() => {
                self.info = Some(Info::read(&source.contents(element)?));
            }
            id::TRACKS if self.tracks.is_none() => {
                let tracks = Track::read_all(&source.contents(element)?);
                self.tracks = Some(tracks).filter(|tracks| !tracks.is_empty());
            }
            id::CHAPTERS => {
                let data = source.contents(element)?;
                self.editions.extend(Edition::read_all(&data));
            }
            id::TAGS => self.tags.extend(Tag::read_all(&source.contents(element)?)),
            id::ATTACHMENTS => read_attachments(source, element, &mut self.attachments)?,
            id::CUES => self.cues = Some(place),
            _ => {}
        }
        Ok(())
    }

    /// Reads the element at a place that something else points to.
    fn read_at<R: Read + Seek>(
        &mut self,
        source: &mut Source<R>,
        segment: u64,
        place: u64,
    ) -> Result<()> {
        let element = source.element(place)?;
        self.read(source, segment, place, element)
    }
}

/// Reads `Attachments`, but not the data of the files.
fn read_attachments<R: Read + Seek>(
    source: &mut Source<R>,
    element: Element,
    attachments: &mut Vec<Attachment>,
) -> Result<()> {
    let mut position = element.start;
    let end = element.end().ok_or(Error::Invalid("attachments"))?;
    while let Some(file) = source.child(&mut position, end)? {
        if file.id != id::ATTACHED_FILE {
            continue;
        }
        let mut attachment = Attachment {
            uid: 0,
            name: String::new(),
            media_type: String::new(),
            description: None,
            place: (file.start, file.start),
        };
        let file_end = position;
        let mut position = file.start;
        while let Some(child) = source.child(&mut position, file_end)? {
            match child.id {
                id::FILE_DATA => attachment.place = (child.start, position),
                id::FILE_UID => {
                    attachment.uid = ebml::unsigned(&source.contents(child)?).unwrap_or(0);
                }
                id::FILE_NAME => attachment.name = ebml::string(&source.contents(child)?),
                id::FILE_MEDIA_TYPE => {
                    attachment.media_type = ebml::string(&source.contents(child)?);
                }
                id::FILE_DESCRIPTION => {
                    attachment.description = Some(ebml::string(&source.contents(child)?));
                }
                _ => {}
            }
        }
        attachments.push(attachment);
    }
    Ok(())
}

/// Passes on errors in reading, but not those in the file.
fn unless_damaged<T>(result: Result<T>) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(Error::Io(error)) => Err(Error::Io(error)),
        Err(_) => Ok(None),
    }
}

/// Reads the EBML header. Returns the type of document, and where the header
/// ends if that is known.
fn read_header<R: Read + Seek>(source: &mut Source<R>) -> Result<(String, Option<u64>)> {
    let mut start = [0; 4];
    if unless_damaged(source.read_at(0, &mut start))?.is_none() || start != id::EBML.to_be_bytes() {
        return Err(Error::UnknownFormat);
    }
    let Some(header) = unless_damaged(source.element(0))? else {
        return Ok(("matroska".into(), None));
    };
    let data = unless_damaged(source.contents(header))?;
    let doc_type = data.and_then(|data| Master(&data).string(id::DOC_TYPE));
    let doc_type = doc_type.unwrap_or_else(|| "matroska".into());
    match &doc_type[..] {
        "matroska" | "webm" => Ok((doc_type, header.end())),
        _ => Err(Error::UnknownFormat),
    }
}

/// Finds the start of the contents of the segment.
fn find_segment<R: Read + Seek>(source: &mut Source<R>, header_end: Option<u64>) -> Result<u64> {
    let mut position = header_end;
    while let Some(place) = position.filter(|&place| place < source.length) {
        let element = unless_damaged(source.element(place))?;
        match element {
            Some(element) if element.id == id::SEGMENT => return Ok(element.start),
            element => position = element.and_then(|element| element.end()),
        }
    }
    match source.find(id::SEGMENT, 4, u64::MAX)? {
        Some(place) => Ok(source.element(place)?.start),
        None => Err(Error::Invalid("nothing after the header")),
    }
}

impl<R: Read + Seek> MkvFile<R> {
    /// Opens a file and reads everything but the frames.
    ///
    /// Damaged parts are left out if the frames can be read without them.
    pub fn open(reader: R) -> Result<MkvFile<R>> {
        // Files have a handful of parts, damaged ones may point anywhere.
        const MAX_PLACES: usize = 64;
        let mut source = Source::new(reader)?;
        let (doc_type, header_end) = read_header(&mut source)?;
        let segment = find_segment(&mut source, header_end)?;

        let mut parts = Parts::default();
        let mut position = segment;
        let mut is_damaged = false;
        while position < source.length {
            let Some(element) = unless_damaged(source.element(position))? else {
                is_damaged = true;
                break;
            };
            if element.id == id::CLUSTER {
                break;
            }
            let part = parts.read(&mut source, segment, position, element);
            is_damaged |= unless_damaged(part)?.is_none();
            match element.end() {
                Some(end) if end <= source.length => position = end,
                _ => {
                    is_damaged = true;
                    break;
                }
            }
        }
        let first_cluster = match is_damaged {
            // Start with the first part that is whole.
            true => source.find(id::CLUSTER, segment, u64::MAX)?,
            false => Some(position),
        };
        let first_cluster = first_cluster.unwrap_or(source.length);
        // This grows if there is another `SeekHead`.
        let mut next = 0;
        while next < parts.places.len().min(MAX_PLACES) {
            let place = parts.places[next];
            unless_damaged(parts.read_at(&mut source, segment, place))?;
            next += 1;
        }
        // The other parts are not worth a search.
        for (id, is_missing) in [
            (id::INFO, parts.info.is_none()),
            (id::TRACKS, parts.tracks.is_none()),
        ] {
            if is_damaged && is_missing {
                if let Some(place) = source.find(id, segment, first_cluster)? {
                    unless_damaged(parts.read_at(&mut source, segment, place))?;
                }
            }
        }

        let tracks = parts.tracks.unwrap_or_default();
        // Files may contain only chapters or tags.
        if tracks.is_empty() && first_cluster < source.length {
            return Err(Error::Invalid("no tracks"));
        }
        let (info, scale) = parts.info.unwrap_or_else(|| Info::read(&[]));
        let state = State {
            is_selected: true,
            start: Start::Now,
        };
        Ok(MkvFile {
            source,
            doc_type,
            segment,
            scale,
            info,
            states: vec![state; tracks.len()],
            tracks,
            editions: parts.editions,
            tags: parts.tags,
            attachments: parts.attachments,
            first_cluster,
            cues: parts.cues.map_or(Cues::None, Cues::At),
            walker: Walker::new(first_cluster),
            pending: VecDeque::new(),
        })
    }

    /// Whether the file says that it is WebM, which is Matroska with fewer
    /// features.
    pub fn is_webm(&self) -> bool {
        self.doc_type == "webm"
    }

    /// General information, such as the title and the duration.
    pub fn info(&self) -> &Info {
        &self.info
    }

    /// The tracks, in the order of the file.
    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    /// The chapters. There are several editions if the chapters can be divided
    /// in different ways.
    pub fn editions(&self) -> &[Edition] {
        &self.editions
    }

    /// The tags of the file and its parts.
    pub fn tags(&self) -> &[Tag] {
        &self.tags
    }

    /// The files inside this file, such as fonts and cover pictures.
    pub fn attachments(&self) -> &[Attachment] {
        &self.attachments
    }

    /// Reads the data of an attachment. This does not change which frame is
    /// next.
    pub fn read_attachment(&mut self, attachment: &Attachment) -> Result<Vec<u8>> {
        let (start, end) = attachment.place;
        self.source.bytes(start, end, u64::MAX)
    }

    /// Chooses the tracks to read frames of. At first these are all tracks.
    ///
    /// The data of other tracks is skipped, which saves time. Choosing a track
    /// in the middle of the file gives its frames from there on, which may not
    /// start with a key frame.
    pub fn select_tracks(&mut self, mut is_selected: impl FnMut(&Track) -> bool) {
        for (track, state) in self.tracks.iter().zip(&mut self.states) {
            state.is_selected = is_selected(track);
        }
        let (tracks, states) = (&self.tracks, &self.states);
        self.pending.retain(|frame| {
            let index = tracks.iter().position(|t| t.number == frame.track());
            index.is_some_and(|index| states[index].is_selected)
        });
    }

    /// Reads the next frame of the selected tracks, or `None` at the end.
    /// Frames come in the order of the file, which is the order to decode them
    /// in.
    ///
    /// After an error it is worth trying again, unless it is [`Error::Io`]:
    /// the damaged part is skipped.
    pub fn next_frame(&mut self) -> Result<Option<Frame>> {
        loop {
            if let Some(frame) = self.pending.pop_front() {
                return Ok(Some(frame));
            }
            let Some((index, block)) = self.next_wanted_block()? else {
                return Ok(None);
            };
            match self.read_frames(index, &block) {
                Ok(frames) => self.pending.extend(frames),
                Err(Error::Io(error)) => {
                    self.walker.go_back_to(&block);
                    return Err(Error::Io(error));
                }
                Err(error) => return Err(error),
            }
            self.states[index].start = Start::Now;
        }
    }

    /// Like [`MkvFile::next_frame`], but without reading the data of the frame.
    /// This finds all frames of a large file much faster, because most of the
    /// file is skipped.
    ///
    /// Only frames that are compressed, or packed together with others, are
    /// read anyway. Both methods can be mixed.
    pub fn next_frame_info(&mut self) -> Result<Option<FrameInfo>> {
        if self.pending.is_empty() {
            let Some((index, block)) = self.next_wanted_block()? else {
                return Ok(None);
            };
            let track = &self.tracks[index];
            let size = match track.has_encoded_frames() {
                true => None,
                false => block.size_of_single()?,
            };
            if let Some(size) = size {
                let info = FrameInfo {
                    track: track.number,
                    time: self.time_of(index, &block),
                    duration: (self.duration_of(index, &block)).or(track.default_duration),
                    is_key: block.is_key,
                    is_invisible: block.is_invisible,
                    size,
                };
                self.states[index].start = Start::Now;
                return Ok(Some(info));
            }
            // The same block again.
            self.walker.go_back_to(&block);
        }
        Ok(self.next_frame()?.map(|frame| frame.info()))
    }

    /// The next block whose frames are to be returned, and the index of its track.
    fn next_wanted_block(&mut self) -> Result<Option<(usize, Block)>> {
        while let Some(block) = self.walker.next_block(&mut self.source)? {
            if let Some(index) = self.wanted_track(&block) {
                return Ok(Some((index, block)));
            }
        }
        Ok(None)
    }

    /// When the first frame of a block starts.
    fn time_of(&self, index: usize, block: &Block) -> Option<i64> {
        let track = &self.tracks[index];
        block_time(track, self.scale, block).map(|time| time.saturating_sub(track.codec_delay))
    }

    /// How long all frames of a block take, if the block tells.
    fn duration_of(&self, index: usize, block: &Block) -> Option<i64> {
        let duration = block.duration? as f64;
        let scale = self.tracks[index].timestamp_scale * self.scale as f64;
        Some((duration * scale).round() as i64)
    }

    /// Returns the index of the track of a block, or `None` if its frames are
    /// not to be returned.
    fn wanted_track(&self, block: &Block) -> Option<usize> {
        let index = self.tracks.iter().position(|t| t.number == block.track)?;
        let (track, state) = (&self.tracks[index], self.states[index]);
        let has_started = match state.start {
            Start::Now => true,
            Start::AtKeyFrame => can_start(track, block),
            Start::At(place) => block.place >= place,
        };
        (has_started && state.is_selected && track.unsupported.is_none()).then_some(index)
    }

    fn read_frames(&mut self, index: usize, block: &Block) -> Result<Vec<Frame>> {
        let track = &self.tracks[index];
        let frames = block.frames(&mut self.source)?;
        let additions = block.additions(&mut self.source)?;
        let count = frames.len();
        let time = self.time_of(index, block);
        let block_duration = self.duration_of(index, block);
        // Where in the block each frame starts, if that can be known.
        let offset = |index: usize| match (track.default_duration, block_duration) {
            _ if index == 0 => Some(0),
            (Some(duration), _) => duration.checked_mul(index as i64),
            (None, Some(total)) => Some(part_of(total, index, count)),
            (None, None) => None,
        };
        let mut left = DECOMPRESSED_LIMIT;
        let mut frames: Vec<Frame> = frames
            .into_iter()
            .enumerate()
            .map(|(index, data)| {
                let data = track.decode(data, left)?;
                left = left.saturating_sub(data.len());
                let duration = match block_duration {
                    Some(total) => {
                        Some(part_of(total, index + 1, count) - part_of(total, index, count))
                    }
                    None => track.default_duration,
                };
                Ok(Frame {
                    track: track.number,
                    time: time.and_then(|time| time.checked_add(offset(index)?)),
                    duration,
                    is_key: block.is_key,
                    is_invisible: block.is_invisible,
                    is_discardable: block.is_discardable,
                    discard_padding: 0,
                    data,
                    additions: Vec::new(),
                })
            })
            .collect::<Result<_>>()?;
        let padded = match block.discard_padding < 0 {
            true => frames.first_mut(),
            false => frames.last_mut(),
        };
        if let Some(frame) = padded {
            frame.discard_padding = block.discard_padding;
        }
        if let Some(frame) = frames.first_mut() {
            let additions = additions.into_iter();
            frame.additions = additions.map(|(id, data)| Addition { id, data }).collect();
        }
        Ok(frames)
    }

    /// Goes to a key frame of a track, so that frames can be decoded and shown
    /// from a time in nanoseconds on.
    ///
    /// This is the last key frame at or before the time that the index of the
    /// file knows. Without an index for the track, it is found by looking into
    /// the file at several places. If there is none before the time, it is the first one. Audio
    /// frames that are packed together count as one.
    ///
    /// The other tracks go on around the same place in the file: video tracks
    /// at their next key frame, others at their next frame. So some frames can
    /// be earlier than the time, and have to be decoded but not shown.
    ///
    /// Reset the decoders after this. If this returns an error, the next frame
    /// is still the same as before.
    pub fn seek(&mut self, track: u64, time: i64) -> Result<()> {
        let index = self.tracks.iter().position(|t| t.number == track);
        let index = index.ok_or(Error::UnknownTrack(track))?;
        let delay = self.tracks[index].codec_delay;
        let found = self.find_key_frame(index, time.saturating_add(delay))?;
        for state in &mut self.states {
            state.start = Start::AtKeyFrame;
        }
        if let Some((_, block)) = found {
            self.states[index].start = Start::At(block);
        }
        let cluster = found.map_or(self.first_cluster, |(cluster, _)| cluster);
        self.walker = Walker::new(cluster);
        self.pending.clear();
        Ok(())
    }

    /// Finds the last key frame at or before a time, which is without codec
    /// delay. Returns the places of its cluster and its block.
    fn find_key_frame(&mut self, index: usize, time: i64) -> Result<Option<(u64, u64)>> {
        self.load_cues()?;
        let Cues::Loaded(cues) = &self.cues else {
            return Ok(None);
        };
        let number = self.tracks[index].number;
        let is_before = |cue: &&Cue| scaled(cue.time, self.scale) <= time;
        let before = || cues.iter().filter(is_before);
        let ours = before().filter(|cue| cue.track == number);
        let ours = ours.max_by_key(|cue| cue.time).map(|cue| cue.cluster);
        // The index may be for another track, but it still tells where to look.
        let low = before().max_by_key(|cue| cue.time);
        let high = cues.iter().filter(|cue| !is_before(cue));
        let high = high.min_by_key(|cue| cue.time);
        let end = self.source.length;
        let low = low.map_or(0, |cue| cue.cluster.min(end));
        let high = high.map_or(end, |cue| cue.cluster.min(end));
        if let Some(cluster) = ours {
            if let Some(block) = self.last_key_frame_in(index, cluster, time)? {
                return Ok(Some((cluster, block)));
            }
        }
        self.search(index, low.max(self.first_cluster), high, time)
    }

    /// Finds the same without an index for the track. The time is expected
    /// between two places.
    fn search(
        &mut self,
        index: usize,
        mut low: u64,
        mut high: u64,
        time: i64,
    ) -> Result<Option<(u64, u64)>> {
        /// Going from cluster to cluster is faster over short distances.
        const SHORT: u64 = 4 << 20;
        while high.saturating_sub(low) > SHORT {
            let middle = low + (high - low) / 2;
            let cluster = Walker::search(&mut self.source, middle, high)?;
            let is_before =
                |cluster: &Cluster| cluster.time.is_some_and(|t| scaled(t, self.scale) <= time);
            match cluster.filter(is_before) {
                Some(cluster) => low = cluster.place,
                None => high = middle,
            }
        }
        if let Some(found) = self.scan(index, low, u64::MAX, time)? {
            return Ok(Some(found));
        }
        // The last key frame is further back. Look at more and more.
        let mut end = low;
        let mut distance = SHORT;
        while end > self.first_cluster {
            let from = end.saturating_sub(distance);
            distance = distance.saturating_mul(2);
            let start = if from <= self.first_cluster {
                self.first_cluster
            } else {
                match Walker::search(&mut self.source, from, end)? {
                    Some(cluster) => cluster.place,
                    None => continue,
                }
            };
            if let Some(found) = self.scan(index, start, end, time)? {
                return Ok(Some(found));
            }
            end = start;
        }
        Ok(None)
    }

    /// Looks for the last key frame at or before a time in the clusters that
    /// start between two places.
    fn scan(
        &mut self,
        index: usize,
        start: u64,
        end: u64,
        time: i64,
    ) -> Result<Option<(u64, u64)>> {
        let mut places = Vec::new();
        let mut walker = Walker::new(start);
        loop {
            match unless_damaged(walker.next_cluster(&mut self.source))? {
                // The walker skips what is damaged.
                None => continue,
                Some(Some(cluster)) if cluster.place < end => {
                    places.push(cluster.place);
                    // Blocks can be a little earlier than their cluster, so
                    // this one is included.
                    if cluster.time.is_some_and(|t| scaled(t, self.scale) > time) {
                        break;
                    }
                }
                Some(_) => break,
            }
        }
        for cluster in places.into_iter().rev() {
            if let Some(block) = self.last_key_frame_in(index, cluster, time)? {
                return Ok(Some((cluster, block)));
            }
        }
        Ok(None)
    }

    fn last_key_frame_in(&mut self, index: usize, cluster: u64, time: i64) -> Result<Option<u64>> {
        let (track, scale) = (&self.tracks[index], self.scale);
        Walker::last_in_cluster(&mut self.source, cluster, |block| {
            block.track == track.number
                && can_start(track, block)
                && block_time(track, scale, block).is_some_and(|t| t <= time)
        })
    }

    /// Makes `cues` a list. It is empty if there is no index or if it is
    /// damaged, because there is another way.
    fn load_cues(&mut self) -> Result<()> {
        let cues = match self.cues {
            Cues::Loaded(_) => return Ok(()),
            Cues::None => None,
            Cues::At(place) => {
                let element = self.source.element(place);
                let data = element.and_then(|element| self.source.contents(element));
                unless_damaged(data)?
            }
        };
        let segment = self.segment;
        let cues = Master(cues.as_deref().unwrap_or(&[]));
        let points = cues.masters(id::CUE_POINT).flat_map(|point| {
            let time = point.unsigned(id::CUE_TIME);
            let positions = point.masters(id::CUE_TRACK_POSITIONS);
            positions.filter_map(move |position| {
                let cluster = position.unsigned(id::CUE_CLUSTER_POSITION)?;
                Some(Cue {
                    track: position.unsigned(id::CUE_TRACK)?,
                    time: time?,
                    cluster: segment.checked_add(cluster)?,
                })
            })
        });
        self.cues = Cues::Loaded(points.collect());
        Ok(())
    }
}

/// Whether decoding can start at a block. Audio and subtitles can start
/// anywhere, and some files do not mark their frames as key frames.
fn can_start(track: &Track, block: &Block) -> bool {
    block.is_key || track.kind != TrackKind::Video
}

fn clamped(time: i128) -> i64 {
    time.clamp(i64::MIN.into(), i64::MAX.into()) as i64
}

fn scaled(time: u64, scale: u64) -> i64 {
    clamped(i128::from(time) * i128::from(scale))
}

/// The time of a block in nanoseconds, if it is known.
fn block_time(track: &Track, scale: u64, block: &Block) -> Option<i64> {
    let cluster = i128::from(block.cluster_time?) * i128::from(scale);
    let own = match track.timestamp_scale == 1.0 {
        true => i128::from(block.time) * i128::from(scale),
        false => (f64::from(block.time) * track.timestamp_scale * scale as f64).round() as i128,
    };
    Some(clamped(cluster.saturating_add(own)))
}

/// `total * index / count`, for positive numbers.
fn part_of(total: i64, index: usize, count: usize) -> i64 {
    (i128::from(total) * index as i128 / count.max(1) as i128) as i64
}
