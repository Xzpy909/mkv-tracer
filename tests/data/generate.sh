#!/bin/sh
# Makes the clips in this folder with FFmpeg and MKVToolNix, and lists their
# frames with ffprobe. Everything in them is a test pattern or made up.
set -eu
cd "$(dirname "$0")"
temp=$(mktemp -d)
trap 'rm -r "$temp"' EXIT
quiet="-hide_banner -loglevel error -y"
exact="-fflags +bitexact -flags:v +bitexact -flags:a +bitexact"
video="-f lavfi -i testsrc2=size=64x48:rate=25:duration=2"
audio="-f lavfi -i sine=frequency=330:sample_rate=48000:duration=2"

# H.264 with B-frames, and AAC.
ffmpeg $quiet $video $audio $exact -c:v libx264 -preset slow -crf 40 -g 12 \
    -pix_fmt yuv420p -c:a aac -b:a 24k clip.mkv
# The same as a live recording: no index and no sizes of clusters.
ffmpeg $quiet -i clip.mkv $exact -c copy -live 1 -cluster_time_limit 500 \
    -f matroska - | cat > live.mkv
# VP9 and Opus.
ffmpeg $quiet $video $audio $exact -c:v libvpx-vp9 -b:v 20k -g 12 \
    -c:a libopus -b:a 16k clip.webm
# VP8 with transparency.
ffmpeg $quiet -f lavfi -i "testsrc2=size=64x48:rate=25:duration=0.4,format=yuva420p,geq=lum='lum(X,Y)':a='4*X'" \
    $exact -c:v libvpx -b:v 20k -auto-alt-ref 0 alpha.webm

# Made by mkvmerge: laced MP3, compressed subtitles, chapters, tags and
# attachments.
ffmpeg $quiet $audio $exact -write_xing 0 -id3v2_version 0 -c:a libmp3lame -b:a 32k "$temp/tone.mp3"
cat > "$temp/subtitles.srt" <<'END'
1
00:00:00,200 --> 00:00:00,900
The moon is late.

2
00:00:01,000 --> 00:00:01,750
Then we start <i>without</i> it.
END
cat > "$temp/chapters.xml" <<'END'
<?xml version="1.0"?>
<Chapters>
  <EditionEntry>
    <EditionUID>7</EditionUID>
    <ChapterAtom>
      <ChapterUID>71</ChapterUID>
      <ChapterTimeStart>00:00:00.000</ChapterTimeStart>
      <ChapterTimeEnd>00:00:01.000</ChapterTimeEnd>
      <ChapterDisplay>
        <ChapterString>Waiting</ChapterString>
        <ChapterLanguage>eng</ChapterLanguage>
      </ChapterDisplay>
      <ChapterDisplay>
        <ChapterString>En attendant</ChapterString>
        <ChapterLanguage>fre</ChapterLanguage>
      </ChapterDisplay>
      <ChapterAtom>
        <ChapterUID>711</ChapterUID>
        <ChapterTimeStart>00:00:00.500</ChapterTimeStart>
      </ChapterAtom>
    </ChapterAtom>
    <ChapterAtom>
      <ChapterUID>72</ChapterUID>
      <ChapterTimeStart>00:00:01.000</ChapterTimeStart>
      <ChapterDisplay>
        <ChapterString>Starting</ChapterString>
        <ChapterLanguage>eng</ChapterLanguage>
      </ChapterDisplay>
    </ChapterAtom>
  </EditionEntry>
</Chapters>
END
cat > "$temp/tags.xml" <<'END'
<?xml version="1.0"?>
<Tags>
  <Tag>
    <Targets><TargetTypeValue>70</TargetTypeValue><TargetType>COLLECTION</TargetType></Targets>
    <Simple>
      <Name>TITLE</Name><String>Moonforge</String><TagLanguage>eng</TagLanguage>
      <Simple><Name>SORT_WITH</Name><String>moonforge</String></Simple>
    </Simple>
  </Tag>
</Tags>
END
printf 'Notes on Moonforge\n' > "$temp/notes.txt"
mkvmerge --quiet --deterministic moonforge --output merged.mkv --title Moonforge \
    --chapters "$temp/chapters.xml" --global-tags "$temp/tags.xml" \
    --attachment-description Notes --attachment-mime-type text/plain \
    --attach-file "$temp/notes.txt" \
    --no-audio clip.mkv --language 0:fre "$temp/tone.mp3" \
    --compression 0:zlib --language 0:pt-BR --track-name 0:Signs \
    --forced-display-flag 0:yes "$temp/subtitles.srt"

for clip in clip.mkv live.mkv clip.webm alpha.webm merged.mkv; do
    # Track, time and duration in milliseconds, flags, size, checksum.
    ffprobe -loglevel error -show_packets -show_data_hash crc32 -of csv=p=0 \
        -show_entries packet=stream_index,pts,duration,size,flags,data_hash \
        "$clip" | sed 's/CRC32://; s/,*$//; s/,side_data.*//' > "$clip.frames"
done
