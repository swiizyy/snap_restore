use anyhow::Result;
use futures::StreamExt;
use indicatif::ProgressBar;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use std::fs;

use snap_restore::chat::process_chat_media;
use snap_restore::cli::ProcessMode;
use snap_restore::exif::{batch_set_exif, validate_exiftool, validate_ffmpeg};
use snap_restore::media::process_media;
use snap_restore::menu::run_menu;
use snap_restore::models::{load_checkpoint, Root, Stats};
use snap_restore::tui::{LogBuffer, TuiLogger, TuiState, run_tui};

#[tokio::main]
async fn main() -> Result<()> {
    // ── Menu ─────────────────────────────────────────────────────────────────
    let Some((config, log_level)) = run_menu()? else {
        return Ok(()); // user pressed quit
    };

    // ── Logger ────────────────────────────────────────────────────────────────
    let log_buffer: LogBuffer = Arc::new(Mutex::new(VecDeque::with_capacity(500)));
    let logger = TuiLogger {
        buffer: Arc::clone(&log_buffer),
        max_lines: 500,
        level_filter: log_level,
    };
    log::set_boxed_logger(Box::new(logger))?;
    log::set_max_level(log_level);

    // ── Validate exiftool ─────────────────────────────────────────────────────
    if !config.skip_exif {
        validate_exiftool().await?;
    } else {
        log::warn!("exiftool disabled — EXIF metadata will not be set");
    }

    // ── Validate ffmpeg ───────────────────────────────────────────────────────
    if !config.skip_ffmpeg {
        if let Err(e) = validate_ffmpeg().await {
            log::warn!("ffmpeg not available — video overlay compositing disabled ({e})");
        }
    } else {
        log::warn!("ffmpeg disabled — video overlay compositing will not be applied");
    }

    if config.local_dirs.is_empty() {
        log::warn!("No memories folder found — all files will be downloaded");
    } else {
        log::info!("Local folders: {:?}", config.local_dirs);
    }

    let process_memories = config.process_mode != ProcessMode::ChatOnly;
    let process_chat = config.process_mode != ProcessMode::MemoriesOnly;

    let total_media = if process_memories {
        log::info!("Reading {}", config.input_file);
        let json = fs::read_to_string(&config.input_file)?;
        let data: Root = serde_json::from_str(&json)?;
        let n = data.saved_media.len();
        log::info!("{} media files found", n);
        Some(data)
    } else {
        None
    };
    let total_count = total_media.as_ref().map(|d| d.saved_media.len()).unwrap_or(0);

    fs::create_dir_all(&config.output_dir)?;

    // ── Checkpoint ───────────────────────────────────────────────────────────
    let checkpoint_path = PathBuf::from(&config.output_dir).join(".snap_restore_checkpoint.json");
    let (checkpoint_mids, checkpoint_urls) = load_checkpoint(&checkpoint_path);
    let checkpoint_loaded = !checkpoint_mids.is_empty() || !checkpoint_urls.is_empty();
    if checkpoint_loaded {
        log::info!(
            "Checkpoint loaded: {} mids already processed",
            checkpoint_mids.len()
        );
    }

    let stats = Arc::new(Stats {
        seen_mids: Mutex::new(checkpoint_mids),
        seen_urls: Mutex::new(checkpoint_urls),
        ..Stats::default()
    });
    let done = Arc::new(AtomicBool::new(false));
    let start_time = Instant::now();

    // ── Spawn TUI ─────────────────────────────────────────────────────────────
    let tui_handle = {
        let tui_state = TuiState {
            logs: Arc::clone(&log_buffer),
            stats: Arc::clone(&stats),
            total: total_count,
            start: start_time,
            done: Arc::clone(&done),
        };
        std::thread::spawn(move || run_tui(tui_state))
    };

    // ── Processing ────────────────────────────────────────────────────────────
    if let Some(data) = total_media {
        let pb = ProgressBar::hidden();
        futures::stream::iter(data.saved_media.iter().map(|m| {
            let stats = Arc::clone(&stats);
            let pb = pb.clone();
            process_media(m.clone(), &config, stats, pb)
        }))
        .buffer_unordered(config.parallel_downloads)
        .collect::<Vec<_>>()
        .await;
    }

    // ── EXIF batch ────────────────────────────────────────────────────────────
    let exif_requests = std::mem::take(&mut *stats.exif_queue.lock().unwrap());
    if !exif_requests.is_empty() {
        log::info!("Applying EXIF to {} files...", exif_requests.len());
        batch_set_exif(exif_requests, config.skip_exif).await?;
    }

    // ── Final checkpoint ──────────────────────────────────────────────────────
    stats.save_checkpoint(&checkpoint_path);

    // ── Failed files report ───────────────────────────────────────────────────
    {
        let failed_items = stats.failed_items.lock().unwrap();
        if !failed_items.is_empty() {
            let failed_path = PathBuf::from(&config.output_dir).join("failed_files.txt");
            let content = failed_items
                .iter()
                .map(|f| format!("{}\t{}", f.url, f.reason))
                .collect::<Vec<_>>()
                .join("\n");
            match fs::write(&failed_path, content) {
                Ok(()) => log::warn!(
                    "{} failed files — see {}",
                    failed_items.len(),
                    failed_path.display()
                ),
                Err(e) => log::warn!("Failed to write failed_files.txt: {}", e),
            }
        }
    }

    // ── Chat media ───────────────────────────────────────────────────────────
    if process_chat && !config.chat_media_dirs.is_empty() {
        log::info!("Processing {} chat_media folder(s)...", config.chat_media_dirs.len());
        let mut total_ok = 0usize;
        let mut total_skipped = 0usize;
        for chat_dir in &config.chat_media_dirs {
            match process_chat_media(chat_dir, &config.output_dir) {
                Ok((ok, skipped)) => { total_ok += ok; total_skipped += skipped; }
                Err(e) => log::warn!("Chat media processing failed for {:?}: {}", chat_dir, e),
            }
        }
        log::info!("Chat media: {} copied, {} skipped", total_ok, total_skipped);
    }

    // ── Summary ───────────────────────────────────────────────────────────────
    let duration = start_time.elapsed();
    let success = stats.success.load(Ordering::Relaxed);
    let failed = stats.failed.load(Ordering::Relaxed);
    let local = stats.local.load(Ordering::Relaxed);
    let downloaded = stats.downloaded.load(Ordering::Relaxed);
    let skipped = stats.skipped.load(Ordering::Relaxed);
    let total_bytes = stats.total_bytes.load(Ordering::Relaxed);
    let total_mb = total_bytes as f64 / 1_048_576.0;

    log::info!(
        "Done — {}/{} ok · {} failed · {} skipped · local {} · download {} · {:.2} MB · {:.2}s · {:.2} MB/s",
        success,
        total_count,
        failed,
        skipped,
        local,
        downloaded,
        total_mb,
        duration.as_secs_f64(),
        if duration.as_secs_f64() > 0.0 {
            total_mb / duration.as_secs_f64()
        } else {
            0.0
        }
    );

    done.store(true, Ordering::Relaxed);
    let _ = tui_handle.join();

    Ok(())
}
