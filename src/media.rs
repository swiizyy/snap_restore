use anyhow::{Context, Result};
use indicatif::ProgressBar;
use log::{error, info, warn};
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::io::AsyncWriteExt;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

use crate::cli::Config;
use crate::download::download_with_retry;
use crate::exif::ExifRequest;
use crate::models::{FailedItem, Media, Stats};
use crate::utils::{detect_extension, extract_mid, find_local_files, sanitize_filename};

/// RAII guard that deletes a temp file when dropped.
struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub async fn process_media(
    media: Media,
    config: &Config,
    stats: Arc<Stats>,
    pb: ProgressBar,
) -> Result<()> {
    let result = process_media_impl(&media, config, &stats).await;

    match result {
        Ok((_, MediaSource::Skipped)) => {
            stats.skipped.fetch_add(1, Ordering::Relaxed);
            pb.inc(1);
        }
        Ok((bytes, source)) => {
            stats.success.fetch_add(1, Ordering::Relaxed);
            stats.total_bytes.fetch_add(bytes, Ordering::Relaxed);
            match source {
                MediaSource::Local => { stats.local.fetch_add(1, Ordering::Relaxed); }
                MediaSource::Downloaded => { stats.downloaded.fetch_add(1, Ordering::Relaxed); }
                MediaSource::Skipped => unreachable!(),
            }
            pb.inc(1);
        }
        Err(ref e) => {
            stats.failed.fetch_add(1, Ordering::Relaxed);
            stats.failed_items.lock().unwrap().push(FailedItem {
                url: media.media_download_url.clone(),
                reason: e.to_string(),
            });
            error!("Error for {}: {}", media.media_download_url, e);
            pb.inc(1);
        }
    }

    // Periodic checkpoint save every 100 processed items.
    let count = stats.processed_count.fetch_add(1, Ordering::Relaxed) + 1;
    if count % 100 == 0 {
        let checkpoint_path = PathBuf::from(&config.output_dir).join(".snap_restore_checkpoint.json");
        stats.save_checkpoint(&checkpoint_path);
    }

    Ok(())
}

fn ext_to_prefix(ext: &str) -> &'static str {
    match ext {
        "jpg" | "jpeg" | "png" | "gif" | "webp" => "IMG",
        "mp4" => "VID",
        _ => "FILE",
    }
}

enum MediaSource { Local, Downloaded, Skipped }

enum ResolvedMedia {
    Single(Vec<u8>),
    /// Composited bytes + output extension ("jpg" or "mp4").
    Composited(Vec<u8>, &'static str),
    Multiple(Vec<Vec<u8>>),
}

async fn process_media_impl(media: &Media, config: &Config, stats: &Stats) -> Result<(u64, MediaSource)> {
    // Dedup intra-run by URL
    {
        let mut seen = stats.seen_urls.lock().unwrap();
        if !seen.insert(media.media_download_url.clone()) {
            info!("Duplicate URL, skipping: {}", media.media_download_url);
            return Ok((0, MediaSource::Skipped));
        }
    }

    // Dedup intra-run by mid (UUID): two JSON entries sharing the same UUID
    // (e.g. main + overlay) resolve to the same local files and would produce
    // identical output — skip the second one.
    if let Some(mid) = extract_mid(&media.media_download_url) {
        let mut seen = stats.seen_mids.lock().unwrap();
        if !seen.insert(mid.clone()) {
            info!("Duplicate mid ({}), skipping: {}", mid, media.media_download_url);
            return Ok((0, MediaSource::Skipped));
        }
    }

    let datetime = parse_date(&media.date)?;
    let timestamp = datetime.format("%Y-%m-%d_%H-%M-%S").to_string();

    let mut base_dir = PathBuf::from(&config.output_dir)
        .join(datetime.format("%Y").to_string())
        .join(datetime.format("%Y-%m").to_string());

    if let Some(story) = &media.story {
        base_dir = base_dir.join("stories").join(sanitize_filename(story));
    }

    if let Some(album) = &media.album {
        base_dir = base_dir.join("albums").join(sanitize_filename(album));
    }

    fs::create_dir_all(&base_dir).context("Failed to create directory")?;

    if let Some(existing_path) = is_already_downloaded(&base_dir, &timestamp)? {
        if config.force_reexif && !config.skip_exif {
            let ext = existing_path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if matches!(ext, "jpg" | "jpeg" | "png") {
                stats.exif_queue.lock().unwrap().push(ExifRequest {
                    path: existing_path,
                    date: media.date.clone(),
                    location: media.location.clone(),
                });
            }
        }
        return Ok((0, MediaSource::Local));
    }

    let (result, source) = resolve_media(media, config).await?;

    match result {
        ResolvedMedia::Single(bytes_data) => {
            let size = bytes_data.len() as u64;
            let ext = detect_extension(&bytes_data, &media.media_type);

            if ext == "zip" {
                let bytes = extract_zip(bytes_data, &base_dir, &timestamp, media, config, stats).await?;
                return Ok((bytes, source));
            }

            let file_path = find_available_path(&base_dir, ext_to_prefix(ext), &timestamp, ext, &config.file_template);
            let mut file = tokio::fs::File::create(&file_path).await?;
            file.write_all(&bytes_data).await?;
            file.flush().await?;

            if matches!(ext, "jpg" | "jpeg" | "png") && !config.skip_exif {
                stats.exif_queue.lock().unwrap().push(ExifRequest {
                    path: file_path,
                    date: media.date.clone(),
                    location: media.location.clone(),
                });
            }

            Ok((size, source))
        }
        ResolvedMedia::Composited(composited, ext) => {
            let size = composited.len() as u64;
            let file_path = find_available_path(&base_dir, ext_to_prefix(ext), &timestamp, ext, &config.file_template);
            tokio::fs::write(&file_path, &composited).await?;
            info!("Composited local overlay: {}", file_path.display());
            if matches!(ext, "jpg" | "jpeg" | "png") && !config.skip_exif {
                stats.exif_queue.lock().unwrap().push(ExifRequest {
                    path: file_path,
                    date: media.date.clone(),
                    location: media.location.clone(),
                });
            }
            Ok((size, source))
        }
        ResolvedMedia::Multiple(entries) => {
            let mut total = 0u64;
            for entry_bytes in &entries {
                let ext = detect_extension(entry_bytes, &media.media_type);
                let file_path = find_available_path(&base_dir, ext_to_prefix(ext), &timestamp, ext, &config.file_template);
                tokio::fs::write(&file_path, entry_bytes).await?;
                info!("Extracted local file: {}", file_path.display());
                if matches!(ext, "jpg" | "jpeg" | "png") && !config.skip_exif {
                    stats.exif_queue.lock().unwrap().push(ExifRequest {
                        path: file_path,
                        date: media.date.clone(),
                        location: media.location.clone(),
                    });
                }
                total += entry_bytes.len() as u64;
            }
            Ok((total, source))
        }
    }
}

async fn extract_zip(
    bytes_data: Vec<u8>,
    base_dir: &Path,
    timestamp: &str,
    media: &Media,
    config: &Config,
    stats: &Stats,
) -> Result<u64> {
    let media_type = media.media_type.clone();

    let skip_ffmpeg = config.skip_ffmpeg;

    // Unzip and composite on a blocking thread (CPU-bound).
    let (entries, composited_result) = tokio::task::spawn_blocking(move || -> Result<(Vec<Vec<u8>>, Option<(&'static str, Vec<u8>)>)> {
        let mut archive = zip::ZipArchive::new(Cursor::new(&bytes_data))
            .context("Failed to open ZIP archive")?;

        let mut entries: Vec<Vec<u8>> = Vec::new();
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).context("Failed to read ZIP entry")?;
            if entry.is_dir() { continue; }
            let mut buf = Vec::with_capacity(entry.size() as usize);
            entry.read_to_end(&mut buf).context("Failed to read ZIP entry contents")?;
            entries.push(buf);
        }

        let composited = if entries.len() == 2 {
            // Try image composite first.
            if let Some(c) = try_composite_overlay(&entries[0], &entries[1])
                .or_else(|| try_composite_overlay(&entries[1], &entries[0]))
            {
                Some(("jpg", c))
            } else if !skip_ffmpeg {
                // Fall back to video composite.
                try_composite_video_overlay(&entries[0], &entries[1])
                    .or_else(|| try_composite_video_overlay(&entries[1], &entries[0]))
                    .map(|c| ("mp4", c))
            } else {
                None
            }
        } else {
            None
        };

        // Keep entries only if no composite (avoid cloning data unnecessarily).
        if composited.is_some() { Ok((vec![], composited)) } else { Ok((entries, None)) }
    }).await??;

    if let Some((ext, composited)) = composited_result {
        let file_path = find_available_path(base_dir, ext_to_prefix(ext), timestamp, ext, &config.file_template);
        tokio::fs::write(&file_path, &composited).await.context("Failed to write composited file")?;
        info!("Composited overlay: {}", file_path.display());
        if matches!(ext, "jpg" | "jpeg" | "png") && !config.skip_exif {
            stats.exif_queue.lock().unwrap().push(ExifRequest {
                path: file_path,
                date: media.date.clone(),
                location: media.location.clone(),
            });
        }
        return Ok(composited.len() as u64);
    }

    let mut total = 0u64;
    for entry_bytes in &entries {
        let ext = detect_extension(entry_bytes, &media_type);
        let file_path = find_available_path(base_dir, ext_to_prefix(ext), timestamp, ext, &config.file_template);
        tokio::fs::write(&file_path, entry_bytes).await.context("Failed to write extracted file")?;
        info!("Extracted: {}", file_path.display());
        if matches!(ext, "jpg" | "jpeg" | "png") && !config.skip_exif {
            stats.exif_queue.lock().unwrap().push(ExifRequest {
                path: file_path,
                date: media.date.clone(),
                location: media.location.clone(),
            });
        }
        total += entry_bytes.len() as u64;
    }

    Ok(total)
}

/// Attempts to composite `overlay_bytes` (must be a PNG with alpha) on top of `main_bytes`
/// (must be a JPEG or PNG). Returns the composited JPEG bytes on success.
fn try_composite_overlay(main_bytes: &[u8], overlay_bytes: &[u8]) -> Option<Vec<u8>> {
    use image::{DynamicImage, ImageFormat, imageops};

    // Main must be JPEG or PNG.
    let main_fmt = image::guess_format(main_bytes).ok()?;
    if !matches!(main_fmt, ImageFormat::Jpeg | ImageFormat::Png) {
        return None;
    }

    // Overlay must be PNG or WebP.
    if !matches!(image::guess_format(overlay_bytes).ok()?, ImageFormat::Png | ImageFormat::WebP) {
        return None;
    }

    let main_img = image::load_from_memory(main_bytes).ok()?;
    let overlay_img = image::load_from_memory(overlay_bytes).ok()?;

    // Overlay must have an alpha channel to be a real overlay.
    if !matches!(overlay_img, DynamicImage::ImageRgba8(_) | DynamicImage::ImageRgba16(_)) {
        return None;
    }

    let (w, h) = (main_img.width(), main_img.height());
    let mut base = main_img.to_rgba8();
    let overlay_rgba = if overlay_img.width() == w && overlay_img.height() == h {
        overlay_img.to_rgba8()
    } else {
        overlay_img.resize_exact(w, h, image::imageops::FilterType::Triangle).to_rgba8()
    };

    imageops::overlay(&mut base, &overlay_rgba, 0, 0);

    // Encode as JPEG.
    let mut out = std::io::Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(base)
        .to_rgb8()
        .write_to(&mut out, ImageFormat::Jpeg)
        .ok()?;

    Some(out.into_inner())
}

/// Composites `overlay_bytes` (PNG/WebP with alpha) onto `main_bytes` (MP4 video)
/// using ffmpeg. Returns the composited MP4 bytes on success.
fn try_composite_video_overlay(main_bytes: &[u8], overlay_bytes: &[u8]) -> Option<Vec<u8>> {
    use image::ImageFormat;

    // Main must look like an MP4 (ftyp box at offset 4).
    if main_bytes.len() < 8 || &main_bytes[4..8] != b"ftyp" {
        return None;
    }

    // Overlay must be PNG or WebP.
    if !matches!(image::guess_format(overlay_bytes).ok()?, ImageFormat::Png | ImageFormat::WebP) {
        return None;
    }

    let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = std::env::temp_dir();
    let in_video   = tmp.join(format!("snap_restore_{id}_main.mp4"));
    let in_overlay = tmp.join(format!("snap_restore_{id}_overlay.png"));
    let out_video  = tmp.join(format!("snap_restore_{id}_out.mp4"));

    std::fs::write(&in_video, main_bytes).ok()?;
    std::fs::write(&in_overlay, overlay_bytes).ok()?;

    // RAII guards ensure temp files are deleted even if ffmpeg fails.
    let _tmp_in_video   = TempFile(in_video.clone());
    let _tmp_in_overlay = TempFile(in_overlay.clone());
    let _tmp_out_video  = TempFile(out_video.clone());

    let status = std::process::Command::new("ffmpeg")
        .arg("-y")
        .arg("-i").arg(&in_video)
        .arg("-i").arg(&in_overlay)
        .arg("-filter_complex")
        // scale2ref scales the overlay to the video dimensions, then overlay at (0,0).
        .arg("[1:v][0:v]scale2ref[ov][base];[base][ov]overlay=0:0")
        .arg("-c:a").arg("copy")
        .arg(&out_video)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .ok()?;

    if !status.success() {
        return None;
    }

    std::fs::read(&out_video).ok()
}

async fn resolve_media(media: &Media, config: &Config) -> Result<(ResolvedMedia, MediaSource)> {
    if !config.local_dirs.is_empty() {
        if let Some(mid) = extract_mid(&media.media_download_url) {
            let local_files = find_local_files(&config.local_dirs, &mid);
            match local_files.len() {
                0 => {
                    warn!("Local file not found for mid={}, falling back to download", mid);
                }
                1 => {
                    info!("Using local file: {}", local_files[0].display());
                    let data = tokio::fs::read(&local_files[0]).await?;
                    return Ok((ResolvedMedia::Single(data), MediaSource::Local));
                }
                _ => {
                    let mut files_bytes = Vec::with_capacity(local_files.len());
                    for p in &local_files {
                        files_bytes.push(tokio::fs::read(p).await?);
                    }

                    let skip_ffmpeg = config.skip_ffmpeg;
                    let (result, files_bytes) = tokio::task::spawn_blocking(move || {
                        for i in 0..files_bytes.len() {
                            for j in 0..files_bytes.len() {
                                if i == j { continue; }
                                if let Some(c) = try_composite_overlay(&files_bytes[i], &files_bytes[j]) {
                                    return (Some(("jpg", c)), files_bytes);
                                }
                                if !skip_ffmpeg {
                                    if let Some(c) = try_composite_video_overlay(&files_bytes[i], &files_bytes[j]) {
                                        return (Some(("mp4", c)), files_bytes);
                                    }
                                }
                            }
                        }
                        (None, files_bytes)
                    }).await?;

                    if let Some((ext, composited)) = result {
                        info!("Composited local overlay for mid={} ({})", mid, ext);
                        return Ok((ResolvedMedia::Composited(composited, ext), MediaSource::Local));
                    }

                    // Composite not possible (e.g. video + overlay): save all files separately.
                    info!("Saving {} local files separately for mid={} (no composite)", files_bytes.len(), mid);
                    return Ok((ResolvedMedia::Multiple(files_bytes), MediaSource::Local));
                }
            }
        }
    }
    let (data, _size) = download_with_retry(
        &media.media_download_url,
        config.max_retries,
        config.retry_delay,
        &config.http_client,
    ).await?;
    Ok((ResolvedMedia::Single(data), MediaSource::Downloaded))
}

fn parse_date(date: &str) -> Result<chrono::DateTime<chrono::FixedOffset>> {
    use chrono::DateTime;

    if let Ok(dt) = DateTime::parse_from_rfc3339(date) {
        return Ok(dt);
    }

    if let Ok(dt) = DateTime::parse_from_rfc3339(&format!("{}Z", date.trim_end_matches('Z'))) {
        return Ok(dt);
    }

    if let Ok(timestamp_ms) = date.parse::<i64>() {
        let dt = DateTime::from_timestamp(timestamp_ms / 1000, 0)
            .context("Invalid timestamp")?;
        return Ok(dt.fixed_offset());
    }

    if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(date, "%Y-%m-%d %H:%M:%S UTC") {
        return Ok(
            chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(dt, chrono::Utc)
                .fixed_offset(),
        );
    }

    anyhow::bail!("Invalid date format: {}", date)
}

fn is_already_downloaded(base_dir: &Path, timestamp: &str) -> Result<Option<PathBuf>> {
    if let Ok(entries) = fs::read_dir(base_dir) {
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str() {
                if name.contains(timestamp) {
                    info!("File already exists, skipping: {}", name);
                    return Ok(Some(entry.path()));
                }
            }
        }
    }
    Ok(None)
}

fn apply_template(template: &str, prefix: &str, date: &str, ext: &str) -> String {
    template
        .replace("{prefix}", prefix)
        .replace("{date}", date)
        .replace("{ext}", ext)
}

fn find_available_path(base_dir: &Path, prefix: &str, timestamp: &str, ext: &str, template: &str) -> PathBuf {
    let name = apply_template(template, prefix, timestamp, ext);
    let path = base_dir.join(&name);
    if !path.exists() {
        return path;
    }
    let ext_suffix = format!(".{}", ext);
    let base = name.strip_suffix(&ext_suffix).unwrap_or(&name).to_string();
    let mut counter = 2u32;
    loop {
        let path = base_dir.join(format!("{}_{}.{}", base, counter, ext));
        if !path.exists() {
            return path;
        }
        counter += 1;
    }
}
