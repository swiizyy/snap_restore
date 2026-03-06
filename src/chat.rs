use anyhow::Result;
use std::collections::HashMap;
use std::path::Path;

/// Organizes and renames chat_media files into `output_dir/chat_media/YYYY/YYYY-MM/`.
/// Files are expected to be named like `2016-05-14_<anything>.<ext>`.
/// Output names: `IMG_2016-05-14.jpg`, `IMG_2016-05-14_2.jpg`, etc.
/// Files that don't match the pattern are placed in `output_dir/chat_media/unknown/`.
pub fn process_chat_media(chat_media_dir: &str, output_dir: &str) -> Result<(usize, usize)> {
    let src = Path::new(chat_media_dir);
    let mut success = 0usize;
    let mut skipped = 0usize;

    // Count how many files we've already written per (dest_dir, stem) to handle same-day duplicates.
    let mut counters: HashMap<String, usize> = HashMap::new();

    let mut entries: Vec<_> = std::fs::read_dir(src)?
        .flatten()
        .filter(|e| e.path().is_file())
        .collect();
    // Sort by filename for deterministic ordering
    entries.sort_by_key(|e| e.file_name());

    for entry in &entries {
        let src_path = entry.path();
        let filename = src_path.file_name().unwrap().to_string_lossy();

        // Detect extension from original filename
        let orig_ext = src_path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();

        // Parse date prefix YYYY-MM-DD
        let parsed = parse_date_prefix(&filename);

        let (dest_subdir, date_str) = match parsed {
            Some(date) => {
                let year = &date[..4];
                let month = &date[..7];
                (format!("{}/{}", year, month), date)
            }
            None => ("unknown".to_string(), String::new()),
        };

        let dest_dir = Path::new(output_dir)
            .join("chat_media")
            .join(&dest_subdir);
        std::fs::create_dir_all(&dest_dir)?;

        // Build renamed filename: IMG_YYYY-MM-DD.ext or VID_YYYY-MM-DD.ext
        let new_name = if date_str.is_empty() {
            // No date — keep original name to avoid collisions
            filename.to_string()
        } else {
            let prefix = media_prefix(&orig_ext);
            let stem = format!("{}_{}", prefix, date_str);
            let counter_key = format!("{}/{}", dest_subdir, stem);
            let count = counters.entry(counter_key).or_insert(0);
            *count += 1;
            if *count == 1 {
                format!("{}.{}", stem, orig_ext)
            } else {
                format!("{}_{}.{}", stem, count, orig_ext)
            }
        };

        let dest_path = dest_dir.join(&new_name);

        // Skip if already exists with same size (idempotent)
        if dest_path.exists() {
            if let (Ok(src_meta), Ok(dst_meta)) = (src_path.metadata(), dest_path.metadata()) {
                if src_meta.len() == dst_meta.len() {
                    skipped += 1;
                    continue;
                }
            }
        }

        std::fs::copy(&src_path, &dest_path)?;
        success += 1;
    }

    Ok((success, skipped))
}

/// Returns "IMG" for images, "VID" for videos, "FILE" otherwise.
fn media_prefix(ext: &str) -> &'static str {
    match ext {
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" => "IMG",
        "mp4" | "mov" | "avi" | "mkv" | "webm" => "VID",
        _ => "FILE",
    }
}

/// Parses a `YYYY-MM-DD` prefix from a filename, returning it as a String if valid.
fn parse_date_prefix(filename: &str) -> Option<String> {
    if filename.len() < 10 {
        return None;
    }
    let prefix = &filename[..10];
    let b = prefix.as_bytes();
    if b[4] == b'-'
        && b[7] == b'-'
        && b[..4].iter().all(|c| c.is_ascii_digit())
        && b[5..7].iter().all(|c| c.is_ascii_digit())
        && b[8..10].iter().all(|c| c.is_ascii_digit())
    {
        Some(prefix.to_string())
    } else {
        None
    }
}
