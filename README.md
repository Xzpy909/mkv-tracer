<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/mkv-tracer-logo-dark.svg">
    <img src="assets/mkv-tracer-logo-light.svg" alt="mkv-tracer" width="480">
  </picture>
</p>

# mkv-tracer

A reader for MKV (Matroska) and WebM files in safe Rust, with no dependencies.
It takes files apart into tracks and frames, for a decoder to work on. It does
not decode the frames, and it does not write files. It is written from the
public specifications (RFC 9559 and RFC 8794).

## What works

| | |
|---|---|
| Tracks | Video, audio, subtitles and others, of any codec, with their properties: codec configuration, language, flags, size, cropping, colours, HDR, rotation, sample rate, channels |
| Frames | In the order of the file, with time, duration and key frame flag |
| Packing | Several frames in a block (all kinds of lacing) |
| Compression | Header stripping and zlib |
| Additions | Transparency of VP8 and VP9, HDR10+ metadata and others |
| Quick look | All frames without their data, so that most of the file is not read |
| Seeking | To key frames, with or without an index in the file |
| Live recordings | Files without index, duration or sizes |
| Other parts | Title and other information, chapters, tags, attachments |

Damaged parts give an error, and reading goes on after them.

Frames that are encrypted or compressed with bzip2 or LZO are left out, and
`Track::unsupported` tells why. Files that refer to other files (linked segments)
are read as they are, and it is up to the app to open the others.

## Use

```rust
use mkv_tracer::{MkvFile, TrackKind};

let mut file = MkvFile::open(std::fs::File::open("clip.mkv")?)?;
let video = file.tracks().iter().find(|t| t.kind == TrackKind::Video);
let video = video.ok_or("no video")?.number;
file.select_tracks(|track| track.number == video);
while let Some(frame) = file.next_frame()? {
    // frame.time() is in nanoseconds, frame.data() is for the decoder.
}
```

`examples/frames.rs` lists the tracks and frames of a file:

```sh
cargo run --release --example frames -- clip.mkv
```

`examples/bench.rs` measures how fast a file is read and searched, and how much
is asked of the disk for that.

### With r264-tracer

For H.264 video (`V_MPEG4/ISO/AVC`), the decoder takes everything as it is:

```rust
let mut decoder = r264_tracer::Decoder::new();
decoder.configure(track.codec_private.as_deref().ok_or("no configuration")?)?;
while let Some(frame) = file.next_frame()? {
    decoder.decode_sample(frame.data(), frame.time())?;
    while let Some(picture) = decoder.next_frame() {
        // picture.timestamp() is the time to show it.
    }
}
decoder.flush();
// Take the last pictures with `next_frame()`.
```

After `file.seek(...)`, call `decoder.reset()`. The first pictures can be earlier
than the time asked for, so skip those.

## Tests

```sh
cargo test
# Reads a million damaged files:
cargo test --profile fuzz --test fuzz -- --ignored --nocapture
```

The clips in `tests/data` are test patterns. `generate.sh` made them with FFmpeg
and MKVToolNix, and ffprobe listed the frames that the tests expect.

## License

[MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), as you prefer.
The copyright line is in [NOTICE](NOTICE).
