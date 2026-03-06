use std::collections::VecDeque;
use std::io::stdout;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossterm::{
    event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, MouseEventKind},
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Gauge, List, ListItem, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState},
};

use crate::models::Stats;

// ── Shared log buffer ────────────────────────────────────────────────────────

pub type LogBuffer = Arc<Mutex<VecDeque<String>>>;

pub struct TuiLogger {
    pub buffer: LogBuffer,
    pub max_lines: usize,
    pub level_filter: log::LevelFilter,
}

impl log::Log for TuiLogger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= self.level_filter
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            let msg = format!("[{}] {}", record.level(), record.args());
            let mut buf = self.buffer.lock().unwrap();
            buf.push_back(msg);
            if buf.len() > self.max_lines {
                buf.pop_front();
            }
        }
    }

    fn flush(&self) {}
}

// ── TUI state ────────────────────────────────────────────────────────────────

pub struct TuiState {
    pub logs: LogBuffer,
    pub stats: Arc<Stats>,
    pub total: usize,
    pub start: Instant,
    pub done: Arc<AtomicBool>,
}

// ── Main TUI loop ────────────────────────────────────────────────────────────

pub fn run_tui(state: TuiState) -> anyhow::Result<()> {
    terminal::enable_raw_mode()?;
    execute!(stdout(), EnterAlternateScreen, EnableMouseCapture)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout()))?;

    let mut auto_quit_at: Option<Instant> = None;
    // 0 = follow mode (always show latest). Positive = lines scrolled up.
    let mut scroll_offset: usize = 0;
    let mut log_area_height: usize = 20; // updated each frame

    loop {
        let success = state.stats.success.load(Ordering::Relaxed);
        let failed = state.stats.failed.load(Ordering::Relaxed);
        let local = state.stats.local.load(Ordering::Relaxed);
        let downloaded = state.stats.downloaded.load(Ordering::Relaxed);
        let skipped = state.stats.skipped.load(Ordering::Relaxed);
        let total_bytes = state.stats.total_bytes.load(Ordering::Relaxed);
        let is_done = state.done.load(Ordering::Relaxed);

        let elapsed = state.start.elapsed();
        let processed = success + failed;
        let total = state.total;

        // Start the auto-quit countdown when processing finishes
        if is_done && auto_quit_at.is_none() {
            auto_quit_at = Some(Instant::now() + Duration::from_secs(5));
        }

        let eta = if processed > 0 && !is_done && elapsed.as_secs_f64() > 0.5 {
            let rate = processed as f64 / elapsed.as_secs_f64();
            let remaining = total.saturating_sub(processed) as f64 / rate;
            Some(Duration::from_secs_f64(remaining))
        } else {
            None
        };

        let total_mb = total_bytes as f64 / 1_048_576.0;
        let speed_mb = if elapsed.as_secs_f64() > 0.0 {
            total_mb / elapsed.as_secs_f64()
        } else {
            0.0
        };

        let logs_snapshot: Vec<String> = state.logs.lock().unwrap().iter().cloned().collect();

        terminal.draw(|frame| {
            let area = frame.area();

            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(3), // header
                    Constraint::Min(8),    // body (stats + logs)
                    Constraint::Length(3), // progress bar
                ])
                .split(area);

            // ── Header ──────────────────────────────────────────────────────
            let elapsed_str = fmt_duration(elapsed);
            let eta_str = eta.map(fmt_duration).unwrap_or_else(|| "--:--".into());
            let status_str = if is_done {
                if let Some(t) = auto_quit_at {
                    let secs = t.saturating_duration_since(Instant::now()).as_secs();
                    format!(" Done  — closing in {}s  (press q to exit now)", secs)
                } else {
                    " Done".into()
                }
            } else {
                " Running".into()
            };
            let header_text = format!(
                "  snap_restore  |  {}  |  Elapsed: {}  |  ETA: {}  |  q = quit",
                status_str, elapsed_str, eta_str
            );
            let header = Paragraph::new(header_text).style(
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ).block(Block::default().borders(Borders::ALL));
            frame.render_widget(header, chunks[0]);

            // ── Body: stats (left) + logs (right) ───────────────────────────
            let body = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Length(26), Constraint::Min(10)])
                .split(chunks[1]);

            // Stats
            let stats_lines = vec![
                Line::from(vec![
                    Span::styled("  Processed  ", Style::default().fg(Color::DarkGray)),
                    Span::styled(
                        format!("{}/{}", processed, total),
                        Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
                    ),
                ]),
                Line::raw(""),
                Line::from(vec![
                    Span::styled("  Success    ", Style::default().fg(Color::DarkGray)),
                    Span::styled(
                        format!("{}", success),
                        Style::default().fg(Color::Green).add_modifier(Modifier::BOLD),
                    ),
                ]),
                Line::from(vec![
                    Span::styled("  Failed     ", Style::default().fg(Color::DarkGray)),
                    Span::styled(
                        format!("{}", failed),
                        Style::default().fg(if failed > 0 { Color::Red } else { Color::DarkGray }),
                    ),
                ]),
                Line::raw(""),
                Line::from(vec![
                    Span::styled("  Local      ", Style::default().fg(Color::DarkGray)),
                    Span::styled(format!("{}", local), Style::default().fg(Color::Cyan)),
                ]),
                Line::from(vec![
                    Span::styled("  Downloaded ", Style::default().fg(Color::DarkGray)),
                    Span::styled(format!("{}", downloaded), Style::default().fg(Color::Blue)),
                ]),
                Line::from(vec![
                    Span::styled("  Skipped    ", Style::default().fg(Color::DarkGray)),
                    Span::styled(format!("{}", skipped), Style::default().fg(Color::DarkGray)),
                ]),
                Line::raw(""),
                Line::from(vec![
                    Span::styled("  Size       ", Style::default().fg(Color::DarkGray)),
                    Span::styled(
                        format!("{:.2} MB", total_mb),
                        Style::default().fg(Color::Magenta),
                    ),
                ]),
                Line::from(vec![
                    Span::styled("  Speed      ", Style::default().fg(Color::DarkGray)),
                    Span::styled(
                        format!("{:.2} MB/s", speed_mb),
                        Style::default().fg(Color::Magenta),
                    ),
                ]),
            ];
            let stats_widget = Paragraph::new(stats_lines)
                .block(Block::default().borders(Borders::ALL).title(" Stats "));
            frame.render_widget(stats_widget, body[0]);

            // Logs
            let log_height = body[1].height.saturating_sub(2) as usize;
            log_area_height = log_height;

            let log_count = logs_snapshot.len();
            let max_offset = log_count.saturating_sub(log_height);
            let effective_offset = scroll_offset.min(max_offset);
            let end = log_count.saturating_sub(effective_offset);
            let start = end.saturating_sub(log_height);

            let visible: Vec<ListItem> = logs_snapshot[start..end]
                .iter()
                .map(|line| {
                    let style = if line.contains("[ERROR]") {
                        Style::default().fg(Color::Red)
                    } else if line.contains("[WARN]") {
                        Style::default().fg(Color::Yellow)
                    } else if line.contains("[DEBUG]") || line.contains("[TRACE]") {
                        Style::default().fg(Color::DarkGray)
                    } else {
                        Style::default().fg(Color::White)
                    };
                    ListItem::new(line.as_str()).style(style)
                })
                .collect();

            let log_title = if effective_offset > 0 {
                format!(" Logs  ↑{}  (↑↓/scroll) ", effective_offset)
            } else {
                " Logs  (↑↓/scroll) ".into()
            };
            let logs_widget =
                List::new(visible).block(Block::default().borders(Borders::ALL).title(log_title));
            frame.render_widget(logs_widget, body[1]);

            // Scrollbar — drawn on top of the right border of the logs block
            let scrollbar_position = max_offset.saturating_sub(effective_offset);
            let mut scrollbar_state = ScrollbarState::default()
                .content_length(log_count)
                .viewport_content_length(log_height)
                .position(scrollbar_position);
            frame.render_stateful_widget(
                Scrollbar::new(ScrollbarOrientation::VerticalRight)
                    .begin_symbol(Some("↑"))
                    .end_symbol(Some("↓")),
                body[1],
                &mut scrollbar_state,
            );

            // ── Progress bar ────────────────────────────────────────────────
            let ratio = if total > 0 {
                (processed as f64 / total as f64).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let gauge = Gauge::default()
                .block(Block::default().borders(Borders::ALL).title(" Progress "))
                .gauge_style(Style::default().fg(Color::Cyan).bg(Color::Black))
                .ratio(ratio)
                .label(format!(
                    "{}/{} ({:.1}%)",
                    processed,
                    total,
                    ratio * 100.0
                ));
            frame.render_widget(gauge, chunks[2]);
        })?;

        // Auto-quit when countdown expires
        if auto_quit_at.map(|t| Instant::now() >= t).unwrap_or(false) {
            break;
        }

        if event::poll(Duration::from_millis(100))? {
            match event::read()? {
                Event::Key(key) => match key.code {
                    KeyCode::Char('q') | KeyCode::Esc => break,
                    KeyCode::Up => scroll_offset = scroll_offset.saturating_add(1),
                    KeyCode::Down => scroll_offset = scroll_offset.saturating_sub(1),
                    KeyCode::PageUp => scroll_offset = scroll_offset.saturating_add(log_area_height),
                    KeyCode::PageDown => scroll_offset = scroll_offset.saturating_sub(log_area_height),
                    _ => {}
                },
                Event::Mouse(mouse) => match mouse.kind {
                    MouseEventKind::ScrollUp => scroll_offset = scroll_offset.saturating_add(3),
                    MouseEventKind::ScrollDown => scroll_offset = scroll_offset.saturating_sub(3),
                    _ => {}
                },
                _ => {}
            }
        }
    }

    terminal::disable_raw_mode()?;
    execute!(stdout(), LeaveAlternateScreen, DisableMouseCapture)?;
    terminal.show_cursor()?;
    Ok(())
}

fn fmt_duration(d: Duration) -> String {
    let s = d.as_secs();
    format!("{:02}:{:02}", s / 60, s % 60)
}
