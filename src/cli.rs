use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ProcessMode {
    All,
    MemoriesOnly,
    ChatOnly,
}

impl ProcessMode {
    pub const ALL: &'static [ProcessMode] = &[
        ProcessMode::All,
        ProcessMode::MemoriesOnly,
        ProcessMode::ChatOnly,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ProcessMode::All => "All",
            ProcessMode::MemoriesOnly => "Memories only",
            ProcessMode::ChatOnly => "Chat media only",
        }
    }
}

pub struct Config {
    pub input_file: String,
    pub output_dir: String,
    pub max_retries: u32,
    pub retry_delay: Duration,
    pub parallel_downloads: usize,
    pub skip_exif: bool,
    pub skip_ffmpeg: bool,
    pub force_reexif: bool,
    /// Ordered list of local directories to search before downloading.
    pub local_dirs: Vec<String>,
    pub file_template: String,
    /// Ordered list of chat_media folders to organize separately.
    pub chat_media_dirs: Vec<String>,
    pub process_mode: ProcessMode,
    pub http_client: Arc<reqwest::Client>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            input_file: String::new(),
            output_dir: "output".into(),
            max_retries: 3,
            retry_delay: Duration::from_secs(2),
            parallel_downloads: 10,
            skip_exif: false,
            skip_ffmpeg: false,
            force_reexif: false,
            local_dirs: vec![],
            file_template: "{prefix}_{date}.{ext}".into(),
            chat_media_dirs: vec![],
            process_mode: ProcessMode::All,
            http_client: Arc::new(reqwest::Client::new()),
        }
    }
}
