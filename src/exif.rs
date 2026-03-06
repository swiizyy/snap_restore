use anyhow::{Context, Result};
use log::{info, warn};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::process::Command;

static CSV_COUNTER: AtomicU64 = AtomicU64::new(0);

pub async fn validate_ffmpeg() -> Result<()> {
    Command::new("ffmpeg")
        .arg("-version")
        .output()
        .await
        .context("ffmpeg is not installed. Install it with: brew install ffmpeg")?;

    info!("ffmpeg detected");
    Ok(())
}

pub async fn validate_exiftool() -> Result<()> {
    Command::new("exiftool")
        .arg("-ver")
        .output()
        .await
        .context("exiftool is not installed. Install it with: brew install exiftool")?;

    info!("exiftool detected");
    Ok(())
}

pub struct ExifRequest {
    pub path: PathBuf,
    pub date: String,
    pub location: Option<String>,
}

/// Converts a Snapchat date string to exiftool format: "YYYY:MM:DD HH:MM:SS".
fn format_exif_date(date: &str) -> String {
    // Strip timezone suffixes BEFORE replacing 'T', otherwise "UTC" → "U C".
    let s = date.replace(" UTC", "").replace('T', " ").replace('Z', "");
    let mut chars: Vec<char> = s.chars().collect();
    // Convert "YYYY-MM-DD ..." → "YYYY:MM:DD ..."
    if chars.len() >= 10 && chars[4] == '-' && chars[7] == '-' {
        chars[4] = ':';
        chars[7] = ':';
    }
    chars.into_iter().collect()
}

/// Applies EXIF metadata to all files in a single exiftool invocation via CSV.
pub async fn batch_set_exif(requests: Vec<ExifRequest>, skip_exif: bool) -> Result<()> {
    if skip_exif || requests.is_empty() {
        return Ok(());
    }

    let csv_path = std::env::temp_dir().join(format!(
        "snap_restore_exif_{}.csv",
        CSV_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));

    let mut csv = String::from("SourceFile,DateTimeOriginal,CreateDate,GPSLatitude,GPSLatitudeRef,GPSLongitude,GPSLongitudeRef\n");
    for req in &requests {
        let exif_date = format_exif_date(&req.date);
        let (lat, lat_ref, lon, lon_ref) = req.location.as_deref()
            .and_then(parse_coordinates)
            .map(|(lat, lon)| {
                let lat_ref = if lat >= 0.0 { "N" } else { "S" };
                let lon_ref = if lon >= 0.0 { "E" } else { "W" };
                (lat.abs().to_string(), lat_ref, lon.abs().to_string(), lon_ref)
            })
            .unwrap_or((String::new(), "", String::new(), ""));
        csv.push_str(&format!(
            "\"{}\",{},{},{},{},{},{}\n",
            req.path.display(), exif_date, exif_date, lat, lat_ref, lon, lon_ref
        ));
    }

    tokio::fs::write(&csv_path, &csv).await?;

    log::debug!("EXIF CSV:\n{}", csv);

    let output = Command::new("exiftool")
        .arg(format!("-csv={}", csv_path.display()))
        .arg("-overwrite_original")
        .args(requests.iter().map(|r| r.path.as_os_str()))
        .output()
        .await
        .context("Failed to run exiftool")?;

    log::debug!("exiftool stdout: {}", String::from_utf8_lossy(&output.stdout));
    log::debug!("exiftool stderr: {}", String::from_utf8_lossy(&output.stderr));

    let _ = tokio::fs::remove_file(&csv_path).await;

    if !output.status.success() {
        warn!("EXIF warning: {}", String::from_utf8_lossy(&output.stderr));
    }

    Ok(())
}

fn parse_coordinates(loc: &str) -> Option<(f64, f64)> {
    let loc = loc.strip_prefix("Latitude, Longitude:").unwrap_or(loc);
    let (lat, lon) = loc.split_once(',')?;
    let lat = lat.trim().parse::<f64>().ok()?;
    let lon = lon.trim().parse::<f64>().ok()?;
    Some((lat, lon))
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    // Minimal valid 1×1 white JPEG (no EXIF).
    const MINIMAL_JPEG: &[u8] = &[
        0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46, 0x49, 0x46, 0x00, 0x01,
        0x01, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0xFF, 0xDB, 0x00, 0x43,
        0x00, 0x08, 0x06, 0x06, 0x07, 0x06, 0x05, 0x08, 0x07, 0x07, 0x07, 0x09,
        0x09, 0x08, 0x0A, 0x0C, 0x14, 0x0D, 0x0C, 0x0B, 0x0B, 0x0C, 0x19, 0x12,
        0x13, 0x0F, 0x14, 0x1D, 0x1A, 0x1F, 0x1E, 0x1D, 0x1A, 0x1C, 0x1C, 0x20,
        0x24, 0x2E, 0x27, 0x20, 0x22, 0x2C, 0x23, 0x1C, 0x1C, 0x28, 0x37, 0x29,
        0x2C, 0x30, 0x31, 0x34, 0x34, 0x34, 0x1F, 0x27, 0x39, 0x3D, 0x38, 0x32,
        0x3C, 0x2E, 0x33, 0x34, 0x32, 0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00, 0x01,
        0x00, 0x01, 0x01, 0x01, 0x11, 0x00, 0xFF, 0xC4, 0x00, 0x1F, 0x00, 0x00,
        0x01, 0x05, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08,
        0x09, 0x0A, 0x0B, 0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F,
        0x00, 0x7F, 0xFF, 0xD9,
    ];

    fn write_test_jpeg(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(name);
        std::fs::write(&path, MINIMAL_JPEG).expect("Failed to write test JPEG");
        path
    }

    async fn read_exif_json(path: &PathBuf) -> serde_json::Value {
        let out = tokio::process::Command::new("exiftool")
            .arg("-j")
            .arg("-n") // numeric output (decimal GPS, no unit strings)
            .arg("-DateTimeOriginal")
            .arg("-CreateDate")
            .arg("-GPSLatitude")
            .arg("-GPSLongitude")
            .arg("-GPSLatitudeRef")
            .arg("-GPSLongitudeRef")
            .arg(path)
            .output()
            .await
            .expect("exiftool read failed");
        let json: serde_json::Value =
            serde_json::from_slice(&out.stdout).expect("Invalid JSON from exiftool");
        json[0].clone()
    }

    async fn exiftool_available() -> bool {
        tokio::process::Command::new("exiftool")
            .arg("-ver")
            .output()
            .await
            .is_ok()
    }

    // ── parse_coordinates ─────────────────────────────────────────────────────

    #[test]
    fn parse_coords_with_snapchat_prefix() {
        let (lat, lon) =
            parse_coordinates("Latitude, Longitude: 48.8566, 2.3522").unwrap();
        assert!((lat - 48.8566).abs() < 1e-4, "lat={lat}");
        assert!((lon - 2.3522).abs() < 1e-4, "lon={lon}");
    }

    #[test]
    fn parse_coords_without_prefix() {
        let (lat, lon) = parse_coordinates("48.8566, 2.3522").unwrap();
        assert!((lat - 48.8566).abs() < 1e-4, "lat={lat}");
        assert!((lon - 2.3522).abs() < 1e-4, "lon={lon}");
    }

    #[test]
    fn parse_coords_negative_lat() {
        // Sydney: south latitude, east longitude
        let (lat, lon) = parse_coordinates("-33.8688, 151.2093").unwrap();
        assert!((lat - (-33.8688)).abs() < 1e-4, "lat={lat}");
        assert!((lon - 151.2093).abs() < 1e-4, "lon={lon}");
    }

    #[test]
    fn parse_coords_both_negative() {
        // Buenos Aires: south + west
        let (lat, lon) = parse_coordinates("-34.6037, -58.3816").unwrap();
        assert!(lat < 0.0, "lat should be negative");
        assert!(lon < 0.0, "lon should be negative");
    }

    #[test]
    fn parse_coords_invalid_returns_none() {
        assert!(parse_coordinates("not valid").is_none());
        assert!(parse_coordinates("").is_none());
        assert!(parse_coordinates("abc, def").is_none());
    }

    // ── format_exif_date ──────────────────────────────────────────────────────

    #[test]
    fn date_utc_suffix() {
        assert_eq!(
            format_exif_date("2024-01-15 14:30:00 UTC"),
            "2024:01:15 14:30:00"
        );
    }

    #[test]
    fn date_rfc3339_z() {
        assert_eq!(
            format_exif_date("2024-01-15T14:30:00Z"),
            "2024:01:15 14:30:00"
        );
    }

    #[test]
    fn date_rfc3339_no_z() {
        assert_eq!(
            format_exif_date("2024-01-15T14:30:00"),
            "2024:01:15 14:30:00"
        );
    }

    #[test]
    fn date_already_exif_format_unchanged() {
        // Already in exif format — must pass through unmodified.
        assert_eq!(
            format_exif_date("2024:01:15 14:30:00"),
            "2024:01:15 14:30:00"
        );
    }

    // ── Integration: exiftool writes date ────────────────────────────────────

    #[tokio::test]
    async fn exif_date_written_correctly() {
        if !exiftool_available().await { return; }

        let path = write_test_jpeg("snap_test_date.jpg");
        eprintln!("JPEG path: {:?}", path);

        // Manually build CSV to inspect what would be sent.
        let exif_date = "2024:06:15 10:30:00";
        let csv = format!(
            "SourceFile,DateTimeOriginal,CreateDate,GPSLatitude,GPSLatitudeRef,GPSLongitude,GPSLongitudeRef\n\"{}\",{},{},,,, \n",
            path.display(), exif_date, exif_date
        );
        let csv_path = std::env::temp_dir().join("snap_restore_debug.csv");
        tokio::fs::write(&csv_path, &csv).await.unwrap();
        eprintln!("Manual CSV:\n{}", csv);
        let manual_out = tokio::process::Command::new("exiftool")
            .arg(format!("-csv={}", csv_path.display()))
            .arg("-overwrite_original")
            .arg("-v2")
            .output()
            .await
            .expect("manual exiftool failed");
        eprintln!("manual exiftool stdout: {}", String::from_utf8_lossy(&manual_out.stdout));
        eprintln!("manual exiftool stderr: {}", String::from_utf8_lossy(&manual_out.stderr));

        batch_set_exif(
            vec![ExifRequest {
                path: path.clone(),
                date: "2024-06-15 10:30:00 UTC".to_string(),
                location: None,
            }],
            false,
        )
        .await
        .expect("batch_set_exif failed");

        let entry = read_exif_json(&path).await;
        let _ = std::fs::remove_file(&path);

        let date = entry["DateTimeOriginal"].as_str().unwrap_or("");
        assert_eq!(date, "2024:06:15 10:30:00", "DateTimeOriginal: got {date:?}");

        let create = entry["CreateDate"].as_str().unwrap_or("");
        assert_eq!(create, "2024:06:15 10:30:00", "CreateDate: got {create:?}");
    }

    #[tokio::test]
    async fn exif_date_rfc3339_written_correctly() {
        if !exiftool_available().await { return; }

        let path = write_test_jpeg("snap_test_date_rfc.jpg");
        batch_set_exif(
            vec![ExifRequest {
                path: path.clone(),
                date: "2023-11-20T08:00:00Z".to_string(),
                location: None,
            }],
            false,
        )
        .await
        .expect("batch_set_exif failed");

        let entry = read_exif_json(&path).await;
        let _ = std::fs::remove_file(&path);

        let date = entry["DateTimeOriginal"].as_str().unwrap_or("");
        assert_eq!(date, "2023:11:20 08:00:00", "DateTimeOriginal: got {date:?}");
    }

    // ── Integration: exiftool writes GPS ─────────────────────────────────────

    #[tokio::test]
    async fn exif_gps_north_east_written_correctly() {
        if !exiftool_available().await { return; }

        let path = write_test_jpeg("snap_test_gps_ne.jpg");
        batch_set_exif(
            vec![ExifRequest {
                path: path.clone(),
                date: "2024-06-15 10:30:00 UTC".to_string(),
                location: Some("Latitude, Longitude: 48.8566, 2.3522".to_string()),
            }],
            false,
        )
        .await
        .expect("batch_set_exif failed");

        let entry = read_exif_json(&path).await;
        let _ = std::fs::remove_file(&path);

        // With -n, exiftool returns numeric decimal degrees (positive = N/E).
        let lat = entry["GPSLatitude"].as_f64().expect("GPSLatitude missing");
        let lon = entry["GPSLongitude"].as_f64().expect("GPSLongitude missing");
        let lat_ref = entry["GPSLatitudeRef"].as_str().unwrap_or("");
        let lon_ref = entry["GPSLongitudeRef"].as_str().unwrap_or("");

        assert!((lat - 48.8566).abs() < 0.001, "GPSLatitude: got {lat}");
        assert!((lon - 2.3522).abs() < 0.001, "GPSLongitude: got {lon}");
        assert_eq!(lat_ref, "N", "GPSLatitudeRef: got {lat_ref:?}");
        assert_eq!(lon_ref, "E",  "GPSLongitudeRef: got {lon_ref:?}");
    }

    #[tokio::test]
    async fn exif_gps_south_west_written_correctly() {
        if !exiftool_available().await { return; }

        // Buenos Aires: South + West
        let path = write_test_jpeg("snap_test_gps_sw.jpg");
        batch_set_exif(
            vec![ExifRequest {
                path: path.clone(),
                date: "2022-03-10 16:45:00 UTC".to_string(),
                location: Some("-34.6037, -58.3816".to_string()),
            }],
            false,
        )
        .await
        .expect("batch_set_exif failed");

        let entry = read_exif_json(&path).await;
        let _ = std::fs::remove_file(&path);

        let lat_ref = entry["GPSLatitudeRef"].as_str().unwrap_or("");
        let lon_ref = entry["GPSLongitudeRef"].as_str().unwrap_or("");
        let lat = entry["GPSLatitude"].as_f64().expect("GPSLatitude missing");
        let lon = entry["GPSLongitude"].as_f64().expect("GPSLongitude missing");

        assert_eq!(lat_ref, "S", "GPSLatitudeRef: got {lat_ref:?}");
        assert_eq!(lon_ref, "W",  "GPSLongitudeRef: got {lon_ref:?}");
        // exiftool with -n returns negative values for S/W
        assert!((lat - (-34.6037)).abs() < 0.001, "GPSLatitude: got {lat}");
        assert!((lon - (-58.3816)).abs() < 0.001, "GPSLongitude: got {lon}");
    }

    #[tokio::test]
    async fn exif_no_location_does_not_write_gps() {
        if !exiftool_available().await { return; }

        let path = write_test_jpeg("snap_test_no_gps.jpg");
        batch_set_exif(
            vec![ExifRequest {
                path: path.clone(),
                date: "2024-01-01 00:00:00 UTC".to_string(),
                location: None,
            }],
            false,
        )
        .await
        .expect("batch_set_exif failed");

        let entry = read_exif_json(&path).await;
        let _ = std::fs::remove_file(&path);

        // Date must be written even without GPS.
        let date = entry["DateTimeOriginal"].as_str().unwrap_or("");
        assert_eq!(date, "2024:01:01 00:00:00", "DateTimeOriginal: got {date:?}");

        // GPS fields must not exist (exiftool returns null / missing key).
        assert!(
            entry["GPSLatitude"].is_null(),
            "GPSLatitude should not be set: {:?}",
            entry["GPSLatitude"]
        );
    }

    #[tokio::test]
    async fn exif_skip_exif_flag_writes_nothing() {
        if !exiftool_available().await { return; }

        let path = write_test_jpeg("snap_test_skip.jpg");
        batch_set_exif(
            vec![ExifRequest {
                path: path.clone(),
                date: "2024-06-15 10:30:00 UTC".to_string(),
                location: Some("48.8566, 2.3522".to_string()),
            }],
            true, // skip_exif = true
        )
        .await
        .expect("batch_set_exif failed");

        let entry = read_exif_json(&path).await;
        let _ = std::fs::remove_file(&path);

        // Nothing should have been written.
        assert!(
            entry["DateTimeOriginal"].is_null(),
            "DateTimeOriginal should not be set when skip_exif=true"
        );
        assert!(
            entry["GPSLatitude"].is_null(),
            "GPSLatitude should not be set when skip_exif=true"
        );
    }
}
