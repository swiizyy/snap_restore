use std::io::stdout;
use std::sync::Arc;
use std::time::Duration;

use crossterm::{
    event::{self, Event, KeyCode},
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};

use crate::cli::{Config, ProcessMode};

const LOG_LEVELS: &[&str] = &["trace", "debug", "info", "warn", "error"];
const DEFAULT_LOG_IDX: usize = 2; // "info"
const FIELD_COUNT: usize = 13;

#[derive(Clone, Copy, PartialEq)]
enum Field {
    ExportFolder    = 0,
    OutputDir       = 1,
    Parallel        = 2,
    Retries         = 3,
    RetryDelay      = 4,
    DownloadTimeout = 5,
    SkipExif        = 6,
    SkipFfmpeg      = 7,
    ForceExif       = 8,
    ProcessMode     = 9,
    LogLevel        = 10,
    Start           = 11,
    Quit            = 12,
}

impl Field {
    fn from(i: usize) -> Self {
        match i {
            0  => Self::ExportFolder,
            1  => Self::OutputDir,
            2  => Self::Parallel,
            3  => Self::Retries,
            4  => Self::RetryDelay,
            5  => Self::DownloadTimeout,
            6  => Self::SkipExif,
            7  => Self::SkipFfmpeg,
            8  => Self::ForceExif,
            9  => Self::ProcessMode,
            10 => Self::LogLevel,
            11 => Self::Start,
            _  => Self::Quit,
        }
    }
    fn is_text(self) -> bool {
        matches!(self, Self::ExportFolder | Self::OutputDir)
    }
}

struct FormState {
    selected: usize,
    export_folder: String,
    output_dir: String,
    parallel: usize,
    retries: u32,
    retry_delay: u64,
    download_timeout: u64,
    skip_exif: bool,
    skip_ffmpeg: bool,
    force_reexif: bool,
    process_mode_idx: usize,
    log_level_idx: usize,
    error: Option<String>,
}

impl Default for FormState {
    fn default() -> Self {
        Self {
            selected: 0,
            export_folder: String::new(),
            output_dir: "output".into(),
            parallel: 10,
            retries: 3,
            retry_delay: 2,
            download_timeout: 30,
            skip_exif: false,
            skip_ffmpeg: false,
            force_reexif: false,
            process_mode_idx: 0,
            log_level_idx: DEFAULT_LOG_IDX,
            error: None,
        }
    }
}

/// Returns `None` if the user quit without starting.
pub fn run_menu() -> anyhow::Result<Option<(Config, log::LevelFilter)>> {
    terminal::enable_raw_mode()?;
    execute!(stdout(), EnterAlternateScreen)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout()))?;
    terminal.hide_cursor()?;

    let mut state = FormState::default();
    let mut result = None;

    loop {
        terminal.draw(|frame| render(frame, &state))?;

        if let Event::Key(key) = event::read()? {
            let field = Field::from(state.selected);

            match key.code {
                // ── Navigation ────────────────────────────────────────────
                KeyCode::Esc => break,
                KeyCode::Down | KeyCode::Tab => {
                    state.selected = (state.selected + 1) % FIELD_COUNT;
                }
                KeyCode::Up | KeyCode::BackTab => {
                    state.selected = (state.selected + FIELD_COUNT - 1) % FIELD_COUNT;
                }

                // ── Enter ─────────────────────────────────────────────────
                KeyCode::Enter => match field {
                    Field::Quit => break,
                    Field::Start => match try_start(&state) {
                        Ok(cfg) => {
                            result = Some(cfg);
                            break;
                        }
                        Err(e) => state.error = Some(e.to_string()),
                    },
                    Field::SkipExif   => state.skip_exif   = !state.skip_exif,
                    Field::SkipFfmpeg => state.skip_ffmpeg = !state.skip_ffmpeg,
                    Field::ForceExif  => state.force_reexif = !state.force_reexif,
                    _ => state.selected = (state.selected + 1) % FIELD_COUNT,
                },

                // ── Browse folder (export field only) ─────────────────────
                KeyCode::Char('b') | KeyCode::Char('B')
                    if field == Field::ExportFolder =>
                {
                    terminal::disable_raw_mode()?;
                    let chosen = rfd::FileDialog::new()
                        .set_title("Select your Snapchat export folder")
                        .pick_folder();
                    terminal::enable_raw_mode()?;
                    if let Some(path) = chosen {
                        state.export_folder = path.to_string_lossy().into_owned();
                        state.error = None;
                    }
                }

                // ── Left / Right: change value ────────────────────────────
                KeyCode::Left => match field {
                    Field::Parallel        => state.parallel = state.parallel.saturating_sub(1).max(1),
                    Field::Retries         => state.retries = state.retries.saturating_sub(1),
                    Field::RetryDelay      => state.retry_delay = state.retry_delay.saturating_sub(1),
                    Field::DownloadTimeout => state.download_timeout = state.download_timeout.saturating_sub(5).max(10),
                    Field::ProcessMode => {
                        let n = ProcessMode::ALL.len();
                        state.process_mode_idx = (state.process_mode_idx + n - 1) % n;
                    }
                    Field::LogLevel => {
                        state.log_level_idx =
                            (state.log_level_idx + LOG_LEVELS.len() - 1) % LOG_LEVELS.len();
                    }
                    _ => {}
                },
                KeyCode::Right => match field {
                    Field::Parallel        => state.parallel = (state.parallel + 1).min(64),
                    Field::Retries         => state.retries = (state.retries + 1).min(10),
                    Field::RetryDelay      => state.retry_delay = (state.retry_delay + 1).min(60),
                    Field::DownloadTimeout => state.download_timeout = (state.download_timeout + 5).min(300),
                    Field::ProcessMode => {
                        state.process_mode_idx =
                            (state.process_mode_idx + 1) % ProcessMode::ALL.len();
                    }
                    Field::LogLevel => {
                        state.log_level_idx = (state.log_level_idx + 1) % LOG_LEVELS.len();
                    }
                    _ => {}
                },

                // ── Space: toggle booleans ────────────────────────────────
                KeyCode::Char(' ') => match field {
                    Field::SkipExif   => state.skip_exif   = !state.skip_exif,
                    Field::SkipFfmpeg => state.skip_ffmpeg = !state.skip_ffmpeg,
                    Field::ForceExif  => state.force_reexif = !state.force_reexif,
                    _ => {}
                },

                // ── Backspace: delete from text fields ────────────────────
                KeyCode::Backspace => match field {
                    Field::ExportFolder => { state.export_folder.pop(); }
                    Field::OutputDir    => { state.output_dir.pop(); }
                    _ => {}
                },

                // ── Char: text input or quit ──────────────────────────────
                KeyCode::Char(c) => {
                    if field.is_text() {
                        match field {
                            Field::ExportFolder => {
                                state.export_folder.push(c);
                                state.error = None;
                            }
                            Field::OutputDir => {
                                state.output_dir.push(c);
                            }
                            _ => {}
                        }
                    } else if c == 'q' {
                        break;
                    }
                }

                _ => {}
            }
        }
    }

    terminal::disable_raw_mode()?;
    execute!(stdout(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    Ok(result)
}

fn try_start(state: &FormState) -> anyhow::Result<(Config, log::LevelFilter)> {
    if state.export_folder.is_empty() {
        anyhow::bail!("Export folder is required (press b to browse)");
    }
    if state.output_dir.is_empty() {
        anyhow::bail!("Output directory cannot be empty");
    }

    let root = std::path::Path::new(&state.export_folder);
    let (input_file, local_dirs, chat_media_dirs) = crate::utils::resolve_export_root(root)?;

    let level = LOG_LEVELS[state.log_level_idx]
        .parse::<log::LevelFilter>()
        .unwrap_or(log::LevelFilter::Info);

    let http_client = Arc::new(
        reqwest::Client::builder()
            .timeout(Duration::from_secs(state.download_timeout))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new()),
    );

    let config = Config {
        input_file,
        output_dir: state.output_dir.clone(),
        max_retries: state.retries,
        retry_delay: Duration::from_secs(state.retry_delay),
        parallel_downloads: state.parallel,
        skip_exif: state.skip_exif,
        skip_ffmpeg: state.skip_ffmpeg,
        force_reexif: state.force_reexif,
        local_dirs,
        file_template: "{prefix}_{date}.{ext}".into(),
        chat_media_dirs,
        process_mode: ProcessMode::ALL[state.process_mode_idx],
        http_client,
    };

    Ok((config, level))
}

// ── Rendering ─────────────────────────────────────────────────────────────────

fn render(frame: &mut ratatui::Frame, state: &FormState) {
    let area = frame.area();

    // Dark background
    frame.render_widget(
        Block::default().style(Style::default().bg(Color::Rgb(18, 18, 18))),
        area,
    );

    let w = 58u16.min(area.width.saturating_sub(4));
    let h = 30u16.min(area.height.saturating_sub(2));
    let rect = centered_rect(w, h, area);

    frame.render_widget(Clear, rect);

    let border_style = Style::default().fg(Color::Cyan);
    let outer = Block::default()
        .borders(Borders::ALL)
        .border_style(border_style)
        .title(Span::styled(
            " snap_restore ",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ));
    let inner = outer.inner(rect);
    frame.render_widget(outer, rect);

    // Split inner into: fields | separator | buttons | hint/error
    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(1),    // fields
            Constraint::Length(1), // separator line
            Constraint::Length(3), // buttons
            Constraint::Length(1), // hint / error
        ])
        .split(inner);

    render_fields(frame, sections[0], state);

    frame.render_widget(
        Block::default()
            .borders(Borders::TOP)
            .border_style(Style::default().fg(Color::DarkGray)),
        sections[1],
    );

    render_buttons(frame, sections[2], state);
    render_hint(frame, sections[3], state);
}

fn render_fields(frame: &mut ratatui::Frame, area: Rect, state: &FormState) {
    let sel = state.selected;

    let dim = Style::default().fg(Color::DarkGray);
    let label_normal = Style::default().fg(Color::White);
    let label_active = Style::default()
        .fg(Color::Cyan)
        .add_modifier(Modifier::BOLD);
    let value_normal = Style::default().fg(Color::White);
    let value_active = Style::default()
        .fg(Color::Yellow)
        .add_modifier(Modifier::BOLD);
    let arrow = Style::default().fg(Color::DarkGray);

    let mut lines: Vec<Line> = vec![Line::raw("")];

    // ── Export folder ────────────────────────────────────────────────────────
    {
        let active = sel == Field::ExportFolder as usize;
        lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled(
                "Export folder",
                if active { label_active } else { label_normal },
            ),
            Span::styled(
                "                        [b = Browse]",
                Style::default().fg(Color::DarkGray),
            ),
        ]));
        let display = if state.export_folder.is_empty() {
            Span::styled(
                "  (none — press b to browse or type path)",
                Style::default().fg(Color::DarkGray),
            )
        } else {
            let path = truncate_left(&state.export_folder, (area.width as usize).saturating_sub(6));
            let cursor = if active { "_" } else { "" };
            Span::styled(
                format!("  {}{}", path, cursor),
                if active { value_active } else { value_normal },
            )
        };
        lines.push(Line::from(vec![display]));
        lines.push(Line::raw(""));
    }

    // ── Output directory ─────────────────────────────────────────────────────
    {
        let active = sel == Field::OutputDir as usize;
        lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled(
                "Output directory",
                if active { label_active } else { label_normal },
            ),
        ]));
        let cursor = if active { "_" } else { "" };
        lines.push(Line::from(vec![Span::styled(
            format!("  {}{}", state.output_dir, cursor),
            if active { value_active } else { value_normal },
        )]));
        lines.push(Line::raw(""));
    }

    // ── Numeric fields ───────────────────────────────────────────────────────
    let numerics: &[(usize, &str, String, String, String)] = &[
        (
            Field::Parallel as usize,
            "Parallel tasks",
            format!("{:>3}", state.parallel.saturating_sub(1).max(1)),
            format!("{:>3}", state.parallel),
            format!("{:>3}", (state.parallel + 1).min(64)),
        ),
        (
            Field::Retries as usize,
            "Max retries",
            format!("{:>3}", state.retries.saturating_sub(1)),
            format!("{:>3}", state.retries),
            format!("{:>3}", (state.retries + 1).min(10)),
        ),
        (
            Field::RetryDelay as usize,
            "Retry delay (s)",
            format!("{:>3}", state.retry_delay.saturating_sub(1)),
            format!("{:>3}", state.retry_delay),
            format!("{:>3}", (state.retry_delay + 1).min(60)),
        ),
        (
            Field::DownloadTimeout as usize,
            "Download timeout (s)",
            format!("{:>3}", state.download_timeout.saturating_sub(5).max(10)),
            format!("{:>3}", state.download_timeout),
            format!("{:>3}", (state.download_timeout + 5).min(300)),
        ),
    ];

    for (idx, label, prev, cur, next) in numerics {
        let active = sel == *idx;
        let pad = " ".repeat(22usize.saturating_sub(label.len()));
        lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled(*label, if active { label_active } else { dim }),
            Span::raw(pad),
            Span::styled("◄ ", if active { arrow } else { dim }),
            Span::styled(
                format!("{} ", cur),
                if active { value_active } else { value_normal },
            ),
            Span::styled("►", if active { arrow } else { dim }),
            if active {
                Span::styled(format!("  ({} / {})", prev, next), dim)
            } else {
                Span::raw("")
            },
        ]));
    }

    lines.push(Line::raw(""));

    // ── Checkboxes ───────────────────────────────────────────────────────────
    let checkboxes: &[(usize, &str, bool, &str)] = &[
        (Field::SkipExif   as usize, "Skip EXIF   ", state.skip_exif,    "exiftool metadata"),
        (Field::SkipFfmpeg as usize, "Skip ffmpeg ", state.skip_ffmpeg,  "video compositing"),
        (Field::ForceExif  as usize, "Force re-EXIF", state.force_reexif, "reapply on existing files"),
    ];

    for (idx, label, checked, desc) in checkboxes {
        let active = sel == *idx;
        let check = if *checked { "✓" } else { " " };
        let pad = " ".repeat(15usize.saturating_sub(label.len()));
        lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled(*label, if active { label_active } else { dim }),
            Span::raw(pad),
            Span::styled(
                format!("[{}] ", check),
                if active {
                    Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Color::DarkGray)
                },
            ),
            Span::styled(
                *desc,
                if active { value_active } else { value_normal },
            ),
        ]));
    }

    lines.push(Line::raw(""));

    // ── Process mode ─────────────────────────────────────────────────────────
    {
        let active = sel == Field::ProcessMode as usize;
        let cur = ProcessMode::ALL[state.process_mode_idx].label();
        lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled("Process", if active { label_active } else { dim }),
            Span::raw("               "),
            Span::styled("◄ ", if active { arrow } else { dim }),
            Span::styled(
                format!("{:<15}", cur),
                if active { value_active } else { value_normal },
            ),
            Span::styled("►", if active { arrow } else { dim }),
        ]));
    }

    // ── Log level ────────────────────────────────────────────────────────────
    {
        let active = sel == Field::LogLevel as usize;
        let cur = LOG_LEVELS[state.log_level_idx];
        lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled("Log level", if active { label_active } else { dim }),
            Span::raw("             "),
            Span::styled("◄ ", if active { arrow } else { dim }),
            Span::styled(
                format!("{:<5}", cur),
                if active { value_active } else { value_normal },
            ),
            Span::styled(" ►", if active { arrow } else { dim }),
        ]));
    }

    frame.render_widget(Paragraph::new(lines), area);
}

fn render_buttons(frame: &mut ratatui::Frame, area: Rect, state: &FormState) {
    let start_active = state.selected == Field::Start as usize;
    let quit_active = state.selected == Field::Quit as usize;

    let start_style = if start_active {
        Style::default()
            .fg(Color::Black)
            .bg(Color::Cyan)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::Cyan)
    };
    let quit_style = if quit_active {
        Style::default()
            .fg(Color::Black)
            .bg(Color::Red)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::Red)
    };

    let line = Line::from(vec![
        Span::raw("        "),
        Span::styled(if start_active { "[ Start ]" } else { "  Start  " }, start_style),
        Span::raw("                "),
        Span::styled(if quit_active { "[ Quit ]" } else { "  Quit  " }, quit_style),
    ]);

    frame.render_widget(Paragraph::new(vec![Line::raw(""), line]), area);
}

fn render_hint(frame: &mut ratatui::Frame, area: Rect, state: &FormState) {
    let content = if let Some(err) = &state.error {
        Line::from(Span::styled(
            format!("  x {}", err),
            Style::default().fg(Color::Red),
        ))
    } else {
        Line::from(Span::styled(
            "  up/down navigate  left/right value  Space toggle  b browse  q quit",
            Style::default().fg(Color::DarkGray),
        ))
    };
    frame.render_widget(Paragraph::new(vec![content]), area);
}

// ── Helpers ───────────────────────────────────────────────────────────────────

fn centered_rect(width: u16, height: u16, area: Rect) -> Rect {
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    Rect::new(x, y, width.min(area.width), height.min(area.height))
}

/// Truncates the start of a long path so it fits in `max_chars`, prefixing with "...".
fn truncate_left(s: &str, max_chars: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max_chars {
        s.to_owned()
    } else {
        let start = chars.len() - max_chars + 1;
        format!("...{}", chars[start..].iter().collect::<String>())
    }
}
