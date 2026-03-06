/// Given the root of a Snapchat export folder, returns:
/// - the path to `memories_history.json` (searched inside `json/` first, then at root)
/// - the list of `memories/`, `memories 2/`, ... folders at root level
/// - the optional `chat_media/` folder path
pub fn resolve_export_root(
    root: &std::path::Path,
) -> anyhow::Result<(String, Vec<String>, Vec<String>)> {
    // 1. Find the JSON file
    let json_path = {
        // Try json/memories_history.json first
        let candidate = root.join("json").join("memories_history.json");
        if candidate.is_file() {
            candidate
        } else {
            // Fallback: any *.json inside json/
            let json_dir = root.join("json");
            let found = if json_dir.is_dir() {
                std::fs::read_dir(&json_dir)
                    .ok()
                    .and_then(|rd| {
                        rd.flatten()
                            .find(|e| {
                                e.path().extension().map(|x| x == "json").unwrap_or(false)
                            })
                            .map(|e| e.path())
                    })
            } else {
                None
            };
            // Last fallback: memories_history.json at root
            found.unwrap_or_else(|| root.join("memories_history.json"))
        }
    };

    if !json_path.is_file() {
        anyhow::bail!(
            "Could not find memories_history.json in {:?} (tried json/ subfolder and root)",
            root
        );
    }

    // 2. Find memories/ memories 2/ ... at root level
    let mut memories_dirs = Vec::new();
    let base = root.join("memories");
    if base.is_dir() {
        memories_dirs.push(base.to_string_lossy().into_owned());
        let mut n = 2u32;
        loop {
            let extra = root.join(format!("memories {}", n));
            if extra.is_dir() {
                memories_dirs.push(extra.to_string_lossy().into_owned());
                n += 1;
            } else {
                break;
            }
        }
    }

    // 3. Find chat_media/, chat_media 2/, ... at root level
    let mut chat_media_dirs = Vec::new();
    let base_chat = root.join("chat_media");
    if base_chat.is_dir() {
        chat_media_dirs.push(base_chat.to_string_lossy().into_owned());
        let mut n = 2u32;
        loop {
            let extra = root.join(format!("chat_media {}", n));
            if extra.is_dir() {
                chat_media_dirs.push(extra.to_string_lossy().into_owned());
                n += 1;
            } else {
                break;
            }
        }
    }

    Ok((json_path.to_string_lossy().into_owned(), memories_dirs, chat_media_dirs))
}

/// Extracts the `mid` query parameter from a Snapchat download URL.
pub fn extract_mid(url: &str) -> Option<String> {
    let start = url.find("mid=")? + 4;
    let end = url[start..].find('&').map(|i| start + i).unwrap_or(url.len());
    Some(url[start..end].to_string())
}

/// Searches each directory in `local_dirs` for files whose name contains `mid` (case-insensitive).
/// Returns all matches (e.g. both the "main" and "overlay" files for the same memory).
pub fn find_local_files(local_dirs: &[String], mid: &str) -> Vec<std::path::PathBuf> {
    let mid_upper = mid.to_uppercase();
    let mut results = Vec::new();
    for dir in local_dirs {
        if let Ok(rd) = std::fs::read_dir(dir) {
            let matches: Vec<_> = rd
                .flatten()
                .filter(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .to_uppercase()
                        .contains(&mid_upper)
                })
                .map(|entry| entry.path())
                .collect();
            if !matches.is_empty() {
                results.extend(matches);
                break; // found in this dir, no need to check others
            }
        }
    }
    results
}

pub fn detect_extension(bytes: &[u8], media_type: &str) -> &'static str {
    if bytes.len() < 12 {
        return if media_type == "Image" { "jpg" } else { "mp4" };
    }

    match &bytes[..4] {
        [0xFF, 0xD8, 0xFF, ..] => "jpg",
        [0x89, b'P', b'N', b'G'] => "png",
        [b'G', b'I', b'F', b'8'] => "gif",
        [0x00, 0x00, 0x00, ..] if bytes.len() >= 12 => {
            if &bytes[4..8] == b"ftyp" {
                return "mp4";
            }
            if media_type == "Image" {
                "jpg"
            } else {
                "mp4"
            }
        }
        [b'R', b'I', b'F', b'F'] => "webp",
        [b'P', b'K', 0x03, 0x04] => "zip",
        _ => {
            if media_type == "Image" {
                "jpg"
            } else {
                "mp4"
            }
        }
    }
}

pub fn sanitize_filename(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c => c,
        })
        .collect()
}