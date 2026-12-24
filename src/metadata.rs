//! What a file contains besides tracks: general information, chapters, tags
//! and attachments.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::ebml::Master;
use crate::id;
use crate::track::nanoseconds;

/// Chapters and tags can contain others. Nothing sensible goes deeper than
/// this, and damaged files must not cause a stack overflow.
const MAX_DEPTH: u32 = 16;

/// General information about a file.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct Info {
    /// The title.
    pub title: Option<String>,
    /// How long the file plays, in nanoseconds. Live recordings do not tell.
    pub duration: Option<i64>,
    /// When the file was made.
    pub date: Option<SystemTime>,
    /// The library that wrote the file.
    pub muxing_app: Option<String>,
    /// The application that wrote the file.
    pub writing_app: Option<String>,
    /// Identifies this file, so that others can refer to it.
    pub uuid: Option<Vec<u8>>,
    /// The file to play before this one.
    pub previous_uuid: Option<Vec<u8>>,
    /// The file to play after this one.
    pub next_uuid: Option<Vec<u8>>,
}

/// A set of chapters. Most files have only one.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Edition {
    /// The number that tags refer to.
    pub uid: Option<u64>,
    /// Whether not to show this edition to users.
    pub is_hidden: bool,
    /// Whether to use this edition if the user chose none.
    pub is_default: bool,
    /// Whether to play just the chapters, in the order they are listed.
    pub is_ordered: bool,
    /// The chapters.
    pub chapters: Vec<Chapter>,
}

/// A chapter.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Chapter {
    /// The number that tags refer to.
    pub uid: u64,
    /// Another identifier, used by WebVTT.
    pub string_uid: Option<String>,
    /// The start in nanoseconds.
    pub start: i64,
    /// The end in nanoseconds.
    pub end: Option<i64>,
    /// Whether not to show this chapter to users.
    pub is_hidden: bool,
    /// Whether to play this chapter.
    pub is_enabled: bool,
    /// Names for people to read, in different languages.
    pub names: Vec<ChapterName>,
    /// The file that contains this chapter, if it is another one.
    pub file_uuid: Option<Vec<u8>>,
    /// The edition to play from that file.
    pub file_edition_uid: Option<u64>,
    /// The chapters inside this one.
    pub chapters: Vec<Chapter>,
}

/// The name of a chapter.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ChapterName {
    /// The name.
    pub text: String,
    /// The languages of the name, as BCP 47 tags if the file has them, or else
    /// as ISO 639-2 codes.
    pub languages: Vec<String>,
}

/// Tags for the whole file or for parts of it.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Tag {
    /// What the tags are about. The usual meaning is 70: collection, 60:
    /// season or volume, 50: film, episode or album, 40: part, 30: track or
    /// chapter, 20: scene, 10: shot.
    pub level: u64,
    /// A name for the level, such as `ALBUM`.
    pub level_name: Option<String>,
    /// The tracks concerned. The tags are about the whole file if this and the
    /// other lists are empty.
    pub track_uids: Vec<u64>,
    /// The editions concerned.
    pub edition_uids: Vec<u64>,
    /// The chapters concerned.
    pub chapter_uids: Vec<u64>,
    /// The attachments concerned.
    pub attachment_uids: Vec<u64>,
    /// The tags themselves.
    pub entries: Vec<TagEntry>,
}

/// One tag.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct TagEntry {
    /// The name, such as `TITLE` or `DATE_RELEASED`.
    pub name: String,
    /// The value, if it is text.
    pub text: Option<String>,
    /// The value, if it is not text.
    pub binary: Option<Vec<u8>>,
    /// The language as a BCP 47 tag, if the file has one, or else as an ISO
    /// 639-2 code. `und` stands for unknown.
    pub language: String,
    /// Whether this is the original or default language.
    pub is_default: bool,
    /// Tags about this one.
    pub entries: Vec<TagEntry>,
}

/// A file inside the file, such as a font or a cover picture. Its data can be
/// read with [`MkvFile::read_attachment`](crate::MkvFile::read_attachment).
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Attachment {
    /// The number that tags refer to.
    pub uid: u64,
    /// The file name. It can be anything, so check it before you use it as a
    /// path.
    pub name: String,
    /// The media type, such as `font/ttf` or `image/jpeg`.
    pub media_type: String,
    /// A description for people to read.
    pub description: Option<String>,
    /// Where the data starts and ends.
    pub(crate) place: (u64, u64),
}

impl Attachment {
    /// The size of its data in bytes.
    pub fn size(&self) -> u64 {
        self.place.1 - self.place.0
    }
}

fn binary(master: Master, id: u32) -> Option<Vec<u8>> {
    master.binary(id).map(<[u8]>::to_vec)
}

/// Dates are nanoseconds since the start of 2001.
fn date(nanoseconds: i64) -> Option<SystemTime> {
    const YEAR_2001: Duration = Duration::from_secs(978_307_200);
    let distance = Duration::from_nanos(nanoseconds.unsigned_abs());
    let start = UNIX_EPOCH.checked_add(YEAR_2001)?;
    match nanoseconds < 0 {
        true => start.checked_sub(distance),
        false => start.checked_add(distance),
    }
}

impl Info {
    /// Reads the contents of `Info`. Also returns the nanoseconds per unit of
    /// time in this file.
    pub(crate) fn read(info: &[u8]) -> (Info, u64) {
        const DEFAULT_SCALE: u64 = 1_000_000;
        let info = Master(info);
        let scale = info
            .unsigned(id::TIMESTAMP_SCALE)
            .filter(|&scale| scale != 0)
            .unwrap_or(DEFAULT_SCALE);
        let duration = info.float(id::DURATION).filter(|&time| time > 0.0);
        let info = Info {
            title: info.string(id::TITLE),
            duration: duration.map(|time| (time * scale as f64).round() as i64),
            date: info.signed(id::DATE_UTC).and_then(date),
            muxing_app: info.string(id::MUXING_APP),
            writing_app: info.string(id::WRITING_APP),
            uuid: binary(info, id::SEGMENT_UUID),
            previous_uuid: binary(info, id::PREV_UUID),
            next_uuid: binary(info, id::NEXT_UUID),
        };
        (info, scale)
    }
}

impl Edition {
    /// Reads the contents of `Chapters`.
    pub(crate) fn read_all(chapters: &[u8]) -> impl Iterator<Item = Edition> {
        let entries = Master(chapters).masters(id::EDITION_ENTRY);
        entries.map(|edition| Edition {
            uid: edition.unsigned(id::EDITION_UID),
            is_hidden: edition.flag(id::EDITION_FLAG_HIDDEN, false),
            is_default: edition.flag(id::EDITION_FLAG_DEFAULT, false),
            is_ordered: edition.flag(id::EDITION_FLAG_ORDERED, false),
            chapters: Chapter::read_all(edition, MAX_DEPTH),
        })
    }
}

impl Chapter {
    fn read_all(parent: Master, depth: u32) -> Vec<Chapter> {
        if depth == 0 {
            return Vec::new();
        }
        let atoms = parent.masters(id::CHAPTER_ATOM);
        atoms
            .map(|chapter| Chapter {
                uid: chapter.unsigned(id::CHAPTER_UID).unwrap_or(0),
                string_uid: chapter.string(id::CHAPTER_STRING_UID),
                start: nanoseconds(chapter.unsigned(id::CHAPTER_TIME_START).unwrap_or(0)),
                end: chapter.unsigned(id::CHAPTER_TIME_END).map(nanoseconds),
                is_hidden: chapter.flag(id::CHAPTER_FLAG_HIDDEN, false),
                is_enabled: chapter.flag(id::CHAPTER_FLAG_ENABLED, true),
                names: chapter
                    .masters(id::CHAPTER_DISPLAY)
                    .map(ChapterName::read)
                    .collect(),
                file_uuid: binary(chapter, id::CHAPTER_SEGMENT_UUID),
                file_edition_uid: chapter.unsigned(id::CHAPTER_SEGMENT_EDITION_UID),
                chapters: Chapter::read_all(chapter, depth - 1),
            })
            .collect()
    }
}

impl ChapterName {
    fn read(display: Master) -> ChapterName {
        let languages = |id| -> Vec<String> { display.all(id).map(crate::ebml::string).collect() };
        let mut found = languages(id::CHAP_LANGUAGE_BCP47);
        if found.is_empty() {
            found = languages(id::CHAP_LANGUAGE);
        }
        if found.is_empty() {
            found.push("eng".into());
        }
        ChapterName {
            text: display.string(id::CHAP_STRING).unwrap_or_default(),
            languages: found,
        }
    }
}

impl Tag {
    /// Reads the contents of `Tags`.
    pub(crate) fn read_all(tags: &[u8]) -> impl Iterator<Item = Tag> {
        Master(tags).masters(id::TAG).map(|tag| {
            let targets = tag.master(id::TARGETS).unwrap_or(Master(&[]));
            let uids = |id| {
                let uids = targets.all(id).filter_map(crate::ebml::unsigned);
                // 0 stands for all of them.
                uids.filter(|&uid| uid != 0).collect()
            };
            Tag {
                level: targets.unsigned(id::TARGET_TYPE_VALUE).unwrap_or(50),
                level_name: targets.string(id::TARGET_TYPE),
                track_uids: uids(id::TAG_TRACK_UID),
                edition_uids: uids(id::TAG_EDITION_UID),
                chapter_uids: uids(id::TAG_CHAPTER_UID),
                attachment_uids: uids(id::TAG_ATTACHMENT_UID),
                entries: TagEntry::read_all(tag, MAX_DEPTH),
            }
        })
    }
}

impl TagEntry {
    fn read_all(parent: Master, depth: u32) -> Vec<TagEntry> {
        if depth == 0 {
            return Vec::new();
        }
        let tags = parent.masters(id::SIMPLE_TAG);
        tags.map(|tag| {
            let language = tag
                .string(id::TAG_LANGUAGE_BCP47)
                .or_else(|| tag.string(id::TAG_LANGUAGE));
            TagEntry {
                name: tag.string(id::TAG_NAME).unwrap_or_default(),
                text: tag.string(id::TAG_STRING),
                binary: binary(tag, id::TAG_BINARY),
                language: language.unwrap_or_else(|| "und".into()),
                is_default: tag.flag(id::TAG_DEFAULT, true),
                entries: TagEntry::read_all(tag, depth - 1),
            }
        })
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        let seconds = |time: SystemTime| time.duration_since(UNIX_EPOCH).unwrap().as_secs();
        assert_eq!(seconds(date(0).unwrap()), 978_307_200);
        assert_eq!(seconds(date(-2_000_000_000).unwrap()), 978_307_198);
        assert_eq!(seconds(date(5_000_000_000).unwrap()), 978_307_205);
    }

    #[test]
    fn deep_nesting_ends() {
        // Tags inside each other, a hundred thousand deep.
        let mut data = Vec::new();
        for _ in 0..100_000 {
            let size = data.len() as u32 | 0x1000_0000;
            let header = [0x67c8_0000 | size >> 16, size << 16].map(u32::to_be_bytes);
            // From the inside to the outside, so everything is backwards.
            data.extend(header.as_flattened()[..6].iter().rev());
        }
        data.reverse();
        let entries = TagEntry::read_all(Master(&data), MAX_DEPTH);
        let depth = |mut entries: &[TagEntry]| {
            let mut depth = 0;
            while let Some(entry) = entries.first() {
                entries = &entry.entries;
                depth += 1;
            }
            depth
        };
        assert_eq!(depth(&entries), MAX_DEPTH);
    }
}
