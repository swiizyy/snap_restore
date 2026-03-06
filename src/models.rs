use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize};
use std::sync::Mutex;

#[derive(Deserialize, Clone)]
pub struct Root {
    #[serde(rename = "Saved Media")]
    pub saved_media: Vec<Media>,
}

#[derive(Deserialize, Clone)]
pub struct Media {
    #[serde(rename = "Date")]
    pub date: String,

    #[serde(rename = "Media Type")]
    pub media_type: String,

    #[serde(rename = "Media Download Url")]
    pub media_download_url: String,

    #[serde(rename = "Location")]
    pub location: Option<String>,

    #[serde(rename = "Story")]
    pub story: Option<String>,

    #[serde(rename = "Album")]
    pub album: Option<String>,
}

pub struct FailedItem {
    pub url: String,
    pub reason: String,
}

pub struct Stats {
    pub success: AtomicUsize,
    pub failed: AtomicUsize,
    pub local: AtomicUsize,
    pub downloaded: AtomicUsize,
    pub skipped: AtomicUsize,
    pub total_bytes: AtomicU64,
    pub exif_queue: Mutex<Vec<crate::exif::ExifRequest>>,
    pub seen_urls: Mutex<HashSet<String>>,
    pub seen_mids: Mutex<HashSet<String>>,
    pub failed_items: Mutex<Vec<FailedItem>>,
    pub processed_count: AtomicUsize,
}

impl Default for Stats {
    fn default() -> Self {
        Self {
            success: AtomicUsize::new(0),
            failed: AtomicUsize::new(0),
            local: AtomicUsize::new(0),
            downloaded: AtomicUsize::new(0),
            skipped: AtomicUsize::new(0),
            total_bytes: AtomicU64::new(0),
            exif_queue: Mutex::new(Vec::new()),
            seen_urls: Mutex::new(HashSet::new()),
            seen_mids: Mutex::new(HashSet::new()),
            failed_items: Mutex::new(Vec::new()),
            processed_count: AtomicUsize::new(0),
        }
    }
}

#[derive(Serialize, Deserialize, Default)]
struct Checkpoint {
    processed_mids: Vec<String>,
    processed_urls: Vec<String>,
}

pub fn load_checkpoint(path: &Path) -> (HashSet<String>, HashSet<String>) {
    let Ok(data) = std::fs::read_to_string(path) else {
        return (HashSet::new(), HashSet::new());
    };
    let Ok(cp): Result<Checkpoint, _> = serde_json::from_str(&data) else {
        return (HashSet::new(), HashSet::new());
    };
    (
        cp.processed_mids.into_iter().collect(),
        cp.processed_urls.into_iter().collect(),
    )
}

impl Stats {
    pub fn save_checkpoint(&self, path: &Path) {
        let mids = self.seen_mids.lock().unwrap().iter().cloned().collect();
        let urls = self.seen_urls.lock().unwrap().iter().cloned().collect();
        let cp = Checkpoint { processed_mids: mids, processed_urls: urls };
        if let Ok(json) = serde_json::to_string(&cp) {
            let _ = std::fs::write(path, json);
        }
    }
}
