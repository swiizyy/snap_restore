# snap_restore

A fast Rust CLI tool that organizes your Snapchat memories from a data export. It reads media files from your local `memories/` folder (or downloads them as fallback), composites overlay images automatically, embeds EXIF metadata (date, GPS) in a single batched call, and organizes output by year/month with optional story and album grouping.

## Requirements

- Rust (stable)
- [`exiftool`](https://exiftool.org/) for EXIF metadata embedding:

```sh
brew install exiftool
```

> You can skip the exiftool requirement with `--skip-exif`, but no EXIF metadata will be written.

## Installation

```sh
git clone https://github.com/Swiizyy/snap_restore
cd snap_restore
cargo build --release
```

The compiled binary will be at `./target/release/snap_restore`.

## Getting Your Snapchat Data

1. Open Snapchat → Settings → **My Data**
2. Request your data export and wait for the email
3. Download and extract the ZIP
4. Locate `memories_history.json` and the `memories/` folder inside the export

## Usage

```sh
snap_restore -i path/to/memories_history.json -o output
```

Or with `cargo run`:

```sh
cargo run --release -- -i path/to/memories_history.json -o output
```

## Local Folder Auto-Detection

snap_restore automatically looks for local media files before downloading anything. It searches for `memories/`, `memories 2/`, `memories 3/`, etc. folders adjacent to the JSON file (and one level up), which matches the standard Snapchat export structure:

```
export/
  json/
    memories_history.json
  memories/
    2022-04-30_<UUID>-main.jpg
    2022-04-30_<UUID>-overlay.png   ← composited automatically
    ...
  memories 2/
    ...
```

If a local file is not found, it falls back to downloading from the Snapchat URL.

You can also specify a folder manually with `--local-dir`.

## Overlay Compositing

When a memory has an overlay (text, stickers, filters), the export contains two files: a main image and an overlay (PNG or WebP with transparency). snap_restore detects this automatically and composites them into a single file — whether they come from local folders or a downloaded ZIP.

## Options

| Flag | Default | Description |
|------|---------|-------------|
| `-i, --input` | `memories_history.json` | Input Snapchat export JSON file |
| `-o, --output` | `output` | Output directory |
| `-p, --parallel` | `10` | Number of simultaneous parallel tasks |
| `-r, --retries` | `3` | Maximum retries per file on download failure |
| `-d, --retry-delay` | `2` | Delay in seconds between retries |
| `-v, --log-level` | `info` | Log level: `trace`, `debug`, `info`, `warn`, `error` |
| `--local-dir` | — | Override local media folder (disables auto-detection) |
| `--file-template` | `{prefix}_{date}.{ext}` | File naming template (see below) |
| `--no-progress` | — | Disable the progress bar |
| `--skip-exif` | — | Skip exiftool and EXIF writing |

## File Naming Template

The `--file-template` option controls how output files are named. Three placeholders are available:

| Placeholder | Value |
|-------------|-------|
| `{prefix}` | `IMG` for images, `VID` for videos, `FILE` for others |
| `{date}` | Timestamp in `YYYY-MM-DD_HH-MM-SS` format |
| `{ext}` | File extension (`jpg`, `mp4`, `png`, etc.) |

**Examples:**

```sh
# Default
--file-template "{prefix}_{date}.{ext}"
# → IMG_2023-06-15_10-30-00.jpg

# Date only
--file-template "{date}.{ext}"
# → 2023-06-15_10-30-00.jpg

# Custom prefix
--file-template "snap_{date}.{ext}"
# → snap_2023-06-15_10-30-00.jpg
```

If two files share the same timestamp, a counter is appended automatically: `IMG_2023-06-15_10-30-00_2.jpg`.

## Output Structure

```
output/
  2023/
    2023-06/
      IMG_2023-06-15_10-30-00.jpg
      VID_2023-06-15_14-22-10.mp4
      stories/
        my-story/
          IMG_2023-06-20_09-00-00.jpg
      albums/
        summer-trip/
          IMG_2023-06-21_18-45-00.jpg
```

- Media is grouped by **year** then **year-month**
- Stories are placed under `stories/<story-name>/`
- Albums are placed under `albums/<album-name>/`
- Files with the same timestamp get a numeric suffix (`_2`, `_3`, ...)
- Already-processed files are detected by timestamp and skipped

## EXIF Metadata

EXIF metadata is written to all images in a single batched `exiftool` call at the end, minimising subprocess overhead:

- `DateTimeOriginal` — original capture date from the Snapchat export
- `CreateDate` — same as above
- `GPSLatitude` / `GPSLongitude` — if location data is present in the export

## Supported File Types

File types are detected from magic bytes, not the URL or media type field:

| Format | Detection |
|--------|-----------|
| JPEG | `FF D8 FF` magic bytes |
| PNG | `89 50 4E 47` magic bytes |
| GIF | `47 49 46 38` magic bytes |
| MP4 / MOV | `ftyp` box at offset 4 |
| WebP | `52 49 46 46` (RIFF) magic bytes |
| ZIP | `50 4B 03 04` magic bytes (main + overlay extracted and composited) |

## Summary Output

At the end of each run, snap_restore prints:

```
✅ Succeeded: 31
📂 From local: 31 | 🌐 Downloaded: 0
💾 Total size: 81.03 MB
⏱️  Total time: 0.27s
⚡ Average speed: 305.41 MB/s
```

## Examples

```sh
# Basic usage
snap_restore -i memories_history.json -o ~/Pictures/Snapchat

# More parallelism
snap_restore -i memories_history.json -o output -p 20

# Verbose debug output
snap_restore -i memories_history.json -o output -v debug

# Skip EXIF (no exiftool required)
snap_restore -i memories_history.json -o output --skip-exif

# Custom file naming
snap_restore -i memories_history.json -o output --file-template "{date}.{ext}"

# No progress bar (useful for CI / log files)
snap_restore -i memories_history.json -o output --no-progress
```

## Development

```sh
# Build (release for best performance)
cargo build --release

# Lint
cargo clippy

# Run tests
cargo test
```

## License

MIT
