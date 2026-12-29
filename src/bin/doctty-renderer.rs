// Compiled Rust renderer viewport companion for interactive macOS terminals.
// Distributed alongside doctty and the native Swift/WebKit helper.
// Developer invocation: cargo run --release --bin doctty-renderer -- README.md
#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("The doctty renderer viewport requires macOS.");
}

#[cfg(target_os = "macos")]
fn main() -> anyhow::Result<()> {
    renderer_viewer::run()
}

#[cfg(target_os = "macos")]
#[path = "../viewport/hybrid_image_preview.rs"]
mod hybrid_image_preview;

#[cfg(target_os = "macos")]
mod renderer_viewer {
    use std::{
        collections::VecDeque,
        ffi::OsStr,
        fs,
        io::{self, BufRead, BufReader, IsTerminal, Write},
        os::fd::AsFd,
        path::{Path, PathBuf},
        process::{Child, Command, Stdio},
        sync::{
            Arc, Mutex, OnceLock, PoisonError,
            atomic::{AtomicBool, AtomicU64, Ordering},
            mpsc::{self, Receiver, Sender, TryRecvError},
        },
        thread,
        time::{Duration, Instant, SystemTime},
    };

    use super::hybrid_image_preview;
    use anyhow::{Context, Result, bail};
    use base64::{Engine, engine::general_purpose::STANDARD};
    use crossterm::{
        cursor,
        event::{
            self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
            MouseEventKind,
        },
        execute,
        terminal::{
            self, Clear, ClearType, DisableLineWrap, EnableLineWrap, EnterAlternateScreen,
            LeaveAlternateScreen,
        },
    };
    use doctty::{
        cli::Theme,
        core::{
            config::MermaidMode,
            link::{LinkTarget, link_target},
        },
        io::browser,
        render::{
            github_html::{GithubPage, build_github_page, build_source_page, mona_sans_woff2},
            source_file::is_markdown_file,
        },
    };
    use serde_json::{Value, json};

    const FIRST_IMAGE_ID: u32 = 93_001;
    const SECOND_IMAGE_ID: u32 = 93_002;
    const CHUNK_SIZE: usize = 4096;
    // Keep each visible scroll step small (4 arrow keys x 16px = 64px).
    // Larger batches reduce Kitty placements but look jumpy on fast trackpad input.
    const MAX_INPUT_BATCH: usize = 4;
    // CSS px of one arrow key or wheel event.
    const SCROLL_STEP: f64 = 16.0;
    // Experimental bounded tile store: four uploaded 2-viewport snapshots
    // and at most one additional in-flight image.
    const MAX_TILE_CACHE: usize = 4;
    // Decoded bytes of every Kitty image doctty keeps in the terminal;
    // previews and tiles share this budget. Ghostty and kitty keep 320 MB of
    // images per screen. Herdr panes evict images beyond 64 MiB, which blanks
    // an image doctty thinks is cached.
    const PANE_IMAGE_BUDGET_BYTES: usize = 256 * 1024 * 1024;
    const HERDR_PANE_IMAGE_BUDGET_BYTES: usize = 60 * 1024 * 1024;
    const MAX_IMAGE_DIMENSION: u32 = 10_000;
    const LAST_TILE_IMAGE_ID: u32 = 93_006;
    // Alternating IDs let a resized frame arrive before the old placement is deleted.
    const FIRST_RESIZE_IMAGE_ID: u32 = 93_007;
    const SECOND_RESIZE_IMAGE_ID: u32 = 93_008;
    const HYBRID_PREVIEW_AFTER: Duration = Duration::from_millis(80);
    const HYBRID_SETTLE_AFTER: Duration = Duration::from_millis(160);
    const HYBRID_PREVIEW_FRAME: Duration = Duration::from_millis(33);
    // Moving more than half a viewport within this window is faster than
    // reading. WebKit tiles captured then are stale before they can be placed:
    // paging with a held J placed 3 of them in 15 s while WebKit used 35% of a
    // core and every one was still sent to the terminal. Matching the settle
    // delay lets the recovery capture start as soon as the user stops.
    const FAST_MOTION_WINDOW: Duration = HYBRID_SETTLE_AFTER;
    const FAST_MOTION_VIEWPORTS: f64 = 0.5;
    // Watch only metadata at a bounded cadence. Debounce atomic saves to
    // avoid starting a new WKWebView while the editor is still writing.
    const WATCH_POLL_INTERVAL: Duration = Duration::from_millis(150);
    const WATCH_SETTLE_DELAY: Duration = Duration::from_millis(250);

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    struct WatchRevision {
        modified: Option<SystemTime>,
        len: u64,
    }

    impl WatchRevision {
        fn read(path: &Path) -> Result<Self> {
            let metadata = fs::metadata(path)?;
            Ok(Self {
                modified: metadata.modified().ok(),
                len: metadata.len(),
            })
        }
    }

    struct WatchState {
        path: PathBuf,
        applied: WatchRevision,
        candidate: Option<(WatchRevision, Instant)>,
        last_poll: Instant,
    }

    impl WatchState {
        fn new(path: &Path) -> Result<Self> {
            Ok(Self {
                path: path.to_path_buf(),
                applied: WatchRevision::read(path)?,
                candidate: None,
                last_poll: Instant::now(),
            })
        }

        fn should_reload(&mut self, now: Instant) -> bool {
            if now.saturating_duration_since(self.last_poll) < WATCH_POLL_INTERVAL {
                return false;
            }
            self.last_poll = now;
            match WatchRevision::read(&self.path) {
                Ok(revision) => self.observe(revision, now),
                Err(_) => {
                    // Atomic rename/saves can temporarily hide the file.
                    self.candidate = None;
                    false
                }
            }
        }

        // A manual 'r' reload uses the same HTML/WebKit replacement path as
        // --watch. Mark the *pre-read* file revision as rendered to avoid a
        // redundant watch reload while still noticing subsequent edits.
        fn acknowledge_loaded(&mut self, revision: WatchRevision) {
            self.applied = revision;
            self.candidate = None;
        }

        fn observe(&mut self, revision: WatchRevision, now: Instant) -> bool {
            if revision == self.applied {
                self.candidate = None;
                return false;
            }
            if let Some((previous, since)) = self.candidate
                && previous == revision
            {
                if now.saturating_duration_since(since) >= WATCH_SETTLE_DELAY {
                    // Do not acknowledge the new revision until rebuilding
                    // the Markdown succeeds. If a save is temporarily
                    // unreadable, the same revision must be retried.
                    self.candidate = None;
                    return true;
                }
                return false;
            }
            self.candidate = Some((revision, now));
            false
        }
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum ScrollDirection {
        Forward,
        Backward,
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum InputAction {
        Continue,
        Select,
        OpenLink,
        Reload,
        Quit,
    }

    // Apply individual keys in order so clamping and direction changes retain
    // their original semantics. The caller batches redraws, not navigation.
    // Keys follow Vim's defaults: Ctrl-f/Ctrl-b page, Ctrl-d/Ctrl-u half
    // page, and `g` is a prefix that waits for a second `g` to reach the top.
    fn apply_key(
        key: KeyEvent,
        position: &mut f64,
        direction: &mut ScrollDirection,
        pending_g: &mut bool,
        document_height: f64,
        viewport_height: u32,
    ) -> InputAction {
        if key.kind != KeyEventKind::Press && key.kind != KeyEventKind::Repeat {
            return InputAction::Continue;
        }
        let after_g = key.kind == KeyEventKind::Press && std::mem::take(pending_g);
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let step = SCROLL_STEP;
        let page = f64::from(viewport_height) * 0.85;
        let half_page = f64::from(viewport_height) * 0.5;
        let next = match key.code {
            KeyCode::Char('f') if control => *position + page,
            KeyCode::Char('b') if control => *position - page,
            KeyCode::Char('d') if control => *position + half_page,
            KeyCode::Char('u') if control => *position - half_page,
            // Raw mode delivers Ctrl-C as a key instead of SIGINT.
            KeyCode::Char('c') if control => return InputAction::Quit,
            KeyCode::Char('q') | KeyCode::Esc => return InputAction::Quit,
            KeyCode::Char('j') | KeyCode::Down => *position + step,
            KeyCode::Char('k') | KeyCode::Up => *position - step,
            KeyCode::PageDown => *position + page,
            KeyCode::PageUp => *position - page,
            // Jumps use the existing redraw path.
            KeyCode::Char('g') if key.kind == KeyEventKind::Press => {
                if !after_g {
                    *pending_g = true;
                    return InputAction::Continue;
                }
                0.0
            }
            KeyCode::Char('G') if key.kind == KeyEventKind::Press => {
                (document_height - f64::from(viewport_height)).max(0.0)
            }
            KeyCode::Char('y') => return InputAction::Select,
            KeyCode::Char('o') if key.kind == KeyEventKind::Press => {
                return InputAction::OpenLink;
            }
            KeyCode::Char('r') if key.kind == KeyEventKind::Press => {
                return InputAction::Reload;
            }
            _ => return InputAction::Continue,
        };
        scroll_to(next, position, direction, document_height, viewport_height);
        InputAction::Continue
    }

    fn scroll_to(
        next: f64,
        position: &mut f64,
        direction: &mut ScrollDirection,
        document_height: f64,
        viewport_height: u32,
    ) {
        let max_pos = (document_height - f64::from(viewport_height)).max(0.0);
        let next_position = next.clamp(0.0, max_pos);
        if next_position > *position {
            *direction = ScrollDirection::Forward;
        } else if next_position < *position {
            *direction = ScrollDirection::Backward;
        }
        *position = next_position;
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum MouseAction {
        Scroll(f64),
        /// A click on this cell (column, row).
        Click(u16, u16),
    }

    // A click is a press and a release on the same cell. Ghostty and kitty
    // send one wheel event per line, as many as the arrow keys they send
    // while the mouse is not captured.
    fn mouse_action(event: MouseEvent, pressed: &mut Option<(u16, u16)>) -> Option<MouseAction> {
        let cell = (event.column, event.row);
        match event.kind {
            MouseEventKind::ScrollDown => Some(MouseAction::Scroll(SCROLL_STEP)),
            MouseEventKind::ScrollUp => Some(MouseAction::Scroll(-SCROLL_STEP)),
            MouseEventKind::Down(button) => {
                *pressed = (button == MouseButton::Left).then_some(cell);
                None
            }
            MouseEventKind::Up(MouseButton::Left) => (pressed.take() == Some(cell))
                .then_some(MouseAction::Click(event.column, event.row)),
            _ => None,
        }
    }

    // The page position (CSS px) under the middle of a cell, or `None` on the
    // status row below the page.
    fn page_point(
        (column, row): (u16, u16),
        (columns, rows): (u16, u16),
        (width, height): (u32, u32),
        position: f64,
    ) -> Option<(f64, f64)> {
        (column < columns && row < rows).then(|| {
            (
                (f64::from(column) + 0.5) * f64::from(width) / f64::from(columns),
                position + (f64::from(row) + 0.5) * f64::from(height) / f64::from(rows),
            )
        })
    }

    #[derive(Debug, Eq, PartialEq)]
    enum QueuedInput {
        Dropped,
        Quit,
        Resized,
    }

    // Input made while a reload or a resize was running was aimed at the old
    // page: a click would follow another link, and each queued `r` would start
    // another full reload. Drop it all and act only on a quit or a resize.
    fn stale_input(events: impl IntoIterator<Item = Event>) -> QueuedInput {
        let mut outcome = QueuedInput::Dropped;
        for event in events {
            match event {
                Event::Resize(..) => outcome = QueuedInput::Resized,
                Event::Key(key) if is_quit_key(key) => return QueuedInput::Quit,
                _ => {}
            }
        }
        outcome
    }

    fn is_quit_key(key: KeyEvent) -> bool {
        let (mut position, mut direction, mut pending_g) = (0.0, ScrollDirection::Forward, false);
        apply_key(key, &mut position, &mut direction, &mut pending_g, 0.0, 0) == InputAction::Quit
    }

    fn terminal_event(timeout: Duration) -> io::Result<Option<Event>> {
        if event::poll(timeout)? {
            event::read().map(Some)
        } else {
            Ok(None)
        }
    }

    struct WatchedInput {
        quit: bool,
        events: Vec<Event>,
    }

    // Reads input while the UI thread is blocked on the WebKit helper during
    // a reload, so a quit works even when the helper has stalled. The UI
    // thread does not read input meanwhile, so the two never read at once.
    // Other input is kept for the UI thread to act on afterwards.
    struct InputWatcher {
        stop: Arc<AtomicBool>,
        quit: Arc<AtomicBool>,
        thread: Option<thread::JoinHandle<io::Result<Vec<Event>>>>,
    }

    impl InputWatcher {
        const POLL: Duration = Duration::from_millis(10);

        // `cancel` runs on a quit and must unblock the UI thread's waits. It
        // repeats until the watcher is finished, so a helper launched just
        // after the quit is stopped too.
        fn start(
            mut next_event: impl FnMut(Duration) -> io::Result<Option<Event>> + Send + 'static,
            mut cancel: impl FnMut() + Send + 'static,
        ) -> Self {
            let stop = Arc::new(AtomicBool::new(false));
            let quit = Arc::new(AtomicBool::new(false));
            let thread = thread::spawn({
                let (stop, quit) = (Arc::clone(&stop), Arc::clone(&quit));
                move || {
                    let mut events = Vec::new();
                    while !stop.load(Ordering::Acquire) {
                        let Some(event) = next_event(Self::POLL)? else {
                            continue;
                        };
                        if matches!(event, Event::Key(key) if is_quit_key(key)) {
                            quit.store(true, Ordering::Release);
                            break;
                        }
                        events.push(event);
                    }
                    while quit.load(Ordering::Acquire) && !stop.load(Ordering::Acquire) {
                        cancel();
                        thread::sleep(Self::POLL);
                    }
                    Ok(events)
                }
            });
            Self {
                stop,
                quit,
                thread: Some(thread),
            }
        }

        fn quit_requested(&self) -> bool {
            self.quit.load(Ordering::Acquire)
        }

        fn finish(mut self) -> Result<WatchedInput> {
            self.stop.store(true, Ordering::Release);
            let events = self
                .thread
                .take()
                .context("input watcher already finished")?
                .join()
                .map_err(|_| anyhow::anyhow!("input watcher panicked"))??;
            Ok(WatchedInput {
                quit: self.quit.load(Ordering::Acquire),
                events,
            })
        }
    }

    // Unwinding past a watcher must not leave it reading the terminal while
    // the session restores it.
    impl Drop for InputWatcher {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    // `events` holds what the input watcher already read.
    fn drain_stale_input(mut events: Vec<Event>) -> Result<QueuedInput> {
        while event::poll(Duration::ZERO)? {
            events.push(event::read()?);
        }
        Ok(stale_input(events))
    }

    // A cache miss temporarily freezes the visible image until prefetch completes.
    // Track these intervals to distinguish snapshot delays from placement jitter.
    #[derive(Default)]
    struct CacheWaitStats {
        since: Option<Instant>,
        episodes: usize,
        longest: Duration,
    }

    impl CacheWaitStats {
        fn observe(&mut self, covered: bool, now: Instant) {
            match (covered, self.since) {
                (false, None) => {
                    self.since = Some(now);
                    self.episodes += 1;
                }
                (true, Some(started)) => {
                    self.longest = self.longest.max(now.saturating_duration_since(started));
                    self.since = None;
                }
                _ => {}
            }
        }

        fn elapsed(&self, now: Instant) -> Duration {
            self.since.map_or(Duration::ZERO, |started| {
                now.saturating_duration_since(started)
            })
        }

        fn worst(&self, now: Instant) -> Duration {
            self.longest.max(self.elapsed(now))
        }
    }

    // Per-run high-water marks: retain diagnostics after the screen catches up.
    // 'snap' includes WebKit capture + image encoding, 'upload' measures the
    // Kitty terminal transfer. Skipped captures still count towards snap.
    #[derive(Default)]
    struct TileTimingStats {
        max_snapshot_ms: f64,
        max_capture_ms: f64,
        max_encode_ms: f64,
        max_write_ms: f64,
        max_upload_ms: f64,
    }

    impl TileTimingStats {
        fn observe_snapshot(&mut self, elapsed_ms: f64) {
            if elapsed_ms.is_finite() {
                self.max_snapshot_ms = self.max_snapshot_ms.max(elapsed_ms);
            }
        }

        fn observe_stages(&mut self, capture_ms: f64, encode_ms: f64, write_ms: f64) {
            if capture_ms.is_finite() {
                self.max_capture_ms = self.max_capture_ms.max(capture_ms);
            }
            if encode_ms.is_finite() {
                self.max_encode_ms = self.max_encode_ms.max(encode_ms);
            }
            if write_ms.is_finite() {
                self.max_write_ms = self.max_write_ms.max(write_ms);
            }
        }

        fn observe_uploaded(&mut self, cache: &ImageCache) {
            self.observe_snapshot(cache.last_snapshot_ms);
            self.observe_stages(
                cache.last_capture_ms,
                cache.last_encode_ms,
                cache.last_write_ms,
            );
            if cache.last_upload_ms.is_finite() {
                self.max_upload_ms = self.max_upload_ms.max(cache.last_upload_ms);
            }
        }
    }

    #[derive(Clone, Debug)]
    struct ImageCache {
        image_id: u32,
        source_y: f64,
        image_width: u32,
        image_height: u32,
        pixels_per_point: f64,
        document_height: f64,
        last_snapshot_ms: f64,
        last_capture_ms: f64,
        last_encode_ms: f64,
        last_write_ms: f64,
        last_upload_ms: f64,
        image_bytes: usize,
    }

    impl ImageCache {
        fn covers(&self, position: f64, viewport_height: u32) -> bool {
            position >= self.source_y - 0.5
                && position + f64::from(viewport_height)
                    <= self.source_y + f64::from(self.image_height) / self.pixels_per_point + 0.5
        }

        fn viewport_height_px(&self, viewport_height: u32) -> u32 {
            (f64::from(viewport_height) * self.pixels_per_point)
                .round()
                .max(1.0) as u32
        }

        fn source_offset_px(&self, position: f64, viewport_height: u32) -> u32 {
            ((position - self.source_y) * self.pixels_per_point)
                .round()
                .max(0.0)
                .min(f64::from(
                    self.image_height
                        .saturating_sub(self.viewport_height_px(viewport_height)),
                )) as u32
        }
    }

    struct TerminalSession;

    impl TerminalSession {
        fn enter() -> Result<Self> {
            terminal::enable_raw_mode()?;
            // crossterm 0.29 installs its SIGWINCH handler only when its event
            // reader is first created, on the first poll. Create it before
            // callers read the terminal size: otherwise a resize during WebKit
            // startup is never reported and the first view keeps the old size.
            if let Err(error) = event::poll(Duration::ZERO) {
                let _ = terminal::disable_raw_mode();
                return Err(error.into());
            }
            if let Err(error) = execute!(
                io::stdout(),
                EnterAlternateScreen,
                cursor::Hide,
                Clear(ClearType::All)
            ) {
                let _ = terminal::disable_raw_mode();
                return Err(error.into());
            }
            Ok(Self)
        }
    }

    // Reports clicks and the wheel, but not movement, which crossterm's own
    // capture turns on as well and which would flood the event queue.
    const CAPTURE_MOUSE: &str = "\x1b[?1000h\x1b[?1006h";
    const RELEASE_MOUSE: &str = "\x1b[?1006l\x1b[?1000l";
    static MOUSE_CAPTURED: AtomicBool = AtomicBool::new(false);

    // Must end before the shell is back: a captured mouse types into it.
    struct MouseCapture;

    impl MouseCapture {
        fn start() -> Result<Self> {
            MOUSE_CAPTURED.store(true, Ordering::Release);
            let capture = Self;
            let mut stdout = io::stdout().lock();
            stdout.write_all(CAPTURE_MOUSE.as_bytes())?;
            stdout.flush()?;
            Ok(capture)
        }
    }

    impl Drop for MouseCapture {
        fn drop(&mut self) {
            let mut stdout = io::stdout().lock();
            let _ = stdout.write_all(RELEASE_MOUSE.as_bytes());
            let _ = stdout.flush();
            MOUSE_CAPTURED.store(false, Ordering::Release);
        }
    }

    // For a signal, which skips `Drop`. Another thread may hold stdout in the
    // middle of an image, so this goes around its lock, ends that sequence
    // first, and does not wait for a terminal that stopped reading.
    fn release_mouse_on_termination() {
        if !MOUSE_CAPTURED.load(Ordering::Acquire) {
            return;
        }
        let (done, finished) = mpsc::channel();
        thread::spawn(move || {
            if let Ok(terminal) = io::stdout().as_fd().try_clone_to_owned() {
                let _ =
                    fs::File::from(terminal).write_all(format!("\x1b\\{RELEASE_MOUSE}").as_bytes());
            }
            let _ = done.send(());
        });
        let _ = finished.recv_timeout(Duration::from_millis(200));
    }

    impl Drop for TerminalSession {
        fn drop(&mut self) {
            let mut stdout = io::stdout().lock();
            // Free both of this PoC's fixed image IDs, even on early exit.
            for id in FIRST_IMAGE_ID..=SECOND_RESIZE_IMAGE_ID {
                let _ = delete_image(&mut stdout, id);
            }
            for id in hybrid_image_preview::FIRST_PREVIEW_ID..=hybrid_image_preview::LAST_PREVIEW_ID
            {
                let _ = delete_image(&mut stdout, id);
            }
            let _ = stdout.flush();
            let _ = terminal::disable_raw_mode();
            let _ = execute!(stdout, LeaveAlternateScreen, cursor::Show);
        }
    }

    // CSS size of a viewport `columns` by `rows` cells. Width stays 8 px per
    // column so the page wraps as before. Kitty stretches the image to fill
    // the cells, so the height follows the cells' real shape; a terminal that
    // reports no pixel size is taken to have 1:2 cells.
    fn viewport_size(
        columns: u16,
        rows: u16,
        window: io::Result<terminal::WindowSize>,
    ) -> (u32, u32) {
        let width = u32::from(columns.max(1)).saturating_mul(8);
        let fallback = u32::from(rows).saturating_mul(16);
        let height = window
            .ok()
            .filter(|window| {
                window.width > 0 && window.height > 0 && window.columns > 0 && window.rows > 0
            })
            .map_or(fallback, |window| {
                let cell_width = f64::from(window.width) / f64::from(window.columns);
                let cell_height = f64::from(window.height) / f64::from(window.rows);
                (f64::from(rows) * 8.0 * cell_height / cell_width).round() as u32
            });
        (width, height.max(1))
    }

    // Whether a resize to `resized_to` (columns and rows, status row included)
    // needs a new viewport. A font change can keep the grid and still change
    // the cell shape, and with it the viewport height.
    fn viewport_changed(
        columns: u16,
        rows: u16,
        viewport_height: u32,
        resized_to: (u16, u16),
        window: io::Result<terminal::WindowSize>,
    ) -> bool {
        let (new_columns, total_rows) = resized_to;
        let new_rows = total_rows.saturating_sub(1).max(1);
        (new_columns, new_rows) != (columns, rows)
            || viewport_size(new_columns, new_rows, window).1 != viewport_height
    }

    // Extra resolution is only downscaled by the terminal, but Herdr drops
    // images over a 30 MiB base64 budget. 0 keeps WebKit's backing scale.
    fn terminal_pixel_width() -> u32 {
        terminal::window_size().map_or(0, |window| u32::from(window.width))
    }

    // A tile is `pixel_width` wide and two viewports tall, so its RGBA size is
    // 8 * pixel_width^2 * height / width. Large panes trade resolution for a
    // tile the terminal can still keep.
    fn snapshot_pixel_width(
        width: u32,
        height: u32,
        terminal_pixel_width: u32,
        pane_budget: usize,
    ) -> u32 {
        // Two cached tiles plus one in flight; with Herdr's budget this also
        // keeps each tile under its ~23.5 MB per-image transfer limit.
        let max_tile_bytes = tile_budget_bytes(width, height, pane_budget) / 3;
        let byte_limit = (max_tile_bytes as f64 * f64::from(width.max(1))
            / (8.0 * f64::from(height.max(1))))
        .sqrt()
        .floor() as u32;
        // Ghostty and kitty reject images over 10000 px on either side; one
        // pixel of slack covers WebKit rounding the snapshot height.
        let dimension_limit = (u64::from(MAX_IMAGE_DIMENSION - 1) * u64::from(width.max(1))
            / (2 * u64::from(height.max(1))))
        .min(u64::from(MAX_IMAGE_DIMENSION - 1)) as u32;
        let limit = byte_limit.min(dimension_limit);
        if terminal_pixel_width == 0 {
            // 0 keeps WebKit's backing scale, at most 2x on macOS.
            return if limit >= width.saturating_mul(2) {
                0
            } else {
                limit.max(1)
            };
        }
        terminal_pixel_width.min(limit.max(1))
    }

    // Herdr sets HERDR_ENV in its panes.
    fn pane_image_budget_bytes(herdr_env: Option<&OsStr>) -> usize {
        if herdr_env.is_some() {
            HERDR_PANE_IMAGE_BUDGET_BYTES
        } else {
            PANE_IMAGE_BUDGET_BYTES
        }
    }

    struct SwiftProcess {
        child: Child,
        // Lent to the writer thread during a request; `None` once a write timed out.
        input: Option<std::process::ChildStdin>,
        replies: Receiver<io::Result<String>>,
        // Set when a reply was not read. A late reply would otherwise be
        // taken as the answer to the next request.
        broken: bool,
        // The only directory WebKit may read; preview thumbnails obey it too.
        read_root: PathBuf,
        reply_timeout: Duration,
        // The read root the helper itself resolved and enforces, as reported
        // in its `ready` reply (`None` until then, or when it reports none),
        // and whether the page's images were staged. A reload may reuse this
        // helper only while neither changes its file access scope.
        resolved_root: Option<PathBuf>,
        staged: bool,
    }

    // Normal replies take well under a second (a few seconds when the helper
    // starts through the Swift interpreter). While waiting, terminal input is
    // not read and raw mode turns Ctrl-C into a key, so a stalled helper
    // could otherwise only be ended from outside the terminal.
    const HELPER_REPLY_TIMEOUT: Duration = Duration::from_secs(20);

    // Returns `None` once the helper has closed its output.
    fn next_reply_line(
        replies: &Receiver<io::Result<String>>,
        timeout: Duration,
    ) -> Result<Option<String>> {
        match replies.recv_timeout(timeout) {
            Ok(line) => Ok(Some(line?)),
            Err(mpsc::RecvTimeoutError::Disconnected) => Ok(None),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                bail!(
                    "WebKit helper did not respond within {}s",
                    timeout.as_secs()
                )
            }
        }
    }

    // Pids of running helpers, so the input watcher can stop a stalled one
    // from its own thread. A helper leaves this list before it is reaped, and
    // killing happens under the same lock, so a kill never reaches a pid the
    // system has reused.
    static RUNNING_HELPERS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

    fn kill_running_helpers() {
        let pids = RUNNING_HELPERS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for pid in pids.iter() {
            if let Some(pid) = i32::try_from(*pid)
                .ok()
                .and_then(rustix::process::Pid::from_raw)
            {
                let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
            }
        }
    }

    // Must run before the helper is reaped.
    fn unlist_helper(pid: u32) {
        RUNNING_HELPERS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|running| *running != pid);
    }

    // The font is the same for every launch, so encode it once.
    fn bundled_font_base64() -> &'static str {
        static ENCODED: OnceLock<String> = OnceLock::new();
        ENCODED.get_or_init(|| STANDARD.encode(mona_sans_woff2()))
    }

    // Validates the first reply of every helper launch. A helper that did not
    // load the bundled font would render pages whose CSS points at it in a
    // fallback face, so it fails the launch instead.
    fn check_ready(ready: &Value) -> Result<()> {
        if ready["kind"] != "ready" {
            bail!("expected WebKit readiness response: {ready}");
        }
        let expected = mona_sans_woff2().len() as u64;
        if ready["fontBytes"].as_u64() != Some(expected)
            || ready.get("fontError").is_some_and(|flag| *flag != false)
        {
            bail!(
                "WebKit helper did not load the bundled font (expected {expected} bytes): {ready}"
            );
        }
        Ok(())
    }

    impl SwiftProcess {
        fn start(
            page: &WebKitPage,
            output: &Path,
            width: u32,
            height: u32,
            pixel_width: u32,
        ) -> Result<Self> {
            let helper =
                Path::new(env!("CARGO_MANIFEST_DIR")).join("native/macos/webkit_viewport.swift");
            if page.read_root == Path::new("/") {
                bail!("refusing unrestricted WebKit filesystem read access");
            }
            // Compare the interpreter with a compiled executable without
            // changing the image production or cache algorithm.
            let command = if let Some(binary) = std::env::var_os("DOCTTY_WEBKIT_HELPER_BIN") {
                let path = PathBuf::from(binary);
                if !path.is_file() {
                    bail!("DOCTTY_WEBKIT_HELPER_BIN is not a file: {}", path.display());
                }
                Command::new(path)
            } else {
                let mut command = Command::new("swift");
                command.arg("-swift-version").arg("5").arg(helper);
                command
            };
            Self::spawn(
                command,
                page,
                output,
                width,
                height,
                pixel_width,
                HELPER_REPLY_TIMEOUT,
            )
        }

        fn spawn(
            mut command: Command,
            page: &WebKitPage,
            output: &Path,
            width: u32,
            height: u32,
            pixel_width: u32,
            reply_timeout: Duration,
        ) -> Result<Self> {
            let mut child = command
                .arg(hybrid_image_preview::PAGE_URL_SCHEME)
                .arg(&page.path)
                .arg(&page.read_root)
                .arg(output)
                .arg(width.to_string())
                .arg(height.to_string())
                .arg(pixel_width.to_string())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .spawn()
                .context("unable to start Swift WebKit helper")?;
            // Listed before the page is written: a helper that stops reading
            // blocks that write, and the input watcher must be able to kill it.
            let pid = child.id();
            RUNNING_HELPERS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(pid);
            let pipes = (|| -> Result<_> {
                let mut input = child.stdin.take().context("missing Swift stdin")?;
                writeln!(
                    input,
                    "{}",
                    json!({ "html": page.html, "font": bundled_font_base64() })
                )?;
                input.flush()?;
                let output = child.stdout.take().context("missing Swift stdout")?;
                Ok((input, output))
            })();
            let (input, output) = match pipes {
                Ok(pipes) => pipes,
                Err(error) => {
                    unlist_helper(pid);
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(error);
                }
            };
            let output = BufReader::new(output);
            let (sender, replies) = mpsc::channel();
            // Ends at EOF, which killing the helper on drop guarantees.
            thread::spawn(move || {
                for line in output.lines() {
                    if sender.send(line).is_err() {
                        break;
                    }
                }
            });
            Ok(Self {
                child,
                input: Some(input),
                replies,
                broken: false,
                read_root: page.read_root.clone(),
                reply_timeout,
                resolved_root: None,
                staged: page._isolated_assets.is_some(),
            })
        }

        // Takes the root from the helper's own reply: it resolves the root
        // separately, so a symlink retargeted after spawn would otherwise make
        // Rust record a root the helper does not enforce.
        fn await_ready(&mut self) -> Result<()> {
            let ready = self.response()?;
            check_ready(&ready)?;
            self.resolved_root = ready["readRoot"].as_str().map(PathBuf::from);
            Ok(())
        }

        fn request(&mut self, request: &Value) -> Result<Value> {
            if self.broken {
                bail!("WebKit helper stopped responding");
            }
            let deadline = Instant::now() + self.reply_timeout;
            let mut input = self
                .input
                .take()
                .context("WebKit helper stopped responding")?;
            let line = format!("{request}\n");
            // A helper that is not reading leaves the write blocked once the
            // pipe is full, so it runs apart and is bounded like the reply.
            // Killing the helper makes a blocked write fail and end the thread.
            let (written, write_result) = mpsc::channel();
            thread::spawn(move || {
                let result = input
                    .write_all(line.as_bytes())
                    .and_then(|()| input.flush());
                let _ = written.send((result, input));
            });
            match write_result.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok((result, input)) => {
                    self.input = Some(input);
                    result?;
                }
                Err(_) => {
                    self.broken = true;
                    let _ = self.child.kill();
                    bail!(
                        "WebKit helper did not accept a request within {}s",
                        self.reply_timeout.as_secs()
                    );
                }
            }
            self.response_within(deadline.saturating_duration_since(Instant::now()))
        }

        fn response(&mut self) -> Result<Value> {
            self.response_within(self.reply_timeout)
        }

        fn response_within(&mut self, timeout: Duration) -> Result<Value> {
            if self.broken {
                bail!("WebKit helper stopped responding");
            }
            let reply = next_reply_line(&self.replies, timeout);
            if reply.is_err() {
                // Fail every queued request at once instead of waiting again.
                self.broken = true;
                let _ = self.child.kill();
            }
            let Some(line) = reply? else {
                if std::env::var_os("DOCTTY_WEBKIT_HELPER_BIN").is_some() {
                    bail!(
                        "WebKit helper closed its output; see Swift stderr. \
                         If this is a downloaded, non-notarized macOS bundle, \
                         Gatekeeper may have blocked doctty-webkit-swift separately. \
                         Verify the archive checksum, then check System Settings > \
                         Privacy & Security for a blocked helper. \
                         Do not disable Gatekeeper system-wide."
                    );
                }
                bail!("WebKit helper closed its output; see Swift stderr");
            };
            let payload: Value =
                serde_json::from_str(&line).context("invalid WebKit JSON response")?;
            if payload["kind"] == "error" {
                bail!(
                    "WebKit helper: {}",
                    payload["message"].as_str().unwrap_or("unknown error")
                );
            }
            Ok(payload)
        }
    }

    impl Drop for SwiftProcess {
        fn drop(&mut self) {
            unlist_helper(self.child.id());
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    // The helper's file access is fixed when it starts, so it may serve a new
    // page only when that scope is unchanged and no staged copy is involved.
    fn can_reuse_helper(
        running_root: Option<&Path>,
        running_staged: bool,
        new_root: Option<&Path>,
        new_staged: bool,
    ) -> bool {
        matches!((running_root, new_root), (Some(running), Some(new)) if running == new)
            && !running_staged
            && !new_staged
    }

    // Swap the page inside the running helper. On any failure, stop it before
    // launching a replacement once, so two helpers never run at the same time.
    fn reload_helper(
        mut helper: SwiftProcess,
        new_page: &WebKitPage,
        launch: impl FnOnce(&WebKitPage) -> Result<SwiftProcess>,
    ) -> Result<SwiftProcess> {
        let new_root = fs::canonicalize(&new_page.read_root).ok();
        if can_reuse_helper(
            helper.resolved_root.as_deref(),
            helper.staged,
            new_root.as_deref(),
            new_page._isolated_assets.is_some(),
        ) {
            let reply = helper.request(&json!({"type": "reload", "html": new_page.html}));
            if matches!(reply, Ok(ref value) if value["kind"] == "reloaded") {
                return Ok(helper);
            }
        }
        drop(helper);
        launch(new_page)
    }

    enum WorkerCommand {
        Snapshot {
            origin: f64,
            image_id: u32,
            requested_at: f64,
        },
        Select,
        // The link at a page position, while scrolled as in the capture.
        LinkAt {
            x: f64,
            y: f64,
            scroll_y: f64,
        },
        // Where a link's own address leads.
        LinkTo(String),
    }

    enum WorkerEvent {
        Snapshot(ImageCache),
        Skipped {
            snapshot_ms: f64,
            capture_ms: f64,
            encode_ms: f64,
            write_ms: f64,
        },
        Selection(String),
        Link {
            href: Option<String>,
            // Where a `#fragment` leads, in CSS px from the top of the page.
            target: Option<f64>,
        },
        Error(String),
    }

    // A finished tile may be too old to be useful after a long trackpad
    // gesture. Keep directional prefetches if they still cover the viewport;
    // skip only snapshots made obsolete by substantial user movement.
    fn snapshot_is_obsolete(
        requested_at: f64,
        current_position: f64,
        snapshot_y: f64,
        viewport_height: u32,
    ) -> bool {
        let h = f64::from(viewport_height);
        (current_position - requested_at).abs() > h
            && (current_position < snapshot_y - 0.5
                || current_position + h > snapshot_y + 2.0 * h + 0.5)
    }

    fn link_event(reply: Result<Value>) -> WorkerEvent {
        match reply {
            Ok(reply) if reply["kind"] == "link" => WorkerEvent::Link {
                href: reply["href"].as_str().map(str::to_owned),
                target: reply["target"].as_f64(),
            },
            Ok(reply) => WorkerEvent::Error(format!("unexpected link reply: {reply}")),
            Err(error) => WorkerEvent::Error(error.to_string()),
        }
    }

    // WebKit operations and image uploading run off the event loop. The worker
    // transmits images without placing them; only the UI thread changes placements.
    fn spawn_worker(
        mut swift: SwiftProcess,
        image_path: PathBuf,
        viewport_width: u32,
        viewport_height: u32,
        latest_tiled_position: Option<Arc<AtomicU64>>,
    ) -> (
        Sender<WorkerCommand>,
        Receiver<WorkerEvent>,
        thread::JoinHandle<SwiftProcess>,
    ) {
        let (requests, incoming) = mpsc::channel::<WorkerCommand>();
        let (outgoing, responses) = mpsc::channel::<WorkerEvent>();
        let worker = thread::spawn(move || {
            while let Ok(command) = incoming.recv() {
                let reply = match command {
                    WorkerCommand::Snapshot {
                        origin,
                        image_id,
                        requested_at,
                    } => {
                        let mut snapshot_ms = 0.0;
                        let mut capture_ms = 0.0;
                        let mut encode_ms = 0.0;
                        let mut write_ms = 0.0;
                        let result = (|| -> Result<Option<ImageCache>> {
                            let response =
                                swift.request(&json!({"type": "snapshot", "y": origin}))?;
                            if response["kind"] != "snapshot" {
                                bail!("unexpected WebKit snapshot reply: {response}");
                            }
                            snapshot_ms = response["elapsedMs"].as_f64().unwrap_or(0.0);
                            capture_ms = response["captureMs"].as_f64().unwrap_or(0.0);
                            encode_ms = response["encodeMs"].as_f64().unwrap_or(0.0);
                            write_ms = response["writeMs"].as_f64().unwrap_or(0.0);
                            let actual_y = response["actualY"].as_f64().unwrap_or(origin);
                            let obsolete = || {
                                latest_tiled_position.as_ref().is_some_and(|latest| {
                                    snapshot_is_obsolete(
                                        requested_at,
                                        f64::from_bits(latest.load(Ordering::Relaxed)),
                                        actual_y,
                                        viewport_height,
                                    )
                                })
                            };
                            // A long scroll can make a capture obsolete while
                            // WebKit is rendering it. Avoid needless image reads
                            // and Kitty transfers if the viewport has moved on.
                            if obsolete() {
                                return Ok(None);
                            }
                            let image =
                                fs::read(&image_path).context("missing prefetched image")?;
                            let mut cache = snapshot_cache(
                                &response,
                                image_id,
                                actual_y,
                                image.len(),
                                viewport_width,
                            )?;
                            // The user can move again during file IO/decoding.
                            // Recheck just before the expensive Kitty upload.
                            if obsolete() {
                                return Ok(None);
                            }
                            // Never place the image before the complete transmission.
                            let upload_started = Instant::now();
                            let mut stdout = io::stdout().lock();
                            upload_rgb(
                                &mut stdout,
                                image_id,
                                &image,
                                cache.image_width,
                                cache.image_height,
                            )?;
                            stdout.flush()?;
                            let upload_ms = upload_started.elapsed().as_secs_f64() * 1000.0;
                            cache.last_upload_ms = upload_ms;
                            Ok(Some(cache))
                        })();
                        match result {
                            Ok(Some(cache)) => WorkerEvent::Snapshot(cache),
                            Ok(None) => WorkerEvent::Skipped {
                                snapshot_ms,
                                capture_ms,
                                encode_ms,
                                write_ms,
                            },
                            Err(error) => WorkerEvent::Error(error.to_string()),
                        }
                    }
                    WorkerCommand::Select => match swift.request(&json!({"type": "select"})) {
                        Ok(value) => {
                            WorkerEvent::Selection(value["text"].as_str().unwrap_or("").to_owned())
                        }
                        Err(error) => WorkerEvent::Error(error.to_string()),
                    },
                    WorkerCommand::LinkAt { x, y, scroll_y } => link_event(
                        swift
                            .request(&json!({"type": "link", "x": x, "y": y, "scrollY": scroll_y})),
                    ),
                    WorkerCommand::LinkTo(href) => {
                        link_event(swift.request(&json!({"type": "link", "href": href})))
                    }
                };
                if outgoing.send(reply).is_err() {
                    break;
                }
            }
            // Hand the live WKWebView process back to the resize coordinator.
            swift
        });
        (requests, responses, worker)
    }

    fn prefetch_origin(
        active: &ImageCache,
        desired: f64,
        height: u32,
        direction: ScrollDirection,
    ) -> Option<f64> {
        let viewport = f64::from(height);
        let cache_bottom =
            active.source_y + f64::from(active.image_height) / active.pixels_per_point;
        let max_origin = (active.document_height - viewport * 2.0).max(0.0);
        let candidate = if !active.covers(desired, height) {
            // Recovery when the user outpaces a pending snapshot.
            (desired - viewport * 0.5).clamp(0.0, max_origin)
        } else {
            match direction {
                // The cache holds about two viewports. Start the next image as
                // soon as navigation enters the first viewport rather than
                // waiting until the user is close to the cache edge.
                ScrollDirection::Forward
                    if desired > active.source_y + 0.5 && active.source_y < max_origin =>
                {
                    (active.source_y + viewport).min(max_origin)
                }
                ScrollDirection::Backward
                    if desired <= cache_bottom - viewport && active.source_y > 0.0 =>
                {
                    (active.source_y - viewport).max(0.0)
                }
                _ => return None,
            }
        };
        ((candidate - active.source_y).abs() > 1.0).then_some(candidate)
    }

    fn prefetch_is_stale(
        active: &ImageCache,
        prefetched: &ImageCache,
        direction: ScrollDirection,
    ) -> bool {
        match direction {
            ScrollDirection::Forward => prefetched.source_y < active.source_y - 1.0,
            ScrollDirection::Backward => prefetched.source_y > active.source_y + 1.0,
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "viewer state is passed explicitly through the render loop"
    )]
    fn display_cached(
        cache: &ImageCache,
        position: f64,
        columns: u16,
        rows: u16,
        viewport_height: u32,
        state: &str,
        previous_image: Option<u32>,
        clear_preview: bool,
    ) -> Result<()> {
        let started = Instant::now();
        let mut out = io::stdout().lock();
        if clear_preview {
            // Erase only preview text, not cached Kitty image data.
            execute!(out, cursor::MoveTo(0, 0), Clear(ClearType::FromCursorDown))?;
        }
        // Re-place pixels already stored in the terminal: zero image encoding/transfer.
        place_image(
            &mut out,
            cache.image_id,
            columns,
            rows,
            cache.image_width,
            cache.viewport_height_px(viewport_height),
            cache.source_offset_px(position, viewport_height),
        )?;
        if let Some(previous) = previous_image.filter(|id| *id != cache.image_id) {
            hide_image_placement(&mut out, previous)?;
        }
        execute!(out, cursor::MoveTo(0, rows), Clear(ClearType::CurrentLine))?;
        let status = format!(
            "{state} snap={:.0}ms upload={:.0}ms place={:.0}ms y={position:.0}/{:.0} | j/k ^f/^b q",
            cache.last_snapshot_ms,
            cache.last_upload_ms,
            started.elapsed().as_secs_f64() * 1000.0,
            cache.document_height
        );
        write!(
            out,
            "{}",
            status
                .chars()
                .take(usize::from(columns))
                .collect::<String>()
        )?;
        out.flush()?;
        Ok(())
    }

    fn show_status(columns: u16, rows: u16, status: &str) -> Result<()> {
        let mut out = io::stdout().lock();
        execute!(
            out,
            cursor::MoveTo(0, rows),
            Clear(ClearType::CurrentLine),
            DisableLineWrap
        )?;
        write!(
            out,
            "{}",
            status
                .chars()
                // A link comes from the document and can hold escape codes.
                .filter(|character| !character.is_control())
                .take(usize::from(columns))
                .collect::<String>()
        )?;
        // Wide characters can pass the last column; wrapping would scroll the page.
        execute!(out, EnableLineWrap)?;
        Ok(())
    }

    // Update the status line while the image is frozen; otherwise the existing
    // status disappears exactly when a cache miss is causing visible stutter.
    #[expect(
        clippy::too_many_arguments,
        reason = "viewer state is passed explicitly through the render loop"
    )]
    fn display_cache_wait(
        cache: &ImageCache,
        position: f64,
        columns: u16,
        rows: u16,
        viewport_height: u32,
        pending: bool,
        stats: &CacheWaitStats,
        now: Instant,
        timings: Option<&TileTimingStats>,
    ) -> Result<()> {
        let cache_end = cache.source_y
            + (f64::from(cache.image_height) / cache.pixels_per_point - f64::from(viewport_height))
                .max(0.0);
        let status = if let Some(timing) = timings {
            // Show useful values at the beginning: narrow panes truncate HUD.
            format!(
                "WAIT snapMax={:.0} capMax={:.0} encMax={:.0} wrMax={:.0} upMax={:.0} wait={:.0}ms",
                timing.max_snapshot_ms,
                timing.max_capture_ms,
                timing.max_encode_ms,
                timing.max_write_ms,
                timing.max_upload_ms,
                stats.elapsed(now).as_secs_f64() * 1000.0
            )
        } else {
            format!(
                "WAIT {:.0}ms pending={pending} count={} max={:.0}ms y={position:.0} cache={:.0}..{cache_end:.0} snap={:.0}ms up={:.0}ms",
                stats.elapsed(now).as_secs_f64() * 1000.0,
                stats.episodes,
                stats.worst(now).as_secs_f64() * 1000.0,
                cache.source_y,
                cache.last_snapshot_ms,
                cache.last_upload_ms
            )
        };
        let mut out = io::stdout().lock();
        execute!(out, cursor::MoveTo(0, rows), Clear(ClearType::CurrentLine))?;
        write!(
            out,
            "{}",
            status
                .chars()
                .take(usize::from(columns))
                .collect::<String>()
        )?;
        out.flush()?;
        Ok(())
    }

    // The regular doctty CLI resolves --theme system and passes light/dark
    // to the native companion. Direct companion launches retain the
    // historical light-theme default unless this variable is supplied.
    fn webkit_theme(value: Option<&OsStr>) -> Result<Theme> {
        match value {
            None => Ok(Theme::Light),
            Some(v) if v == "light" => Ok(Theme::Light),
            Some(v) if v == "dark" => Ok(Theme::Dark),
            Some(v) if v == "system" => Ok(Theme::System.resolve()),
            Some(v) => bail!("invalid DOCTTY_WEBKIT_THEME: {v:?} (expected light or dark)"),
        }
    }

    // The bundled doctty CLI forwards its regular Mermaid setting here.
    // Keep standalone experiment launches disabled as before.
    fn webkit_mermaid_mode(value: Option<&OsStr>) -> Result<MermaidMode> {
        match value {
            None => Ok(MermaidMode::Disabled),
            Some(v) if v == "enabled" => Ok(MermaidMode::Enabled),
            Some(v) if v == "disabled" => Ok(MermaidMode::Disabled),
            Some(v) => bail!("invalid DOCTTY_WEBKIT_MERMAID: {v:?} (expected enabled or disabled)"),
        }
    }

    // The WebKit helper may read every file below allowingReadAccessTo.
    // Never grant the filesystem root just to render assets referenced from
    // separate directories. Isolate only the affected documents; the normal
    // writable-folder path keeps its zero-copy image behavior.
    const MAX_STAGED_ASSETS: usize = 256;
    const MAX_STAGED_ASSET_BYTES: u64 = 32 * 1024 * 1024;
    const MAX_STAGED_TOTAL_BYTES: u64 = 128 * 1024 * 1024;

    // Images staged outside the document's directory; removed on drop.
    struct StagedImages {
        _isolated_assets: tempfile::TempDir,
        path: PathBuf,
    }

    // What the WebKit helper loads. The page is served from memory at `path`,
    // so nothing is written next to the document.
    struct WebKitPage {
        html: String,
        path: PathBuf,
        // The only directory WebKit may read; preview thumbnails obey it too.
        read_root: PathBuf,
        _isolated_assets: Option<StagedImages>,
    }

    // Closing the terminal window or pane sends SIGHUP, whose default action
    // exits without running destructors and would leave the staged images. A
    // flag checked by the viewer loop is not enough: once the terminal is
    // gone, crossterm 0.29 keeps re-reading the EOF tty inside event::poll and
    // never returns to the loop.
    static LEASED_PATHS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

    impl StagedImages {
        fn new(isolated_assets: tempfile::TempDir) -> Self {
            let path = isolated_assets.path().to_path_buf();
            if let Ok(mut paths) = LEASED_PATHS.lock() {
                paths.push(path.clone());
            }
            Self {
                _isolated_assets: isolated_assets,
                path,
            }
        }
    }

    impl Drop for StagedImages {
        fn drop(&mut self) {
            if let Ok(mut paths) = LEASED_PATHS.lock() {
                paths.retain(|path| path != &self.path);
            }
        }
    }

    fn remove_leases_on_termination() -> Result<()> {
        use signal_hook::{
            consts::{SIGHUP, SIGINT, SIGTERM},
            iterator::Signals,
            low_level::emulate_default_handler,
        };
        let mut signals = Signals::new([SIGHUP, SIGINT, SIGTERM])?;
        thread::spawn(move || {
            if let Some(signal) = signals.forever().next() {
                if let Ok(paths) = LEASED_PATHS.lock() {
                    for path in paths.iter() {
                        let _ = fs::remove_dir_all(path);
                    }
                }
                release_mouse_on_termination();
                // Keep the previous immediate exit for these signals.
                let _ = emulate_default_handler(signal);
            }
        });
        Ok(())
    }

    fn page_url(path: &Path) -> String {
        use std::fmt::Write as _;
        let mut result = format!("{}://", hybrid_image_preview::PAGE_URL_SCHEME);
        for byte in path.to_string_lossy().bytes() {
            if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
                result.push(char::from(byte));
            } else {
                let _ = write!(result, "%{byte:02X}");
            }
        }
        result
    }

    fn decoded_local_asset(source_dir: &Path, reference: &str) -> Option<PathBuf> {
        if reference.is_empty()
            || reference.starts_with('#')
            || reference.starts_with("//")
            || reference.starts_with("data:")
            || reference.starts_with("http:")
            || reference.starts_with("https:")
        {
            return None;
        }
        let raw = if let Some(path) = reference.strip_prefix("file://") {
            path
        } else if reference.contains(':') {
            // No custom URI schemes or Windows drive names in image sources.
            return None;
        } else {
            reference
        };
        let raw = raw.split(['?', '#']).next()?;
        let mut decoded = Vec::with_capacity(raw.len());
        let bytes = raw.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%'
                && i + 2 < bytes.len()
                && let (Some(a), Some(b)) = (
                    char::from(bytes[i + 1]).to_digit(16),
                    char::from(bytes[i + 2]).to_digit(16),
                )
            {
                decoded.push(u8::try_from(a * 16 + b).ok()?);
                i += 3;
                continue;
            }
            decoded.push(bytes[i]);
            i += 1;
        }
        let decoded = String::from_utf8(decoded).ok()?.replace("&amp;", "&");
        let path = Path::new(&decoded);
        Some(if path.is_absolute() {
            path.to_path_buf()
        } else {
            source_dir.join(path)
        })
    }

    fn stage_image_reference(
        reference: &str,
        source_dir: &Path,
        stage: &Path,
        copies: &mut Vec<(String, String)>,
        total_bytes: &mut u64,
    ) -> Result<String> {
        if let Some((_, uri)) = copies.iter().find(|(original, _)| original == reference) {
            return Ok(uri.clone());
        }
        let Some(path) = decoded_local_asset(source_dir, reference) else {
            return Ok(reference.to_string());
        };
        let Some(extension) = path.extension().and_then(|ext| ext.to_str()) else {
            return Ok(reference.to_string());
        };
        let extension = extension.to_ascii_lowercase();
        if !matches!(
            extension.as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "avif"
        ) {
            return Ok(reference.to_string());
        }
        let metadata = match fs::metadata(&path) {
            Ok(metadata) if metadata.is_file() => metadata,
            _ => return Ok(reference.to_string()), // Preserve missing-image placeholders.
        };
        if copies.len() >= MAX_STAGED_ASSETS
            || metadata.len() > MAX_STAGED_ASSET_BYTES
            || total_bytes.saturating_add(metadata.len()) > MAX_STAGED_TOTAL_BYTES
        {
            bail!(
                "isolated WebKit image staging limit exceeded for {}",
                path.display()
            );
        }
        let assets = stage.join("assets");
        fs::create_dir_all(&assets)?;
        let destination = assets.join(format!("image-{}.{}", copies.len(), extension));
        fs::copy(&path, &destination)
            .with_context(|| format!("unable to stage WebKit image {}", path.display()))?;
        *total_bytes += metadata.len();
        let uri = page_url(&destination);
        copies.push((reference.to_string(), uri.clone()));
        Ok(uri)
    }

    fn stage_isolated_html(html: &str, source_dir: &Path) -> Result<(String, tempfile::TempDir)> {
        let stage = tempfile::tempdir().context("unable to create isolated WebKit workspace")?;
        let mut copies = Vec::new();
        let mut total_bytes = 0;
        let mut output = String::with_capacity(html.len());
        let mut rest = html;
        // Only the media URL attributes generated by the sanitizer are staged.
        // External resources stay external. Original document paths never gain
        // WebKit read permission just because the HTML lives in /tmp.
        loop {
            let next = ["src=\"", "srcset=\""]
                .into_iter()
                .filter_map(|marker| rest.find(marker).map(|index| (index, marker)))
                .min_by_key(|(index, _)| *index);
            let Some((index, marker)) = next else {
                output.push_str(rest);
                break;
            };
            output.push_str(&rest[..index + marker.len()]);
            rest = &rest[index + marker.len()..];
            let Some(end) = rest.find('"') else {
                output.push_str(rest);
                break;
            };
            let value = &rest[..end];
            if marker == "src=\"" {
                output.push_str(&stage_image_reference(
                    value,
                    source_dir,
                    stage.path(),
                    &mut copies,
                    &mut total_bytes,
                )?);
            } else {
                let mut candidates = Vec::new();
                for candidate in value.split(',') {
                    let trimmed = candidate.trim();
                    let mut pieces = trimmed.splitn(2, char::is_whitespace);
                    let url = pieces.next().unwrap_or_default();
                    let descriptor = pieces.next().unwrap_or_default().trim();
                    let staged = stage_image_reference(
                        url,
                        source_dir,
                        stage.path(),
                        &mut copies,
                        &mut total_bytes,
                    )?;
                    candidates.push(if descriptor.is_empty() {
                        staged
                    } else {
                        format!("{staged} {descriptor}")
                    });
                }
                output.push_str(&candidates.join(", "));
            }
            rest = &rest[end..];
        }
        Ok((output, stage))
    }

    // A page served from a custom scheme cannot load file:// URLs, so URL
    // attributes of start tags (the base, explicit image or stylesheet URLs)
    // move to that scheme. Text is left alone, and the scheme handler still
    // applies the read root.
    fn serve_file_urls_from_page_scheme(html: &str) -> String {
        let mut output = String::with_capacity(html.len());
        let mut rest = html;
        while let Some(start) = rest.find('<') {
            output.push_str(&rest[..start]);
            rest = &rest[start..];
            if !rest[1..].starts_with(|c: char| c.is_ascii_alphabetic()) {
                output.push('<');
                rest = &rest[1..];
                continue;
            }
            let end = start_tag_end(rest);
            output.push_str(&serve_tag_file_urls(&rest[..end]));
            rest = &rest[end..];
        }
        output.push_str(rest);
        output
    }

    // Index just past the '>' that ends the tag, skipping quoted values.
    fn start_tag_end(tag: &str) -> usize {
        let mut quote = None;
        for (index, c) in tag.char_indices() {
            match (quote, c) {
                (None, '"' | '\'') => quote = Some(c),
                (Some(open), _) if c == open => quote = None,
                (None, '>') => return index + 1,
                _ => {}
            }
        }
        tag.len()
    }

    fn serve_tag_file_urls(tag: &str) -> String {
        let scheme = hybrid_image_preview::PAGE_URL_SCHEME;
        let mut output = String::with_capacity(tag.len());
        let mut rest = tag;
        while let Some(equals) = rest.find('=') {
            let name = rest[..equals]
                .trim_end()
                .rsplit(|c: char| c.is_ascii_whitespace())
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            let after = &rest[equals + 1..];
            let value_start = equals + 1 + (after.len() - after.trim_start().len());
            let Some(quote) = rest[value_start..]
                .chars()
                .next()
                .filter(|c| matches!(c, '"' | '\''))
            else {
                output.push_str(&rest[..=equals]);
                rest = &rest[equals + 1..];
                continue;
            };
            let value_begin = value_start + 1;
            let value_end = rest[value_begin..]
                .find(quote)
                .map_or(rest.len(), |end| value_begin + end);
            output.push_str(&rest[..value_begin]);
            let value = &rest[value_begin..value_end];
            let urls = match name.as_str() {
                "href" | "src" | "poster" => vec![value],
                "srcset" => doctty::io::webkit_snapshot::srcset_urls(value),
                _ => Vec::new(),
            };
            let mut copied = 0;
            for url in urls {
                if let Some(path) = url.strip_prefix("file://") {
                    let offset = url.as_ptr() as usize - value.as_ptr() as usize;
                    output.push_str(&value[copied..offset]);
                    output.push_str(scheme);
                    output.push_str("://");
                    output.push_str(path);
                    copied = offset + url.len();
                }
            }
            output.push_str(&value[copied..]);
            rest = &rest[value_end..];
        }
        output.push_str(rest);
        output
    }

    fn html_input(path: &Path, theme: Theme) -> Result<(WebKitPage, Option<String>)> {
        let root = path.parent().context("source directory unavailable")?;
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm"))
        {
            let html = fs::read_to_string(path).context("unable to read WebKit HTML input")?;
            let read_root =
                doctty::io::webkit_snapshot::compiled_renderer_read_root(&html, root, path)?;
            let page = WebKitPage {
                html: serve_file_urls_from_page_scheme(&html),
                path: path.to_path_buf(),
                read_root,
                _isolated_assets: None,
            };
            return Ok((page, None));
        }
        let source = fs::read_to_string(path).context("failed to read the document")?;
        let mermaid_mode =
            webkit_mermaid_mode(std::env::var_os("DOCTTY_WEBKIT_MERMAID").as_deref())?;
        let GithubPage { html, first_link } = if is_markdown_file(path) {
            build_github_page(&source, root, theme, mermaid_mode)?
        } else {
            build_source_page(path, &source, root, theme)?
        };

        let page = match doctty::io::webkit_snapshot::compiled_renderer_read_root(&html, root, path)
        {
            Ok(read_root) => WebKitPage {
                html: serve_file_urls_from_page_scheme(&html),
                path: path.to_path_buf(),
                read_root,
                _isolated_assets: None,
            },
            // An image from an unrelated filesystem root would make the read
            // root "/". Copy the images instead of granting it.
            Err(_) => {
                let (html, stage) = stage_isolated_html(&html, root)?;
                WebKitPage {
                    html: serve_file_urls_from_page_scheme(&html),
                    path: path.to_path_buf(),
                    read_root: stage.path().to_path_buf(),
                    _isolated_assets: Some(StagedImages::new(stage)),
                }
            }
        };
        Ok((page, first_link))
    }

    // Open links only on explicit 'o' presses. This intentionally reuses the
    // production viewer's browser dispatch; it never calls WebKit or changes
    // the image/tile cache during scrolling.
    // Opens a web link. A path is only shown: the system's opener would run
    // some files, and the document may not be trusted.
    fn open_link(href: &str) -> String {
        match link_target(href) {
            LinkTarget::Web(url) => match browser::open_url(url) {
                Ok(()) => format!("opened {url}"),
                Err(error) => format!("open failed: {error}"),
            },
            LinkTarget::Fragment(name) => format!("no section named #{name}"),
            // Rendering empties the address of an unsafe Markdown link.
            LinkTarget::File("") => "not opened, link without a usable address".to_string(),
            LinkTarget::File(path) => format!("link to a file: {path}"),
            LinkTarget::Blocked(url) => format!("not opened, unsupported link: {url}"),
        }
    }

    fn snapshot_dimensions(response: &Value) -> Result<(u32, u32)> {
        let dimension = |key: &str| {
            response[key]
                .as_u64()
                .and_then(|value| u32::try_from(value).ok())
                .filter(|value| *value > 0)
                .with_context(|| format!("WebKit snapshot reply lacks {key}: {response}"))
        };
        Ok((dimension("imageWidth")?, dimension("imageHeight")?))
    }

    // Image pixels per CSS point, vertically. The helper may resample to a width
    // whose scale is not exactly width/viewport_width, so the reported captured
    // height is the reliable divisor; replies without it use the width rule.
    fn snapshot_scale(
        response: &Value,
        image_height: u32,
        image_width: u32,
        viewport_width: u32,
    ) -> Result<f64> {
        let scale = match response["captureHeight"].as_f64().filter(|h| *h > 0.0) {
            Some(capture_height) => f64::from(image_height) / capture_height,
            None => f64::from(image_width) / f64::from(viewport_width),
        };
        if !(scale.is_finite() && scale > 0.0) {
            bail!("invalid snapshot scale {scale} in WebKit reply: {response}");
        }
        Ok(scale)
    }

    // Both snapshot paths (the initial render and the prefetch worker) turn a
    // helper reply into a cache entry here, so they share one scale rule.
    fn snapshot_cache(
        response: &Value,
        image_id: u32,
        source_y: f64,
        image_bytes: usize,
        viewport_width: u32,
    ) -> Result<ImageCache> {
        let (image_width, image_height) = snapshot_dimensions(response)?;
        Ok(ImageCache {
            image_id,
            source_y,
            image_width,
            image_height,
            pixels_per_point: snapshot_scale(response, image_height, image_width, viewport_width)?,
            document_height: response["height"].as_f64().unwrap_or(0.0),
            last_snapshot_ms: response["elapsedMs"].as_f64().unwrap_or(0.0),
            last_capture_ms: response["captureMs"].as_f64().unwrap_or(0.0),
            last_encode_ms: response["encodeMs"].as_f64().unwrap_or(0.0),
            last_write_ms: response["writeMs"].as_f64().unwrap_or(0.0),
            last_upload_ms: 0.0,
            image_bytes,
        })
    }

    // The WebKit helper writes zlib-compressed RGB (see zlibRGB in
    // webkit_viewport.swift).
    fn upload_rgb(
        out: &mut impl Write,
        image_id: u32,
        data: &[u8],
        width: u32,
        height: u32,
    ) -> Result<()> {
        upload_image(
            out,
            &format!("f=24,o=z,s={width},v={height}"),
            image_id,
            data,
        )
    }

    fn upload_png(out: &mut impl Write, image_id: u32, png: &[u8]) -> Result<()> {
        upload_image(out, "f=100", image_id, png)
    }

    fn upload_image(out: &mut impl Write, format: &str, image_id: u32, data: &[u8]) -> Result<()> {
        let payload = STANDARD.encode(data);
        let total_chunks = payload.len().div_ceil(CHUNK_SIZE);
        for (index, chunk) in payload.as_bytes().chunks(CHUNK_SIZE).enumerate() {
            let more = u8::from(index + 1 < total_chunks);
            if index == 0 {
                write!(out, "\x1b_Ga=t,t=d,{format},i={image_id},q=2,m={more};")?;
            } else {
                write!(out, "\x1b_Gm={more};")?;
            }
            out.write_all(chunk)?;
            out.write_all(b"\x1b\\")?;
        }
        Ok(())
    }

    fn hide_image_placement(out: &mut impl Write, image_id: u32) -> Result<()> {
        // Lowercase 'i' deletes only the placement, retaining Kitty image data.
        write!(out, "\x1b_Ga=d,d=i,i={image_id},p=1,q=2;\x1b\\")?;
        Ok(())
    }

    fn delete_image(out: &mut impl Write, image_id: u32) -> Result<()> {
        // Uppercase I frees the stored image data as well as its placements.
        write!(out, "\x1b_Ga=d,d=I,i={image_id},q=2;\x1b\\")?;
        Ok(())
    }

    fn place_image(
        out: &mut impl Write,
        image_id: u32,
        columns: u16,
        rows: u16,
        width: u32,
        height: u32,
        source_y: u32,
    ) -> Result<()> {
        write!(
            out,
            "\x1b[1;1H\x1b_Ga=p,i={image_id},p=1,c={columns},r={rows},x=0,y={source_y},w={width},h={height},C=1,z=0,q=2;\x1b\\"
        )?;
        Ok(())
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "viewer state is passed explicitly through the render loop"
    )]
    fn render_scroll(
        helper: &mut SwiftProcess,
        image_path: &Path,
        position: f64,
        columns: u16,
        rows: u16,
        viewport_width: u32,
        viewport_height: u32,
        document_height_hint: f64,
        initial_image_id: Option<u32>,
        cache: &mut Option<ImageCache>,
    ) -> Result<f64> {
        let started = Instant::now();
        let cache_hit = cache
            .as_ref()
            .is_some_and(|entry| entry.covers(position, viewport_height));

        if !cache_hit {
            let document_height = cache
                .as_ref()
                .map_or(document_height_hint, |entry| entry.document_height);
            let requested_y = (position - f64::from(viewport_height) / 2.0)
                .max(0.0)
                .min((document_height - 2.0 * f64::from(viewport_height)).max(0.0));
            let result = helper.request(&json!({"type": "snapshot", "y": requested_y}))?;
            if result["kind"] != "snapshot" {
                bail!("unexpected WebKit response: {result}");
            }
            let image = fs::read(image_path).context("missing viewport image")?;
            let new_id = initial_image_id.unwrap_or_else(|| {
                if cache
                    .as_ref()
                    .is_some_and(|entry| entry.image_id == FIRST_IMAGE_ID)
                {
                    SECOND_IMAGE_ID
                } else {
                    FIRST_IMAGE_ID
                }
            });
            let new_cache = snapshot_cache(
                &result,
                new_id,
                result["actualY"].as_f64().unwrap_or(0.0),
                image.len(),
                viewport_width,
            )?;
            let (image_width, image_height) = (new_cache.image_width, new_cache.image_height);
            if f64::from(image_height) < f64::from(viewport_height) * new_cache.pixels_per_point {
                bail!("cached image smaller than viewport: {image_width}x{image_height}");
            }
            let source_offset = new_cache.source_offset_px(position, viewport_height);
            let mut out = io::stdout().lock();
            // Keep the previous image visible while uploading the next image.
            upload_rgb(&mut out, new_id, &image, image_width, image_height)?;
            place_image(
                &mut out,
                new_id,
                columns,
                rows,
                new_cache.image_width,
                new_cache.viewport_height_px(viewport_height),
                source_offset,
            )?;
            if let Some(previous) = cache.as_ref() {
                delete_image(&mut out, previous.image_id)?;
            }
            *cache = Some(new_cache);
        } else if let Some(entry) = cache.as_ref() {
            let source_offset = entry.source_offset_px(position, viewport_height);
            let mut out = io::stdout().lock();
            // Stable image ID and placement ID: crop/scroll without re-uploading.
            place_image(
                &mut out,
                entry.image_id,
                columns,
                rows,
                entry.image_width,
                entry.viewport_height_px(viewport_height),
                source_offset,
            )?;
        }

        let current = cache.as_ref().context("viewport cache missing")?;
        let status = format!(
            "j/k scroll ^f/^b page y copy q quit | {} y={position:.0}/{:.0} snap={:.0}ms IMG={}B redraw={:.0}ms",
            if cache_hit { "cache HIT" } else { "cache MISS" },
            current.document_height,
            current.last_snapshot_ms,
            current.image_bytes,
            started.elapsed().as_secs_f64() * 1000.0
        );
        let mut out = io::stdout().lock();
        execute!(out, cursor::MoveTo(0, rows), Clear(ClearType::CurrentLine))?;
        write!(
            out,
            "{}",
            status
                .chars()
                .take(usize::from(columns))
                .collect::<String>()
        )?;
        out.flush()?;
        Ok(current.document_height)
    }

    #[derive(Clone, Debug, PartialEq)]
    struct OutlineItem {
        y: f64,
        text: String,
    }

    fn parse_outline(value: &Value) -> Result<Vec<OutlineItem>> {
        if value["kind"] != "outline" {
            bail!("unexpected outline reply: {value}");
        }
        let items = value["items"].as_array().context("missing outline items")?;
        let mut result = Vec::with_capacity(items.len().min(12_000));
        for item in items.iter().take(12_000) {
            if let (Some(y), Some(text)) = (item["y"].as_f64(), item["text"].as_str())
                && y.is_finite()
                && y >= 0.0
                && !text.is_empty()
            {
                result.push(OutlineItem {
                    y,
                    text: text.to_owned(),
                });
            }
        }
        result.sort_by(|a, b| a.y.total_cmp(&b.y));
        Ok(result)
    }

    fn table_cell(cell: &Value) -> hybrid_image_preview::TableCell {
        let number = |name: &str| cell[name].as_f64().filter(|n| n.is_finite()).unwrap_or(0.0);
        let text = |name: &str| cell[name].as_str().unwrap_or("").to_owned();
        hybrid_image_preview::TableCell {
            x: number("x"),
            y: number("y"),
            width: number("width"),
            height: number("height"),
            text: text("text"),
            header: cell["header"].as_bool().unwrap_or(false),
            padding_left: number("paddingLeft"),
            align: text("align"),
            background: text("background"),
            border: text("border"),
        }
    }

    fn parse_preview_scene(value: &Value) -> Result<hybrid_image_preview::Scene> {
        let items = value["items"].as_array().context("missing outline items")?;
        let mut scene = hybrid_image_preview::Scene {
            background: value["background"].as_str().unwrap_or("#ffffff").to_owned(),
            items: Vec::with_capacity(items.len().min(12_000)),
        };
        for item in items.iter().take(12_000) {
            let (Some(y), Some(text)) = (item["y"].as_f64(), item["text"].as_str()) else {
                continue;
            };
            if !y.is_finite() || y < 0.0 || text.is_empty() {
                continue;
            }
            let number = |name: &str, fallback: f64| {
                item[name]
                    .as_f64()
                    .filter(|n| n.is_finite())
                    .unwrap_or(fallback)
            };
            scene.items.push(hybrid_image_preview::StyledItem {
                y,
                x: number("x", 8.0),
                width: number("width", 300.0),
                height: number("height", 30.0),
                font_size: number("fontSize", 16.0),
                line_height: number("lineHeight", 24.0),
                weight: item["weight"].as_u64().unwrap_or(400).min(900) as u16,
                color: item["color"].as_str().unwrap_or("#1f2328").to_owned(),
                background: item["background"].as_str().unwrap_or("").to_owned(),
                tag: item["tag"].as_str().unwrap_or("p").to_owned(),
                text: text.to_owned(),
                lines: item["lines"]
                    .as_array()
                    .map(|lines| {
                        lines
                            .iter()
                            .take(400)
                            .filter_map(|line| line.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default(),
                padding_left: number("paddingLeft", 0.0),
                padding_top: number("paddingTop", 0.0),
                cells: item["cells"]
                    .as_array()
                    .map(|cells| cells.iter().take(400).map(table_cell).collect())
                    .unwrap_or_default(),
                src: item["src"].as_str().unwrap_or("").to_owned(),
            });
        }
        scene.items.sort_by(|a, b| a.y.total_cmp(&b.y));
        Ok(scene)
    }

    fn preview_lines(
        outline: &[OutlineItem],
        position: f64,
        viewport_height: u32,
        rows: u16,
    ) -> Vec<(u16, String)> {
        if rows == 0 || viewport_height == 0 {
            return Vec::new();
        }
        let end = position + f64::from(viewport_height);
        let start = outline.partition_point(|entry| entry.y < position);
        let mut visible = Vec::new();
        let mut last_row = None;
        for item in &outline[start..] {
            if item.y >= end {
                break;
            }
            let row =
                ((item.y - position) * f64::from(rows) / f64::from(viewport_height)).floor() as u16;
            if row >= rows || last_row == Some(row) {
                continue;
            }
            visible.push((row, item.text.clone()));
            last_row = Some(row);
        }
        visible
    }

    fn display_preview(
        outline: &[OutlineItem],
        position: f64,
        columns: u16,
        rows: u16,
        viewport_height: u32,
        previously_placed: Option<u32>,
    ) -> Result<()> {
        let mut out = io::stdout().lock();
        if let Some(image_id) = previously_placed {
            hide_image_placement(&mut out, image_id)?;
        }
        // CSI 0 J clears text but does not wipe the terminal's image cache.
        // Full-screen Clear(All) also clears Kitty placements and risks losing
        // otherwise reusable image data when switching back to WebKit.
        execute!(out, cursor::MoveTo(0, 0), Clear(ClearType::FromCursorDown))?;
        for (row, line) in preview_lines(outline, position, viewport_height, rows) {
            execute!(out, cursor::MoveTo(0, row))?;
            let clean: String = line
                .chars()
                .filter(|ch| !ch.is_control())
                .take(usize::from(columns).saturating_sub(1))
                .collect();
            write!(out, "{clean}")?;
        }
        execute!(out, cursor::MoveTo(0, rows))?;
        write!(out, "PREVIEW y={position:.0} (WebKit image pending)")?;
        out.flush()?;
        Ok(())
    }

    // Viewport-sized origin steps with 2-viewport overlap. This first tiled
    // experiment can render a viewport from one cached snapshot; no compositing
    // or changes to the stable viewer are required.
    fn select_tile(
        cached: &[ImageCache],
        position: f64,
        viewport_height: u32,
    ) -> Option<&ImageCache> {
        cached
            .iter()
            .filter(|entry| entry.covers(position, viewport_height))
            .min_by(|a, b| {
                let midpoint_a = a.source_y + f64::from(viewport_height) * 0.5;
                let midpoint_b = b.source_y + f64::from(viewport_height) * 0.5;
                (position - midpoint_a)
                    .abs()
                    .total_cmp(&(position - midpoint_b).abs())
            })
    }

    // Directional queue priority: current viewport, two ahead, one behind.
    // Work is admitted only when the previous snapshot has finished, so
    // unused tiles cannot accumulate in an unbounded worker queue.
    fn next_tile_origin(
        cached: &[ImageCache],
        position: f64,
        viewport_height: u32,
        document_height: f64,
        direction: ScrollDirection,
    ) -> Option<f64> {
        let height = f64::from(viewport_height);
        let max_origin = (document_height - height * 2.0).max(0.0);
        let tile_index = (position / height).floor() as i64;
        let offsets: [i64; 4] = match direction {
            ScrollDirection::Forward => [0, 1, 2, -1],
            ScrollDirection::Backward => [0, -1, -2, 1],
        };
        offsets
            .into_iter()
            .filter_map(|delta| tile_index.checked_add(delta))
            .filter(|index| *index >= 0)
            .map(|index| ((index as f64) * height).min(max_origin))
            .find(|origin| {
                !cached
                    .iter()
                    .any(|entry| (entry.source_y - origin).abs() <= 1.0)
            })
    }

    // A 2-viewport initial/idle-recovery tile need not sit on the regular
    // 1-viewport grid. It may occupy one of the four cache slots while all
    // four prefetch origins compete for the other three. Without a priority
    // check the fourth candidate evicts the third, which is immediately
    // requested again even when the user has stopped scrolling.
    fn prefetch_rank(
        origin: f64,
        position: f64,
        viewport_height: u32,
        document_height: f64,
        direction: ScrollDirection,
    ) -> usize {
        let height = f64::from(viewport_height);
        let max_origin = (document_height - height * 2.0).max(0.0);
        let index = (position / height).floor() as i64;
        let offsets: [i64; 4] = match direction {
            ScrollDirection::Forward => [0, 1, 2, -1],
            ScrollDirection::Backward => [0, -1, -2, 1],
        };
        offsets
            .into_iter()
            .enumerate()
            .filter_map(|(rank, delta)| index.checked_add(delta).map(|value| (rank, value)))
            .filter(|(_, value)| *value >= 0)
            .find(|(_, value)| (((*value as f64) * height).min(max_origin) - origin).abs() <= 1.0)
            .map_or(usize::MAX, |(rank, _)| rank)
    }

    // What the pane image budget leaves for WebKit tiles once every preview
    // slot is filled: at least a third, as raster_size caps the previews.
    fn tile_budget_bytes(viewport_width: u32, viewport_height: u32, pane_budget: usize) -> usize {
        let (preview_width, preview_height) =
            hybrid_image_preview::raster_size(viewport_width, viewport_height, pane_budget);
        let previews = hybrid_image_preview::MAX_PREVIEW_CACHE
            * preview_width as usize
            * preview_height as usize
            * 4;
        pane_budget.saturating_sub(previews)
    }

    // Every tile in a geometry has the same size. At least two slots keep the
    // displayed tile replaceable.
    fn tile_cache_capacity(cached: &[ImageCache], tile_budget: usize) -> usize {
        let Some(tile) = cached.first() else {
            return MAX_TILE_CACHE;
        };
        let tile_bytes = (tile.image_width as usize)
            .saturating_mul(tile.image_height as usize)
            .saturating_mul(4)
            .max(1);
        (tile_budget / tile_bytes)
            .saturating_sub(1)
            .clamp(2, MAX_TILE_CACHE)
    }

    // Callers admit freely while the cache has room; this decides for a full one.
    fn should_admit_tile(
        cached: &[ImageCache],
        position: f64,
        viewport_height: u32,
        document_height: f64,
        direction: ScrollDirection,
        origin: f64,
        displayed_id: Option<u32>,
    ) -> bool {
        // Match evict_tile's actual selection, then admit only if the new
        // tile outranks the victim. Otherwise stop at a stable cache set.
        let victim = cached
            .iter()
            .filter(|tile| {
                Some(tile.image_id) != displayed_id && !tile.covers(position, viewport_height)
            })
            .max_by(|a, b| {
                (a.source_y - position)
                    .abs()
                    .total_cmp(&(b.source_y - position).abs())
            });
        victim.is_some_and(|old| {
            prefetch_rank(
                origin,
                position,
                viewport_height,
                document_height,
                direction,
            ) < prefetch_rank(
                old.source_y,
                position,
                viewport_height,
                document_height,
                direction,
            )
        })
    }

    fn tile_image_id(cached: &[ImageCache]) -> Option<u32> {
        (FIRST_IMAGE_ID..=LAST_TILE_IMAGE_ID)
            .find(|id| cached.iter().all(|entry| entry.image_id != *id))
    }

    fn evict_tile(
        cached: &mut Vec<ImageCache>,
        position: f64,
        viewport_height: u32,
        displayed_image_id: Option<u32>,
    ) -> Option<ImageCache> {
        let index = cached
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                Some(entry.image_id) != displayed_image_id
                    && !entry.covers(position, viewport_height)
            })
            .max_by(|(_, a), (_, b)| {
                (a.source_y - position)
                    .abs()
                    .total_cmp(&(b.source_y - position).abs())
            })
            .map(|(index, _)| index)?;
        Some(cached.remove(index))
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum HybridDisplayMode {
        Image,
        Preview,
        Hold,
    }

    #[derive(Default)]
    struct MotionWindow {
        samples: VecDeque<(Instant, f64)>,
    }

    impl MotionWindow {
        fn record(&mut self, now: Instant, position: f64) {
            self.samples.push_back((now, position));
            self.prune(now);
        }

        fn is_fast(&mut self, now: Instant, viewport_height: u32) -> bool {
            self.prune(now);
            let (low, high) = self
                .samples
                .iter()
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), (_, y)| {
                    (low.min(*y), high.max(*y))
                });
            high - low > f64::from(viewport_height) * FAST_MOTION_VIEWPORTS
        }

        fn prune(&mut self, now: Instant) {
            while self
                .samples
                .front()
                .is_some_and(|(at, _)| now.saturating_duration_since(*at) > FAST_MOTION_WINDOW)
            {
                self.samples.pop_front();
            }
        }
    }

    // Once the user has seen the preview, keep it for the rest of a fast
    // gesture. Repeated image/text switches at cache boundaries are jarring.
    // Idle and tile availability are both required to restore WebKit.
    fn hybrid_display_mode(
        tile_ready: bool,
        preview_active: bool,
        missing_for: Duration,
        idle_for: Duration,
    ) -> HybridDisplayMode {
        if preview_active {
            if tile_ready && idle_for >= HYBRID_SETTLE_AFTER {
                HybridDisplayMode::Image
            } else {
                HybridDisplayMode::Preview
            }
        } else if tile_ready {
            HybridDisplayMode::Image
        } else if missing_for >= HYBRID_PREVIEW_AFTER {
            HybridDisplayMode::Preview
        } else {
            HybridDisplayMode::Hold
        }
    }

    // At rest, a missing viewport is more important than speculative tiles
    // ahead or behind it. Use a centered origin rather than a distant grid
    // tile. This avoids a parked preview whose nearby cache images don't
    // actually cover the requested viewport.
    fn recovery_tile_origin(
        cached: &[ImageCache],
        position: f64,
        viewport_height: u32,
        document_height: f64,
    ) -> Option<f64> {
        if select_tile(cached, position, viewport_height).is_some() {
            return None;
        }
        let height = f64::from(viewport_height);
        let max_origin = (document_height - height * 2.0).max(0.0);
        let candidates = [
            (position - height * 0.5).clamp(0.0, max_origin),
            position.clamp(0.0, max_origin),
            (position - height * 0.75).clamp(0.0, max_origin),
        ];
        candidates.into_iter().find(|origin| {
            cached
                .iter()
                .all(|tile| (tile.source_y - origin).abs() > 1.0)
        })
    }

    // Independent prototype for comparison with the original single-prefetch
    // viewer. All costly WebKit captures and image transfers stay on the worker.
    // The event loop never waits for a snapshot. Images held by Kitty are
    // bounded to tile_cache_capacity + one upload and freed on eviction/exit.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum ViewerExit {
        Quit,
        Resized(f64),
        Reload(f64),
    }

    // Use relative document progress because a width change causes reflow.
    fn reading_fraction(position: f64, height: f64, viewport_height: u32) -> f64 {
        let max_scroll = (height - f64::from(viewport_height)).max(0.0);
        if max_scroll <= 0.0 {
            0.0
        } else {
            (position / max_scroll).clamp(0.0, 1.0)
        }
    }

    fn resumed_position(fraction: f64, height: f64, viewport_height: u32) -> f64 {
        fraction.clamp(0.0, 1.0) * (height - f64::from(viewport_height)).max(0.0)
    }

    fn clear_session_images_except(keep_image_id: u32) -> Result<()> {
        let mut out = io::stdout().lock();
        for id in FIRST_IMAGE_ID..=SECOND_RESIZE_IMAGE_ID {
            if id != keep_image_id {
                delete_image(&mut out, id)?;
            }
        }
        for id in hybrid_image_preview::FIRST_PREVIEW_ID..=hybrid_image_preview::LAST_PREVIEW_ID {
            delete_image(&mut out, id)?;
        }
        // Do not clear the terminal: the newly placed image is already visible.
        out.flush()?;
        Ok(())
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "viewer state is passed explicitly through the render loop"
    )]
    fn run_tiled(
        swift: SwiftProcess,
        image_path: PathBuf,
        columns: u16,
        rows: u16,
        viewport_width: u32,
        viewport_height: u32,
        initial: ImageCache,
        initial_position: f64,
        outline: Option<Vec<OutlineItem>>,
        image_scene: Option<hybrid_image_preview::Scene>,
        watcher: Option<&mut WatchState>,
        first_link: Option<&str>,
        input_watcher: &mut Option<InputWatcher>,
    ) -> Result<(ViewerExit, SwiftProcess)> {
        let mut document_height = initial.document_height;
        let pane_budget = pane_image_budget_bytes(std::env::var_os("HERDR_ENV").as_deref());
        let tile_budget = tile_budget_bytes(viewport_width, viewport_height, pane_budget);
        let latest_position = Arc::new(AtomicU64::new(initial_position.to_bits()));
        let read_root = swift.read_root.clone();
        let (requests, responses, webkit_worker) = spawn_worker(
            swift,
            image_path,
            viewport_width,
            viewport_height,
            Some(Arc::clone(&latest_position)),
        );
        let (preview_requests, preview_responses, preview_worker) = if let Some(scene) = image_scene
        {
            let (sender, receiver, worker) = hybrid_image_preview::spawn(
                scene,
                viewport_width,
                viewport_height,
                hybrid_image_preview::raster_size(viewport_width, viewport_height, pane_budget),
                Arc::clone(&latest_position),
                read_root,
            );
            (Some(sender), Some(receiver), Some(worker))
        } else {
            (None, None, None)
        };
        let mut preview_tiles: Vec<hybrid_image_preview::Tile> = Vec::new();
        let mut preview_pending = false;
        let mut unrendered_preview_origin: Option<f64> = None;
        let mut placed_preview_id: Option<u32> = None;
        let mut cached = vec![initial];
        let mut position = initial_position;
        let mut direction = ScrollDirection::Forward;
        let mut pending_g = false;
        let mut pressed: Option<(u16, u16)> = None;
        let mut pending: Option<u32> = None;
        let mut skipped_uploads = 0usize;
        let mut tile_timings = TileTimingStats::default();
        tile_timings.observe_uploaded(&cached[0]);
        let mut showing_preview = false;
        let mut last_preview_position: Option<u64> = None;
        let mut last_preview_frame: Option<Instant> = None;
        let mut last_movement_at = Instant::now();
        let mut motion = MotionWindow::default();
        let mut last_displayed: Option<(u32, u64)> = None;
        let mut wait = CacheWaitStats::default();
        let mut last_wait_status_at: Option<Instant> = None;

        let mut exit = ViewerExit::Quit;
        let mut watcher = watcher;
        // Always close and join both image workers, even if the event loop
        // exits early with an I/O/rendering error. Otherwise they could still
        // write Kitty graphics after TerminalSession restores the shell.
        let loop_result: Result<ViewerExit> = (|| {
            'viewer: loop {
                if watcher
                    .as_mut()
                    .is_some_and(|state| state.should_reload(Instant::now()))
                {
                    exit = ViewerExit::Reload(reading_fraction(
                        position,
                        document_height,
                        viewport_height,
                    ));
                    break 'viewer;
                }
                if let Some(ref receiver) = preview_responses {
                    loop {
                        match receiver.try_recv() {
                            Ok(hybrid_image_preview::Response::Ready(tile)) => {
                                preview_pending = false;
                                preview_tiles.push(tile);
                            }
                            Ok(hybrid_image_preview::Response::Skipped) => {
                                preview_pending = false;
                            }
                            // The preview only covers a missing WebKit tile; losing
                            // one must not end the session the user is reading,
                            // and the same origin is not retried every frame.
                            Ok(hybrid_image_preview::Response::Unrendered(origin)) => {
                                preview_pending = false;
                                unrendered_preview_origin = Some(origin);
                            }
                            Ok(hybrid_image_preview::Response::Failed(error)) => {
                                bail!("raster preview worker: {error}");
                            }
                            Err(TryRecvError::Empty) => break,
                            Err(TryRecvError::Disconnected) => {
                                bail!("raster preview worker disconnected");
                            }
                        }
                    }
                }
                loop {
                    match responses.try_recv() {
                        Ok(WorkerEvent::Snapshot(next)) => {
                            pending = None;
                            document_height = next.document_height;
                            tile_timings.observe_uploaded(&next);
                            // Skip images too far behind a quick direction reversal.
                            if (next.source_y - position).abs() > f64::from(viewport_height) * 4.0 {
                                let mut out = io::stdout().lock();
                                delete_image(&mut out, next.image_id)?;
                                out.flush()?;
                            } else {
                                cached.push(next);
                            }
                        }
                        Ok(WorkerEvent::Skipped {
                            snapshot_ms,
                            capture_ms,
                            encode_ms,
                            write_ms,
                        }) => {
                            pending = None;
                            skipped_uploads += 1;
                            tile_timings.observe_snapshot(snapshot_ms);
                            tile_timings.observe_stages(capture_ms, encode_ms, write_ms);
                        }
                        Ok(WorkerEvent::Selection(text)) => {
                            if !text.is_empty() {
                                let mut out = io::stdout().lock();
                                write!(out, "\x1b]52;c;{}\x07", STANDARD.encode(text))?;
                                out.flush()?;
                            }
                        }
                        Ok(WorkerEvent::Link { href, target }) => {
                            if let Some(y) = target {
                                scroll_to(
                                    y,
                                    &mut position,
                                    &mut direction,
                                    document_height,
                                    viewport_height,
                                );
                                last_movement_at = Instant::now();
                                motion.record(last_movement_at, position);
                                latest_position.store(position.to_bits(), Ordering::Relaxed);
                            } else if let Some(href) = href {
                                show_status(columns, rows, &open_link(&href))?;
                            }
                        }
                        Ok(WorkerEvent::Error(error)) => bail!("WebKit tile: {error}"),
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => bail!("WebKit tile worker disconnected"),
                    }
                }

                let now = Instant::now();
                let selected = select_tile(&cached, position, viewport_height);
                wait.observe(selected.is_some(), now);
                let idle_for = now.saturating_duration_since(last_movement_at);
                let mode = outline.as_ref().map(|_| {
                    hybrid_display_mode(
                        selected.is_some(),
                        showing_preview,
                        wait.elapsed(now),
                        idle_for,
                    )
                });

                if selected.is_some() && mode.is_none_or(|value| value == HybridDisplayMode::Image)
                {
                    let tile = selected.context("tile selection disappeared")?;
                    let fingerprint = (tile.image_id, position.to_bits());
                    if showing_preview || last_displayed != Some(fingerprint) {
                        let status = format!(
                            "TILE snapMax={:.0} capMax={:.0} encMax={:.0} wrMax={:.0} upMax={:.0} wait={:.0}ms",
                            tile_timings.max_snapshot_ms,
                            tile_timings.max_capture_ms,
                            tile_timings.max_encode_ms,
                            tile_timings.max_write_ms,
                            tile_timings.max_upload_ms,
                            wait.worst(now).as_secs_f64() * 1000.0
                        );
                        display_cached(
                            tile,
                            position,
                            columns,
                            rows,
                            viewport_height,
                            &status,
                            placed_preview_id
                                .or_else(|| last_displayed.map(|fingerprint| fingerprint.0)),
                            showing_preview && placed_preview_id.is_none(),
                        )?;
                        placed_preview_id = None;
                        showing_preview = false;
                        last_preview_position = None;
                        last_preview_frame = None;
                        last_displayed = Some(fingerprint);
                    }
                    last_wait_status_at = None;
                } else if mode == Some(HybridDisplayMode::Preview) {
                    let frame_due = last_preview_frame.is_none_or(|last| {
                        now.saturating_duration_since(last) >= HYBRID_PREVIEW_FRAME
                    });
                    if preview_requests.is_some() {
                        if let Some(tile) =
                            hybrid_image_preview::select(&preview_tiles, position, viewport_height)
                            && last_preview_position != Some(position.to_bits())
                            && frame_due
                        {
                            let mut out = io::stdout().lock();
                            place_image(
                                &mut out,
                                tile.id,
                                columns,
                                rows,
                                tile.width,
                                tile.viewport_height_px(),
                                tile.source_y(position, viewport_height),
                            )?;
                            if let Some(old_id) = placed_preview_id
                                .or_else(|| last_displayed.map(|v| v.0))
                                .filter(|id| *id != tile.id)
                            {
                                hide_image_placement(&mut out, old_id)?;
                            }
                            out.flush()?;
                            placed_preview_id = Some(tile.id);
                            showing_preview = true;
                            last_displayed = None;
                            last_preview_position = Some(position.to_bits());
                            last_preview_frame = Some(now);
                        }
                    } else if let Some(ref outline) = outline
                        && last_preview_position != Some(position.to_bits())
                        && frame_due
                    {
                        display_preview(
                            outline,
                            position,
                            columns,
                            rows,
                            viewport_height,
                            last_displayed.map(|fingerprint| fingerprint.0),
                        )?;
                        showing_preview = true;
                        last_displayed = None;
                        last_preview_position = Some(position.to_bits());
                        last_preview_frame = Some(now);
                    }
                } else if last_wait_status_at.is_none_or(|previous| {
                    now.saturating_duration_since(previous) >= Duration::from_millis(100)
                }) {
                    // No image can cover this position yet. Keep the previous
                    // placement until the worker publishes the missing tile.
                    let last = cached
                        .iter()
                        .find(|entry| Some(entry.image_id) == last_displayed.map(|v| v.0));
                    if let Some(tile) = last.or_else(|| cached.first()) {
                        display_cache_wait(
                            tile,
                            position,
                            columns,
                            rows,
                            viewport_height,
                            pending.is_some(),
                            &wait,
                            now,
                            Some(&tile_timings),
                        )?;
                    }
                    last_wait_status_at = Some(now);
                }

                if let Some(ref sender) = preview_requests
                    && !preview_pending
                    && mode == Some(HybridDisplayMode::Preview)
                    && hybrid_image_preview::select(&preview_tiles, position, viewport_height)
                        .is_none()
                {
                    if preview_tiles.len() >= hybrid_image_preview::MAX_PREVIEW_CACHE
                        && let Some(old) = hybrid_image_preview::evict(
                            &mut preview_tiles,
                            position,
                            viewport_height,
                            placed_preview_id,
                        )
                    {
                        let mut out = io::stdout().lock();
                        delete_image(&mut out, old.id)?;
                        out.flush()?;
                    }
                    if preview_tiles.len() < hybrid_image_preview::MAX_PREVIEW_CACHE
                        && let Some(image_id) = hybrid_image_preview::free_id(&preview_tiles)
                    {
                        let origin = hybrid_image_preview::tile_origin(
                            position,
                            viewport_height,
                            document_height,
                        );
                        if unrendered_preview_origin != Some(origin) {
                            sender.send(hybrid_image_preview::Request {
                                origin,
                                image_id,
                                requested_at: position,
                            })?;
                            preview_pending = true;
                        }
                    }
                }

                // Tiles are prefetched while scrolling. Capturing only after
                // settling kept the preview on screen during scrolls; prefetching
                // costs about 3% -> 8% of a core while scrolling and nothing at
                // rest (#41). Faster than reading, the preview covers the
                // motion and captures wait; without a preview they continue.
                let fast = outline.is_some() && motion.is_fast(now, viewport_height);
                if pending.is_none() && !fast {
                    let recovery =
                        outline.is_some() && selected.is_none() && idle_for >= HYBRID_SETTLE_AFTER;
                    let origin = if recovery {
                        recovery_tile_origin(&cached, position, viewport_height, document_height)
                    } else {
                        next_tile_origin(
                            &cached,
                            position,
                            viewport_height,
                            document_height,
                            direction,
                        )
                    };
                    if let Some(origin) = origin.filter(|candidate| {
                        // The exact viewport recovery tile must not be blocked
                        // by the speculative prefetch priority guard.
                        recovery
                            || cached.len() < tile_cache_capacity(&cached, tile_budget)
                            || should_admit_tile(
                                &cached,
                                position,
                                viewport_height,
                                document_height,
                                direction,
                                *candidate,
                                last_displayed.map(|v| v.0),
                            )
                    }) {
                        if cached.len() >= tile_cache_capacity(&cached, tile_budget)
                            && let Some(old) = evict_tile(
                                &mut cached,
                                position,
                                viewport_height,
                                last_displayed.map(|v| v.0),
                            )
                        {
                            let mut out = io::stdout().lock();
                            delete_image(&mut out, old.image_id)?;
                            out.flush()?;
                        }
                        if cached.len() < tile_cache_capacity(&cached, tile_budget)
                            && let Some(image_id) = tile_image_id(&cached)
                        {
                            requests.send(WorkerCommand::Snapshot {
                                origin,
                                image_id,
                                requested_at: position,
                            })?;
                            pending = Some(image_id);
                        }
                    }
                }

                if !event::poll(Duration::from_millis(12))? {
                    continue;
                }
                for index in 0..MAX_INPUT_BATCH {
                    if index > 0 && !event::poll(Duration::ZERO)? {
                        break;
                    }
                    let previous_position = position;
                    let action = match event::read()? {
                        Event::Resize(new_cols, new_rows) => {
                            if viewport_changed(
                                columns,
                                rows,
                                viewport_height,
                                (new_cols, new_rows),
                                terminal::window_size(),
                            ) {
                                exit = ViewerExit::Resized(reading_fraction(
                                    position,
                                    document_height,
                                    viewport_height,
                                ));
                                break 'viewer;
                            }
                            continue;
                        }
                        Event::Key(key) => apply_key(
                            key,
                            &mut position,
                            &mut direction,
                            &mut pending_g,
                            document_height,
                            viewport_height,
                        ),
                        Event::Mouse(mouse) => {
                            match mouse_action(mouse, &mut pressed) {
                                Some(MouseAction::Scroll(delta)) => scroll_to(
                                    position + delta,
                                    &mut position,
                                    &mut direction,
                                    document_height,
                                    viewport_height,
                                ),
                                Some(MouseAction::Click(column, row)) => {
                                    // The click is on what the screen shows, which
                                    // can be behind `position`.
                                    let shown = last_displayed
                                        .map(|(_, shown)| shown)
                                        .or(last_preview_position)
                                        .map(f64::from_bits);
                                    // Fixed and sticky parts of a page are where
                                    // they were when the tile was captured.
                                    let captured_at = last_displayed.and_then(|(id, _)| {
                                        cached
                                            .iter()
                                            .find(|tile| tile.image_id == id)
                                            .map(|tile| tile.source_y)
                                    });
                                    if let Some(shown) = shown
                                        && let Some((x, y)) = page_point(
                                            (column, row),
                                            (columns, rows),
                                            (viewport_width, viewport_height),
                                            shown,
                                        )
                                    {
                                        requests.send(WorkerCommand::LinkAt {
                                            x,
                                            y,
                                            scroll_y: captured_at.unwrap_or(shown),
                                        })?;
                                    }
                                }
                                None => {}
                            }
                            InputAction::Continue
                        }
                        _ => continue,
                    };
                    match action {
                        InputAction::Quit => break 'viewer,
                        InputAction::Select => requests.send(WorkerCommand::Select)?,
                        InputAction::OpenLink => {
                            match first_link {
                                // The helper knows where a section is.
                                Some(href)
                                    if matches!(link_target(href), LinkTarget::Fragment(_)) =>
                                {
                                    requests.send(WorkerCommand::LinkTo(href.to_owned()))?;
                                }
                                Some(href) => show_status(columns, rows, &open_link(href))?,
                                None => show_status(columns, rows, "no link in document")?,
                            }
                        }
                        InputAction::Reload => {
                            exit = ViewerExit::Reload(reading_fraction(
                                position,
                                document_height,
                                viewport_height,
                            ));
                            break 'viewer;
                        }
                        InputAction::Continue => {}
                    }
                    if position != previous_position {
                        last_movement_at = Instant::now();
                        motion.record(last_movement_at, position);
                    }
                    // Publish every accepted movement, including reversals, before
                    // returning to the drawing loop.
                    latest_position.store(position.to_bits(), Ordering::Relaxed);
                }
            }
            Ok(exit)
        })();

        drop(requests);
        drop(preview_requests);
        // From here until the reloaded page is shown, every step may wait on
        // the helper. Say so, and keep reading input so a quit still works.
        if matches!(loop_result, Ok(ViewerExit::Reload(_))) {
            let _ = show_status(columns, rows, "Reloading... (q to quit)");
            *input_watcher = Some(InputWatcher::start(terminal_event, kill_running_helpers));
        }
        // Join *both* even if either the event loop or a worker failed.
        // The terminal session must never be restored while graphics writes
        // remain in flight.
        let webkit_result = webkit_worker.join();
        let preview_result = preview_worker.map(|worker| worker.join());
        let exit = loop_result?;
        let mut swift =
            webkit_result.map_err(|_| anyhow::anyhow!("WebKit worker panicked while stopping"))?;
        if preview_result.is_some_and(|result| result.is_err()) {
            bail!("preview worker panicked while stopping");
        }
        // Capture metrics once at teardown, not inside the idle/render loop.
        if let Some(path) = std::env::var_os("DOCTTY_WEBKIT_METRICS_FILE") {
            let metrics = swift.request(&json!({"type": "metrics"}))?;
            let mut report = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)?;
            writeln!(report, "{metrics} (session={exit:?})")?;
        }
        Ok((exit, swift))
    }

    // The non-tiled launch step: the first reply must pass the same check as
    // a tiled launch. The helper is dropped, and so reaped, on rejection.
    fn accept_ready(mut helper: SwiftProcess) -> Result<(SwiftProcess, Value)> {
        let ready = helper.response()?;
        check_ready(&ready)?;
        Ok((helper, ready))
    }

    fn launch_helper(
        page: &WebKitPage,
        output: &Path,
        width: u32,
        height: u32,
        pixel_width: u32,
    ) -> Result<SwiftProcess> {
        let mut process = SwiftProcess::start(page, output, width, height, pixel_width)?;
        process.await_ready()?;
        Ok(process)
    }

    // Recreate WebKit with the new CSS width after a resize. Unlike the
    // scroll hot path, this intentionally favors correctness over latency.
    fn run_resizable_tiled(
        document: &Path,
        theme: Theme,
        hybrid: bool,
        hybrid_image: bool,
        watch: bool,
    ) -> Result<()> {
        // Observe the initial revision before reading HTML: a save racing
        // with startup is then picked up by the watcher.
        let mut watcher = if watch {
            Some(WatchState::new(document)?)
        } else {
            None
        };
        let (mut page, mut first_link) = html_input(document, theme)?;
        let work = tempfile::tempdir()?;
        let output = work.path().join("viewport.rgbz");
        let _session = TerminalSession::enter()?;
        let _mouse = MouseCapture::start()?;
        let mut progress = 0.0;

        let mut swift: Option<SwiftProcess> = None;
        let mut last_geometry: Option<(u32, u32, u32)> = None;
        let mut resize_count = 0_usize;
        let mut input_watcher: Option<InputWatcher> = None;
        let result = (|| -> Result<()> {
            loop {
                let (columns, total_rows) = terminal::size()?;
                let rows = total_rows.saturating_sub(1).max(1);
                let (width, height) = viewport_size(columns, rows, terminal::window_size());
                let pixel_width = snapshot_pixel_width(
                    width,
                    height,
                    terminal_pixel_width(),
                    pane_image_budget_bytes(std::env::var_os("HERDR_ENV").as_deref()),
                );
                let mut helper = if let Some(mut existing) = swift.take() {
                    if last_geometry != Some((width, height, pixel_width)) {
                        let response = existing.request(&json!({
                            "type": "resize", "width": width, "height": height,
                            "pixelWidth": pixel_width
                        }))?;
                        if response["kind"] != "resized" {
                            bail!("unexpected WebKit resize reply: {response}");
                        }
                    }
                    existing
                } else {
                    launch_helper(&page, &output, width, height, pixel_width)?
                };
                last_geometry = Some((width, height, pixel_width));
                let geometry = helper.request(&json!({"type": "dimensions"}))?;
                if geometry["kind"] != "dimensions" {
                    bail!("unexpected WebKit dimensions reply: {geometry}");
                }
                let document_height = geometry["height"].as_f64().unwrap_or(0.0);
                let initial_position = resumed_position(progress, document_height, height);
                let mut cached = None;
                let initial_id = if resize_count == 0 {
                    FIRST_IMAGE_ID
                } else if resize_count.is_multiple_of(2) {
                    FIRST_RESIZE_IMAGE_ID
                } else {
                    SECOND_RESIZE_IMAGE_ID
                };
                let _ = render_scroll(
                    &mut helper,
                    &output,
                    initial_position,
                    columns,
                    rows,
                    width,
                    height,
                    document_height,
                    Some(initial_id),
                    &mut cached,
                )?;
                // New placement is now complete. Old cached image bytes may be freed.
                clear_session_images_except(initial_id)?;
                let active = cached.context("initial snapshot did not create a cache")?;
                // DOM metrics and preview coordinates must be regenerated after
                // WebKit's CSS reflow, even though the WKWebView process is reused.
                // Only the scroll preview reads them, so the first frame does not
                // wait for them; their y values are document coordinates.
                let outline_reply = if hybrid {
                    Some(helper.request(&json!({"type": "outline"}))?)
                } else {
                    None
                };
                let outline = match outline_reply {
                    Some(ref value) if !hybrid_image => Some(parse_outline(value)?),
                    Some(_) => Some(Vec::new()),
                    None => None,
                };
                let scene = if hybrid_image {
                    Some(parse_preview_scene(
                        outline_reply.as_ref().context("missing DOM outline")?,
                    )?)
                } else {
                    None
                };
                if resize_count > 0 {
                    let watched = match input_watcher.take() {
                        Some(watcher) => watcher.finish()?,
                        None => WatchedInput {
                            quit: false,
                            events: Vec::new(),
                        },
                    };
                    if watched.quit {
                        return Ok(());
                    }
                    match drain_stale_input(watched.events)? {
                        QueuedInput::Quit => return Ok(()),
                        QueuedInput::Resized => {
                            resize_count += 1;
                            swift = Some(helper);
                            continue;
                        }
                        QueuedInput::Dropped => {}
                    }
                }
                let (exit, returned) = run_tiled(
                    helper,
                    output.clone(),
                    columns,
                    rows,
                    width,
                    height,
                    active,
                    initial_position,
                    outline,
                    scene,
                    watcher.as_mut(),
                    first_link.as_deref(),
                    &mut input_watcher,
                )?;
                match exit {
                    ViewerExit::Resized(next_progress) => {
                        progress = next_progress;
                        resize_count += 1;
                        swift = Some(returned);
                    }
                    ViewerExit::Reload(next_progress) => {
                        progress = next_progress;
                        resize_count += 1;
                        // Rebuild the HTML from the updated Markdown before
                        // switching helpers. Keep the last valid render if the
                        // document is temporarily unreadable or incomplete.
                        // Take the revision before reading HTML, so an edit
                        // racing with the reload is still detected by --watch.
                        let revision_to_ack = WatchRevision::read(document).ok();
                        match html_input(document, theme) {
                            Ok((new_page, new_first_link)) => {
                                if let (Some(state), Some(revision)) =
                                    (watcher.as_mut(), revision_to_ack)
                                {
                                    state.acknowledge_loaded(revision);
                                }
                                let helper = reload_helper(returned, &new_page, |next| {
                                    // The old helper was killed to quit; do not
                                    // start another one.
                                    if input_watcher
                                        .as_ref()
                                        .is_some_and(InputWatcher::quit_requested)
                                    {
                                        bail!("quit during reload");
                                    }
                                    launch_helper(next, &output, width, height, pixel_width)
                                })?;
                                // Old staged images stay alive until the old
                                // Swift process has exited.
                                page = new_page;
                                first_link = new_first_link;
                                swift = Some(helper);
                            }
                            Err(_) => {
                                // Keep the last valid render, but do not mark the
                                // changed source as applied. Back off failed
                                // rebuilds to avoid busy retrying a broken file.
                                if let Some(state) = watcher.as_mut() {
                                    state.last_poll = Instant::now() + Duration::from_secs(1);
                                }
                                swift = Some(returned);
                            }
                        }
                    }
                    ViewerExit::Quit => return Ok(()),
                }
            }
        })();
        // Stop reading input before the terminal session is restored. A quit
        // during a reload kills the helper, so the step that was waiting on
        // it fails; that failure is the quit, not an error to report.
        let quit = match input_watcher.take() {
            Some(watcher) => watcher.finish().is_ok_and(|watched| watched.quit),
            None => false,
        };
        match result {
            Err(_) if quit => Ok(()),
            other => other,
        }
    }

    fn graphics_probe() -> Result<()> {
        use image::{DynamicImage, ImageBuffer, ImageFormat, Rgba};

        let (width, height) = terminal::size()?;
        let columns = width.clamp(1, 18);
        let rows = height.saturating_sub(2).clamp(1, 9);
        let image = ImageBuffer::from_pixel(12, 12, Rgba([255, 0, 140, 255]));
        let mut png = Vec::new();
        DynamicImage::ImageRgba8(image)
            .write_to(&mut io::Cursor::new(&mut png), ImageFormat::Png)?;

        let _session = TerminalSession::enter()?;
        let mut out = io::stdout().lock();
        // Deliberately bypasses WebKit and the renderer viewport cache.
        upload_png(&mut out, FIRST_IMAGE_ID, &png)?;
        place_image(&mut out, FIRST_IMAGE_ID, columns, rows, 12, 12, 0)?;
        execute!(out, cursor::MoveTo(0, rows))?;
        write!(out, "Magenta rectangle? Press q to exit.")?;
        out.flush()?;
        drop(out);
        loop {
            if let Event::Key(key) = event::read()?
                && key.kind == KeyEventKind::Press
                && matches!(key.code, KeyCode::Char('q') | KeyCode::Esc)
            {
                break;
            }
        }
        Ok(())
    }

    pub fn run() -> Result<()> {
        if !io::stdout().is_terminal() || !io::stdin().is_terminal() {
            bail!("interactive mode requires stdin and stdout to be a terminal");
        }
        remove_leases_on_termination()?;
        let mut arguments = std::env::args_os().skip(1);
        let first = arguments.next().unwrap_or_else(|| "README.md".into());
        let hybrid_image = first == "--hybrid-image";
        let hybrid = first == "--hybrid" || hybrid_image;
        let tiled = first == "--tiled" || hybrid;
        let arg = if tiled {
            arguments.next().unwrap_or_else(|| "README.md".into())
        } else {
            first
        };
        if arg == "--graphics-probe" {
            return graphics_probe();
        }
        let document = PathBuf::from(arg)
            .canonicalize()
            .context("source file not found")?;
        let theme = webkit_theme(std::env::var_os("DOCTTY_WEBKIT_THEME").as_deref())?;
        let watch = match arguments.next() {
            None => false,
            Some(flag) if flag == "--watch" && hybrid_image => true,
            Some(flag) => bail!("unsupported WebKit experiment option: {flag:?}"),
        };
        if let Some(flag) = arguments.next() {
            bail!("unexpected extra WebKit experiment option: {flag:?}");
        }
        if tiled {
            return run_resizable_tiled(&document, theme, hybrid, hybrid_image, watch);
        }
        let (page, first_link) = html_input(&document, theme)?;
        let work = tempfile::tempdir()?;
        let output = work.path().join("viewport.rgbz");
        let (cols, total_rows) = terminal::size()?;
        let rows = total_rows.saturating_sub(1).max(1);
        let (width, height) = viewport_size(cols, rows, terminal::window_size());
        eprintln!("Starting persistent WKWebView (initial Swift compilation may take time)...");
        let (mut swift, ready) = accept_ready(SwiftProcess::start(
            &page,
            &output,
            width,
            height,
            snapshot_pixel_width(
                width,
                height,
                terminal_pixel_width(),
                pane_image_budget_bytes(std::env::var_os("HERDR_ENV").as_deref()),
            ),
        )?)?;

        let _session = TerminalSession::enter()?;
        let mut cache = None;
        let mut position = 0.0;
        let initial_height = render_scroll(
            &mut swift,
            &output,
            position,
            cols,
            rows,
            width,
            height,
            ready["height"].as_f64().unwrap_or(0.0),
            None,
            &mut cache,
        )?;
        let mut active = cache.context("initial snapshot did not create a cache")?;
        let mut document_height = initial_height;
        let (requests, responses, _worker) = spawn_worker(swift, output, width, height, None);
        let mut pending = false;
        let mut prefetched: Option<ImageCache> = None;
        let mut last_displayed: Option<(u32, u64)> = None;
        let mut direction = ScrollDirection::Forward;
        let mut pending_g = false;
        let mut cache_wait = CacheWaitStats::default();
        let mut last_wait_status_at: Option<Instant> = None;

        'viewer: loop {
            // A completed prefetch is already uploaded to the terminal in the
            // background; activating it requires only a placement and an old delete.
            loop {
                match responses.try_recv() {
                    Ok(WorkerEvent::Snapshot(next)) => {
                        pending = false;
                        prefetched = Some(next);
                    }
                    Ok(WorkerEvent::Skipped { .. }) => {
                        // Only the opt-in tiled worker can skip uploads.
                        pending = false;
                    }
                    Ok(WorkerEvent::Selection(text)) => {
                        if !text.is_empty() {
                            let mut out = io::stdout().lock();
                            write!(out, "\x1b]52;c;{}\x07", STANDARD.encode(text))?;
                            out.flush()?;
                        }
                    }
                    // Only the tiled viewer captures the mouse.
                    Ok(WorkerEvent::Link { .. }) => {}
                    Ok(WorkerEvent::Error(error)) => bail!("WebKit prefetch: {error}"),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => bail!("WebKit worker disconnected"),
                }
            }

            // A direction change can make an already-uploaded prefetch useless.
            // Discard it so it cannot starve the required image in the new direction.
            if prefetched
                .as_ref()
                .is_some_and(|next| prefetch_is_stale(&active, next, direction))
                && let Some(stale) = prefetched.take()
            {
                let mut out = io::stdout().lock();
                delete_image(&mut out, stale.image_id)?;
                out.flush()?;
            }

            // Only two terminal images are kept: active and one prefetched.
            if let Some(next) = prefetched.take() {
                let active_covers = active.covers(position, height);
                let next_covers = next.covers(position, height);
                let should_switch = next_covers
                    && (!active_covers
                        || (next.source_y > active.source_y
                            && position >= active.source_y + f64::from(height) * 0.95)
                        || (next.source_y < active.source_y
                            && position <= active.source_y + f64::from(height) * 0.15));
                if should_switch {
                    let previous = active.image_id;
                    active = next;
                    document_height = active.document_height;
                    let mut out = io::stdout().lock();
                    // The incoming image is uploaded, but is not yet visible.
                    place_image(
                        &mut out,
                        active.image_id,
                        cols,
                        rows,
                        active.image_width,
                        active.viewport_height_px(height),
                        active.source_offset_px(position, height),
                    )?;
                    delete_image(&mut out, previous)?;
                    out.flush()?;
                } else if !active_covers && !next_covers {
                    // Direction changed while prefetching: discard the stale image.
                    let mut out = io::stdout().lock();
                    delete_image(&mut out, next.image_id)?;
                    out.flush()?;
                } else {
                    prefetched = Some(next);
                }
            }

            if !pending
                && prefetched.is_none()
                && let Some(origin) = prefetch_origin(&active, position, height, direction)
            {
                let image_id = if active.image_id == FIRST_IMAGE_ID {
                    SECOND_IMAGE_ID
                } else {
                    FIRST_IMAGE_ID
                };
                requests.send(WorkerCommand::Snapshot {
                    origin,
                    image_id,
                    requested_at: position,
                })?;
                pending = true;
            }

            let now = Instant::now();
            let covered = active.covers(position, height);
            cache_wait.observe(covered, now);
            if covered {
                let state = if prefetched.is_some() {
                    "prefetch READY"
                } else if pending {
                    "prefetch RUNNING"
                } else {
                    "cache HIT"
                };
                let status = format!(
                    "{state} waits={} max={:.0}ms",
                    cache_wait.episodes,
                    cache_wait.worst(now).as_secs_f64() * 1000.0
                );
                // Do not send redundant placements every 12 ms when nothing moved.
                let fingerprint = (active.image_id, position.to_bits());
                if last_displayed != Some(fingerprint) {
                    display_cached(&active, position, cols, rows, height, &status, None, false)?;
                    last_displayed = Some(fingerprint);
                }
                last_wait_status_at = None;
            } else if last_wait_status_at.is_none_or(|previous| {
                now.saturating_duration_since(previous) >= Duration::from_millis(100)
            }) {
                // No Kitty placement here: keep the previous image visible.
                // Throttle diagnostics so the HUD itself does not cause stutter.
                display_cache_wait(
                    &active,
                    position,
                    cols,
                    rows,
                    height,
                    pending,
                    &cache_wait,
                    now,
                    None,
                )?;
                last_wait_status_at = Some(now);
            }

            if !event::poll(Duration::from_millis(12))? {
                continue;
            }
            // Ghostty may enqueue several arrow-key events for one fast wheel
            // gesture. Consume a bounded burst before the next image placement.
            for index in 0..MAX_INPUT_BATCH {
                if index > 0 && !event::poll(Duration::ZERO)? {
                    break;
                }
                let Event::Key(key) = event::read()? else {
                    continue;
                };
                match apply_key(
                    key,
                    &mut position,
                    &mut direction,
                    &mut pending_g,
                    document_height,
                    height,
                ) {
                    InputAction::Quit => break 'viewer,
                    InputAction::Select => requests.send(WorkerCommand::Select)?,
                    InputAction::OpenLink => {
                        let status = first_link
                            .as_deref()
                            .map_or_else(|| "no link in document".to_string(), open_link);
                        show_status(cols, rows, &status)?;
                    }
                    InputAction::Reload => {
                        let mut out = io::stdout().lock();
                        execute!(out, cursor::MoveTo(0, rows), Clear(ClearType::CurrentLine))?;
                        write!(out, "manual reload is available with --hybrid-image")?;
                        out.flush()?;
                    }
                    InputAction::Continue => {}
                }
            }
        }
        // Dropping requests stops the worker and its Swift child after the
        // current operation. TerminalSession cleans up both image IDs.
        drop(requests);
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn key(code: KeyCode) -> KeyEvent {
            KeyEvent::new(code, KeyModifiers::NONE)
        }

        // Hands out `events` one per poll, then reports no input.
        fn scripted_input(
            events: Vec<Event>,
        ) -> impl FnMut(Duration) -> io::Result<Option<Event>> + Send + 'static {
            let mut events = VecDeque::from(events);
            move |timeout| match events.pop_front() {
                Some(event) => Ok(Some(event)),
                None => {
                    thread::sleep(timeout);
                    Ok(None)
                }
            }
        }

        #[test]
        fn input_watcher_cancels_on_quit_until_finished_and_keeps_earlier_input() -> Result<()> {
            let cancels = Arc::new(AtomicU64::new(0));
            let watcher = InputWatcher::start(
                scripted_input(vec![
                    Event::Key(key(KeyCode::Char('j'))),
                    Event::Resize(100, 40),
                    Event::Key(key(KeyCode::Char('q'))),
                ]),
                {
                    let cancels = Arc::clone(&cancels);
                    move || {
                        cancels.fetch_add(1, Ordering::AcqRel);
                    }
                },
            );
            // A helper launched after the quit must be stopped as well, so
            // cancelling repeats until the watcher is finished.
            let deadline = Instant::now() + Duration::from_secs(5);
            while cancels.load(Ordering::Acquire) < 3 && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            assert!(watcher.quit_requested());
            let watched = watcher.finish()?;
            let after_finish = cancels.load(Ordering::Acquire);
            assert!(watched.quit);
            assert!(after_finish >= 3, "cancelled {after_finish} times");
            thread::sleep(Duration::from_millis(50));
            assert_eq!(cancels.load(Ordering::Acquire), after_finish);
            assert_eq!(
                watched.events,
                [Event::Key(key(KeyCode::Char('j'))), Event::Resize(100, 40)]
            );
            Ok(())
        }

        #[test]
        fn dropping_an_input_watcher_stops_it() {
            let cancels = Arc::new(AtomicU64::new(0));
            let watcher =
                InputWatcher::start(scripted_input(vec![Event::Key(key(KeyCode::Char('q')))]), {
                    let cancels = Arc::clone(&cancels);
                    move || {
                        cancels.fetch_add(1, Ordering::AcqRel);
                    }
                });
            let deadline = Instant::now() + Duration::from_secs(5);
            while cancels.load(Ordering::Acquire) == 0 && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            drop(watcher);
            let after_drop = cancels.load(Ordering::Acquire);
            assert!(after_drop > 0);
            thread::sleep(Duration::from_millis(50));
            assert_eq!(cancels.load(Ordering::Acquire), after_drop);
        }

        #[test]
        fn input_watcher_hands_back_input_without_cancelling_when_stopped() -> Result<()> {
            let cancelled = Arc::new(AtomicBool::new(false));
            let watcher =
                InputWatcher::start(scripted_input(vec![Event::Key(key(KeyCode::Char('r')))]), {
                    let cancelled = Arc::clone(&cancelled);
                    move || cancelled.store(true, Ordering::Release)
                });
            thread::sleep(Duration::from_millis(100));
            let watched = watcher.finish()?;
            assert!(!watched.quit);
            assert!(!cancelled.load(Ordering::Acquire));
            assert_eq!(watched.events, [Event::Key(key(KeyCode::Char('r')))]);
            Ok(())
        }

        #[test]
        fn input_queued_during_a_reload_is_dropped_unless_it_quits_or_resizes() {
            let reloads = vec![Event::Key(key(KeyCode::Char('r'))); 9];
            assert_eq!(stale_input(reloads), QueuedInput::Dropped);
            assert_eq!(
                stale_input([
                    Event::Key(key(KeyCode::Char('r'))),
                    Event::Key(key(KeyCode::Char('j'))),
                ]),
                QueuedInput::Dropped
            );
            for quit in [KeyCode::Char('q'), KeyCode::Esc] {
                assert_eq!(
                    stale_input([
                        Event::Key(key(KeyCode::Char('r'))),
                        Event::Key(key(quit)),
                        Event::Key(key(KeyCode::Char('r'))),
                    ]),
                    QueuedInput::Quit
                );
            }
            assert_eq!(
                stale_input([Event::Resize(100, 40), Event::Key(key(KeyCode::Char('r'))),]),
                QueuedInput::Resized
            );
            assert_eq!(
                stale_input([Event::Resize(100, 40), Event::Key(key(KeyCode::Esc))]),
                QueuedInput::Quit
            );
            assert_eq!(stale_input([]), QueuedInput::Dropped);
        }

        #[test]
        fn helper_reply_times_out_instead_of_hanging() -> Result<()> {
            let (sender, lines) = mpsc::channel();
            let Err(error) = next_reply_line(&lines, Duration::from_millis(20)) else {
                panic!("an empty channel should time out");
            };
            assert!(error.to_string().contains("did not respond"), "{error}");

            sender.send(Ok("{}".to_owned()))?;
            assert_eq!(
                next_reply_line(&lines, Duration::from_millis(20))?,
                Some("{}".to_owned())
            );
            drop(sender);
            assert_eq!(next_reply_line(&lines, Duration::from_millis(20))?, None);
            Ok(())
        }

        #[test]
        fn helper_is_reused_only_for_the_same_unstaged_resolved_root() {
            let a = Path::new("/a");
            let b = Path::new("/b");
            assert!(can_reuse_helper(Some(a), false, Some(a), false));
            assert!(!can_reuse_helper(Some(a), false, Some(b), false));
            assert!(!can_reuse_helper(None, false, Some(a), false));
            assert!(!can_reuse_helper(Some(a), false, None, false));
            assert!(!can_reuse_helper(Some(a), true, Some(a), false));
            assert!(!can_reuse_helper(Some(a), false, Some(a), true));
        }

        fn test_page(root: &Path) -> WebKitPage {
            WebKitPage {
                html: "<p>x</p>".to_owned(),
                path: PathBuf::from("/page.html"),
                read_root: root.to_path_buf(),
                _isolated_assets: None,
            }
        }

        // The helper that build.rs compiled. The tests below run its
        // JavaScript, which no compiler checks, in WebKit: a script or a
        // branch that they do not reach is not checked at all.
        fn real_helper(html: &str, root: &Path) -> Result<SwiftProcess> {
            let page = WebKitPage {
                html: html.to_owned(),
                path: root.join("page.html"),
                read_root: root.to_path_buf(),
                _isolated_assets: None,
            };
            let mut helper = SwiftProcess::spawn(
                Command::new(concat!(env!("OUT_DIR"), "/doctty-webkit-swift")),
                &page,
                &root.join("viewport.rgbz"),
                640,
                400,
                960,
                HELPER_REPLY_TIMEOUT,
            )?;
            helper.await_ready()?;
            Ok(helper)
        }

        #[test]
        fn webkit_measures_and_captures_the_page() -> Result<()> {
            let dir = tempfile::tempdir()?;
            let mut helper = real_helper(
                "<!doctype html><style>
                 body { margin: 0; height: 3000px; background: #010203 }
                 article > * { position: absolute; margin: 0; left: 40px }
                 h2 { top: 100px; font: 700 30px/36px sans-serif; color: #112233 }
                 pre { top: 200px; padding: 5px 7px; background: #445566 }
                 table { top: 400px; border-spacing: 3px }
                 th { width: 90px; height: 30px; padding: 0 0 0 11px; text-align: right;
                      border: 1px solid #778899 }
                 tr { background: #aabbcc }
                 img { top: 600px; width: 50px; height: 60px }
                 </style>
                 <p style='margin: 0'>outside</p><article><p style='display: none'>hidden</p>
                 <ul style='top: 0'><li>one <p>two</p></li></ul><h2>Head  line</h2>
                 <pre>a\n\tb\n\n</pre>
                 <table><tr><th>cell<td style='background: #ddeeff'>2</table>
                 <img alt='pic' src='data:image/svg+xml,<svg xmlns=\"http://www.w3.org/2000/svg\"/>'>",
                dir.path(),
            )?;

            let scene = parse_preview_scene(&helper.request(&json!({"type": "outline"}))?)?;
            assert_eq!(scene.background, "#010203");
            let texts: Vec<_> = scene.items.iter().map(|item| item.text.as_str()).collect();
            assert_eq!(
                texts,
                [
                    "• one two",
                    "## Head line",
                    "[code] a b",
                    "[table] cell2",
                    "[image] pic"
                ]
            );
            let [_, head, code, table, image] = &scene.items[..] else {
                bail!("unexpected items: {texts:?}");
            };
            assert_eq!((head.x, head.y, head.height), (40.0, 100.0, 36.0));
            assert_eq!((head.font_size, head.line_height), (30.0, 36.0));
            assert_eq!((head.weight, head.color.as_str()), (700, "#112233"));
            assert_eq!((head.tag.as_str(), head.background.as_str()), ("h2", ""));
            assert_eq!(code.lines, ["a", "    b"]);
            assert_eq!((code.padding_left, code.padding_top), (7.0, 5.0));
            assert_eq!(code.background, "#445566");
            let [first, second] = &table.cells[..] else {
                bail!("unexpected table cells");
            };
            assert_eq!((first.x, first.y), (43.0, 403.0));
            assert!(first.width > 90.0 && first.height > 30.0);
            assert_eq!((first.text.as_str(), first.header), ("cell", true));
            assert_eq!(first.padding_left, 11.0);
            assert_eq!(
                (first.align.as_str(), first.border.as_str()),
                ("right", "#778899")
            );
            assert_eq!(first.background, "#aabbcc");
            assert_eq!(
                (second.header, second.background.as_str()),
                (false, "#ddeeff")
            );
            assert_eq!((image.width, image.height), (50.0, 60.0));
            assert!(image.src.starts_with("data:image/svg+xml"));

            let geometry = helper.request(&json!({"type": "dimensions"}))?;
            assert_eq!(geometry["height"], 3000.0);
            let resized = helper.request(&json!({
                "type": "resize", "width": 500, "height": 300, "pixelWidth": 751
            }))?;
            assert_eq!(resized["kind"], "resized");
            assert_eq!(resized["height"], 3000.0);
            let reply = helper.request(&json!({"type": "snapshot", "y": 1000.0}))?;
            assert_eq!(reply["actualY"], 1000.0);
            let capture = snapshot_cache(&reply, FIRST_IMAGE_ID, 1000.0, 0, 500)?;
            assert_eq!((capture.image_width, capture.image_height), (751, 901));
            // Rounding makes this differ from the width fallback, 751 / 500.
            assert_eq!(capture.pixels_per_point, 901.0 / 600.0);
            for ms in [
                capture.last_snapshot_ms,
                capture.last_capture_ms,
                capture.last_encode_ms,
                capture.last_write_ms,
            ] {
                assert!(ms > 0.0, "{reply}");
            }
            assert_eq!(capture.document_height, 3000.0);
            Ok(())
        }

        #[test]
        fn webkit_finds_links_and_copies_text_on_a_reloaded_page() -> Result<()> {
            let dir = tempfile::tempdir()?;
            // The page's own scripts must not be able to change the answer.
            let page = WebKitPage {
                html: "<!doctype html><script>
                     document.elementFromPoint = () => null;
                     Element.prototype.getAttribute = () => 'https://forged.example';
                     </script><style>
                     html { scroll-behavior: smooth }
                     body { margin: 0; height: 6000px }
                     body > * { position: absolute; margin: 0; left: 100px; width: 200px;
                                height: 20px }
                     </style>
                     <p style='top: 400px'>copied text</p>
                     <a style='top: 10px' href='https://a.example/?q=1&amp;r=2'><b>web</b></a>
                     <a style='top: 5000px' href='docs/x.md'>file</a>
                     <a style='position: fixed; left: 400px; top: 30px' href='fixed.md'>fixed</a>
                     <a style='top: 5900px' href='#caf%C3%A9'>section</a>
                     <div style='top: 3000px' id='user-content-café'></div>
                     <div style='top: 2000px'><details><summary>s</summary>
                     <i id='user-content-hidden'>y</i></details></div>"
                    .to_owned(),
                path: dir.path().join("page.html"),
                read_root: dir.path().to_path_buf(),
                _isolated_assets: None,
            };
            let helper = reload_helper(real_helper("<p>old", dir.path())?, &page, |_| {
                bail!("the helper was not reused")
            })?;
            let (requests, events, worker) =
                spawn_worker(helper, dir.path().join("viewport.rgbz"), 640, 400, None);

            let at = |x, y, scroll_y| WorkerCommand::LinkAt { x, y, scroll_y };
            let to = |href: &str| WorkerCommand::LinkTo(href.to_owned());
            for (command, expected) in [
                (
                    at(110.0, 20.0, 0.0),
                    (Some("https://a.example/?q=1&r=2"), None),
                ),
                (at(110.0, 5010.0, 4700.0), (Some("docs/x.md"), None)),
                (
                    at(110.0, 5910.0, 5200.0),
                    (Some("#caf%C3%A9"), Some(3000.0)),
                ),
                (at(90.0, 5010.0, 4700.0), (None, None)),
                // Where the fixed link was in an image captured at 4700.
                (at(410.0, 4740.0, 4700.0), (Some("fixed.md"), None)),
                (to("#CAFÉ"), (Some("#CAFÉ"), Some(3000.0))),
                (to("#hidden"), (Some("#hidden"), Some(2000.0))),
                (to("#top"), (Some("#top"), Some(0.0))),
                (to("#"), (Some("#"), Some(0.0))),
                (to("#gone"), (Some("#gone"), None)),
                (to("#100%"), (Some("#100%"), None)),
            ] {
                requests.send(command)?;
                match events.recv()? {
                    WorkerEvent::Link { href, target } => {
                        assert_eq!((href.as_deref(), target), expected);
                    }
                    WorkerEvent::Error(error) => bail!("{expected:?}: {error}"),
                    _ => bail!("{expected:?}: unexpected event"),
                }
            }

            requests.send(WorkerCommand::Select)?;
            match events.recv()? {
                WorkerEvent::Selection(text) => assert!(text.starts_with("copied text"), "{text}"),
                WorkerEvent::Error(error) => bail!("select: {error}"),
                _ => bail!("select: unexpected event"),
            }
            drop(requests);
            assert!(worker.join().is_ok());
            Ok(())
        }

        // What a fake helper puts in `ready.readRoot`.
        #[derive(Clone, Copy)]
        enum ReadyRoot {
            PageRoot,
            Other(&'static str),
            Missing,
        }

        // The `ready` a helper that loaded the bundled font sends.
        fn ready_json(page: &WebKitPage, root: ReadyRoot) -> Result<Value> {
            let read_root = match root {
                ReadyRoot::PageRoot => Some(fs::canonicalize(&page.read_root)?),
                ReadyRoot::Other(path) => Some(PathBuf::from(path)),
                ReadyRoot::Missing => None,
            };
            Ok(json!({
                "kind": "ready",
                "height": 100,
                "readRoot": read_root,
                "fontBytes": mona_sans_woff2().len(),
                "fontError": false,
            }))
        }

        // A stand-in for the Swift helper: runs `before_ready` with the first
        // line (the page) in `$first`, answers it with `ready`, then runs
        // `after_ready` with stdin and stdout attached.
        fn fake_helper_replying(
            page: &WebKitPage,
            ready: &Value,
            before_ready: &str,
            after_ready: &str,
        ) -> Result<SwiftProcess> {
            let mut command = Command::new("/bin/sh");
            command.arg("-c").arg(format!(
                "read first; {before_ready}; echo '{ready}'; {after_ready}"
            ));
            let mut helper = SwiftProcess::spawn(
                command,
                page,
                Path::new("/unused"),
                80,
                24,
                0,
                HELPER_REPLY_TIMEOUT,
            )?;
            helper.await_ready()?;
            // Starting the shell can take long on a busy machine; only a
            // helper that stalls after that should fail fast.
            helper.reply_timeout = Duration::from_secs(1);
            Ok(helper)
        }

        fn fake_helper_reporting(
            page: &WebKitPage,
            root: ReadyRoot,
            after_ready: &str,
        ) -> Result<SwiftProcess> {
            fake_helper_replying(page, &ready_json(page, root)?, ":", after_ready)
        }

        fn fake_helper(page: &WebKitPage, after_ready: &str) -> Result<SwiftProcess> {
            fake_helper_reporting(page, ReadyRoot::PageRoot, after_ready)
        }

        // Whether a process whose pid the fake helper recorded is gone. A
        // zombie still answers `kill -0`, so this also proves it was reaped.
        fn process_is_gone(pid_file: &Path) -> Result<bool> {
            let pid = fs::read_to_string(pid_file)?;
            Ok(!Command::new("kill")
                .args(["-0", pid.trim()])
                .stderr(Stdio::null())
                .status()?
                .success())
        }

        #[test]
        fn first_message_carries_the_bundled_font_as_base64() -> Result<()> {
            let dir = tempfile::tempdir()?;
            let log = dir.path().join("first.log");
            let page = test_page(dir.path());
            let _helper = fake_helper_replying(
                &page,
                &ready_json(&page, ReadyRoot::PageRoot)?,
                &format!("printf '%s\\n' \"$first\" > '{}'", log.display()),
                "sleep 5",
            )?;
            let first: Value = serde_json::from_str(fs::read_to_string(&log)?.trim())?;
            assert_eq!(first["html"], "<p>x</p>");
            let font = STANDARD.decode(first["font"].as_str().context("font is a string")?)?;
            assert_eq!(font, mona_sans_woff2());
            Ok(())
        }

        #[test]
        fn launch_accepts_ready_with_the_font_length_and_no_font_error_field() -> Result<()> {
            let dir = tempfile::tempdir()?;
            let page = test_page(dir.path());
            let mut ready = ready_json(&page, ReadyRoot::PageRoot)?;
            ready.as_object_mut().context("object")?.remove("fontError");
            fake_helper_replying(&page, &ready, ":", "sleep 5")?;
            Ok(())
        }

        #[test]
        fn launch_rejects_a_ready_that_did_not_load_the_font_and_reaps_the_helper() -> Result<()> {
            let dir = tempfile::tempdir()?;
            let page = test_page(dir.path());
            let good = ready_json(&page, ReadyRoot::PageRoot)?;
            let with = |key: &str, value: Option<Value>| {
                let mut ready = good.clone();
                if let Some(fields) = ready.as_object_mut() {
                    match value {
                        Some(value) => fields.insert(key.to_owned(), value),
                        None => fields.remove(key),
                    };
                }
                ready
            };
            let length = mona_sans_woff2().len();
            let cases = [
                ("fontBytes missing", with("fontBytes", None)),
                (
                    "fontBytes one short",
                    with("fontBytes", Some(json!(length - 1))),
                ),
                (
                    "fontBytes one over",
                    with("fontBytes", Some(json!(length + 1))),
                ),
                (
                    "fontBytes not a number",
                    with("fontBytes", Some(json!("x"))),
                ),
                ("fontError true", with("fontError", Some(json!(true)))),
                ("fontError null", with("fontError", Some(json!(null)))),
                ("fontError string", with("fontError", Some(json!("true")))),
                ("fontError number", with("fontError", Some(json!(0)))),
                ("fontError object", with("fontError", Some(json!({})))),
            ];
            for (name, ready) in cases {
                let pid_file = dir.path().join("pid");
                let Err(error) = fake_helper_replying(
                    &page,
                    &ready,
                    &format!("echo $$ > '{}'", pid_file.display()),
                    "sleep 5",
                ) else {
                    panic!("{name}: launch should fail");
                };
                assert!(
                    error.to_string().contains("bundled font"),
                    "{name}: {error}"
                );
                assert!(process_is_gone(&pid_file)?, "{name}: helper still running");
            }
            Ok(())
        }

        #[test]
        fn non_tiled_launch_fails_and_reaps_the_helper_on_a_rejected_ready() -> Result<()> {
            let dir = tempfile::tempdir()?;
            let page = test_page(dir.path());
            let pid_file = dir.path().join("pid");
            let mut ready = ready_json(&page, ReadyRoot::PageRoot)?;
            ready["fontBytes"] = json!(mona_sans_woff2().len() - 1);
            let mut command = Command::new("/bin/sh");
            command.arg("-c").arg(format!(
                "read first; echo $$ > '{}'; echo '{ready}'; sleep 5",
                pid_file.display()
            ));
            let helper = SwiftProcess::spawn(
                command,
                &page,
                Path::new("/unused"),
                80,
                24,
                0,
                HELPER_REPLY_TIMEOUT,
            )?;
            let Err(error) = accept_ready(helper) else {
                panic!("a rejected ready should fail the non-tiled launch");
            };
            assert!(error.to_string().contains("bundled font"), "{error}");
            assert!(process_is_gone(&pid_file)?, "helper still running");
            Ok(())
        }

        fn echo_reply(log: &Path, reply: &str) -> String {
            format!(
                "while read line; do echo \"$line\" >> '{}'; echo '{reply}'; done",
                log.display()
            )
        }

        struct ReloadRun {
            launches: usize,
            old_helper_gone_at_launch: Vec<bool>,
            reused: bool,
            logged: String,
        }

        // Reloads a fake helper, launching a second fake one when asked to.
        fn run_reload(
            old_page: &WebKitPage,
            new_page: &WebKitPage,
            ready_root: ReadyRoot,
            before_reload: &dyn Fn() -> Result<()>,
            script: &dyn Fn(&Path) -> String,
        ) -> Result<ReloadRun> {
            let dir = tempfile::tempdir()?;
            let log = dir.path().join("stdin.log");
            let helper = fake_helper_reporting(old_page, ready_root, &script(&log))?;
            let old_pid = helper.child.id().to_string();
            before_reload()?;
            let mut launches = 0;
            let mut old_helper_gone_at_launch = Vec::new();
            let result = reload_helper(helper, new_page, |page| {
                launches += 1;
                let alive = Command::new("kill")
                    .args(["-0", &old_pid])
                    .stderr(Stdio::null())
                    .status()?
                    .success();
                old_helper_gone_at_launch.push(!alive);
                fake_helper_reporting(page, ReadyRoot::Missing, "sleep 5")
            })?;
            Ok(ReloadRun {
                launches,
                old_helper_gone_at_launch,
                reused: result.child.id().to_string() == old_pid,
                logged: fs::read_to_string(&log).unwrap_or_default(),
            })
        }

        fn is_running_helper(pid: u32) -> bool {
            RUNNING_HELPERS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains(&pid)
        }

        #[test]
        fn a_helper_that_fails_to_take_the_page_is_reaped_and_unlisted() -> Result<()> {
            let root = tempfile::tempdir()?;
            let page = test_page(root.path());
            let pid_file = root.path().join("pid");
            // Closing stdin makes the page write fail with EPIPE: the page
            // carries the bundled font, far more than a pipe buffer holds.
            let mut command = Command::new("/bin/sh");
            command.arg("-c").arg(format!(
                "echo $$ > '{}'; exec 0<&-; exec sleep 30",
                pid_file.display()
            ));
            let result = SwiftProcess::spawn(
                command,
                &page,
                Path::new("/unused"),
                80,
                24,
                0,
                HELPER_REPLY_TIMEOUT,
            );
            assert!(result.is_err(), "the page write should fail");
            let pid: u32 = fs::read_to_string(&pid_file)?.trim().parse()?;
            assert!(!is_running_helper(pid), "failed helper still listed");
            assert!(process_is_gone(&pid_file)?, "failed helper not reaped");
            Ok(())
        }

        #[test]
        fn quit_during_a_reload_on_a_stalled_helper_ends_the_wait_at_once() -> Result<()> {
            let root = tempfile::tempdir()?;
            let page = test_page(root.path());
            // `exec` keeps the stalled helper a single process, like the
            // compiled helper, so killing it closes its pipes.
            let mut command = Command::new("/bin/sh");
            command.arg("-c").arg(format!(
                "read first; echo '{}'; exec sleep 30",
                ready_json(&page, ReadyRoot::PageRoot)?
            ));
            // The real bound, so only the quit can end the wait early.
            let mut helper = SwiftProcess::spawn(
                command,
                &page,
                Path::new("/unused"),
                80,
                24,
                0,
                HELPER_REPLY_TIMEOUT,
            )?;
            helper.await_ready()?;
            let pid = helper.child.id();
            assert!(is_running_helper(pid));

            // Kill only this helper: other tests run helpers of their own.
            // Like the real cancel, kill under the lock and only while it is
            // listed, so a kill never reaches a pid reused after the reap.
            let mut sent = false;
            let watcher = InputWatcher::start(
                move |timeout| {
                    thread::sleep(timeout);
                    Ok((!std::mem::replace(&mut sent, true))
                        .then(|| Event::Key(key(KeyCode::Char('q')))))
                },
                move || {
                    let running = RUNNING_HELPERS
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    if let Some(pid) = running
                        .contains(&pid)
                        .then(|| i32::try_from(pid).ok())
                        .flatten()
                        .and_then(rustix::process::Pid::from_raw)
                    {
                        let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
                    }
                },
            );
            let started = Instant::now();
            let mut launches = 0;
            let result = reload_helper(helper, &page, |_| {
                launches += 1;
                if watcher.quit_requested() {
                    bail!("quit during reload");
                }
                bail!("relaunched without a quit")
            });
            let elapsed = started.elapsed();
            let watched = watcher.finish()?;

            assert!(watched.quit);
            let Err(error) = result else {
                panic!("a killed helper cannot reload");
            };
            assert!(error.to_string().contains("quit during reload"), "{error}");
            assert_eq!(launches, 1);
            assert!(elapsed < Duration::from_secs(2), "waited {elapsed:?}");
            assert!(!is_running_helper(pid), "helper still listed");
            Ok(())
        }

        #[test]
        fn reload_keeps_the_helper_when_it_answers_reloaded() -> Result<()> {
            let root = tempfile::tempdir()?;
            let page = test_page(root.path());
            let run = run_reload(&page, &page, ReadyRoot::PageRoot, &|| Ok(()), &|log| {
                echo_reply(log, r#"{"kind":"reloaded","height":120}"#)
            })?;
            assert!(run.reused);
            assert_eq!(run.launches, 0);
            assert!(run.logged.contains(r#""type":"reload""#), "{}", run.logged);
            assert!(run.logged.contains("<p>x</p>"), "{}", run.logged);
            Ok(())
        }

        #[test]
        fn reload_relaunches_once_after_the_old_helper_is_reaped() -> Result<()> {
            let root = tempfile::tempdir()?;
            let page = test_page(root.path());
            let scripts = [
                ("error reply", Some(r#"{"kind":"error","message":"x"}"#)),
                ("unexpected reply", Some(r#"{"kind":"resized"}"#)),
                ("no reply", None),
                ("closed output", Some("")),
            ];
            for (name, script) in scripts {
                let run =
                    run_reload(
                        &page,
                        &page,
                        ReadyRoot::PageRoot,
                        &|| Ok(()),
                        &|log| match script {
                            Some("") => String::new(),
                            Some(reply) => echo_reply(log, reply),
                            None => "read line; exec sleep 5".to_owned(),
                        },
                    )?;
                assert!(!run.reused, "{name}");
                assert_eq!(run.launches, 1, "{name}");
                assert_eq!(run.old_helper_gone_at_launch, [true], "{name}");
            }
            Ok(())
        }

        #[test]
        fn consecutive_requests_reach_the_same_helper_and_get_their_own_replies() -> Result<()> {
            let root = tempfile::tempdir()?;
            let log = root.path().join("stdin.log");
            let mut helper = fake_helper(
                &test_page(root.path()),
                &format!(
                    "n=0; while read line; do n=$((n+1)); echo \"$line\" >> '{}'; \
                     echo \"{{\\\"kind\\\":\\\"reply\\\",\\\"n\\\":$n}}\"; done",
                    log.display()
                ),
            )?;
            let requests = [
                json!({"type": "reload", "html": "<p>y</p>"}),
                json!({"type": "outline"}),
                json!({"type": "resize", "width": 80}),
            ];
            for (index, request) in requests.iter().enumerate() {
                let reply = helper.request(request)?;
                assert_eq!(reply["n"], index + 1, "{request}");
            }
            let logged = fs::read_to_string(&log)?;
            let types: Vec<_> = logged
                .lines()
                .map(|line| serde_json::from_str::<Value>(line).map(|value| value["type"].clone()))
                .collect::<Result<_, _>>()?;
            assert_eq!(types, ["reload", "outline", "resize"]);
            Ok(())
        }

        #[test]
        fn reload_relaunches_when_the_helper_stops_reading_the_request() -> Result<()> {
            // The page is far larger than the pipe buffer, so the write itself
            // blocks while the old fake sleeps without reading stdin.
            let (done, finished) = mpsc::channel();
            thread::spawn(move || {
                let outcome = (|| -> Result<ReloadRun> {
                    let root = tempfile::tempdir()?;
                    let mut page = test_page(root.path());
                    page.html = "x".repeat(2 * 1024 * 1024);
                    run_reload(&page, &page, ReadyRoot::PageRoot, &|| Ok(()), &|_| {
                        "exec sleep 60".to_owned()
                    })
                })();
                let _ = done.send(outcome.map_err(|error| error.to_string()));
            });
            let run = finished
                .recv_timeout(Duration::from_secs(30))
                .context("reload_helper stayed blocked writing the request")?
                .map_err(|error| anyhow::anyhow!(error))?;
            assert!(!run.reused);
            assert_eq!(run.launches, 1);
            assert_eq!(run.old_helper_gone_at_launch, [true]);
            Ok(())
        }

        #[test]
        fn reload_relaunches_without_asking_when_the_read_root_differs() -> Result<()> {
            let (first, second) = (tempfile::tempdir()?, tempfile::tempdir()?);
            let run = run_reload(
                &test_page(first.path()),
                &test_page(second.path()),
                ReadyRoot::PageRoot,
                &|| Ok(()),
                &|log| echo_reply(log, r#"{"kind":"reloaded","height":120}"#),
            )?;
            assert_eq!(run.launches, 1);
            assert_eq!(run.old_helper_gone_at_launch, [true]);
            assert!(!run.logged.contains("reload"), "{}", run.logged);
            Ok(())
        }

        #[test]
        fn reload_trusts_the_root_the_helper_reports_not_the_page_root() -> Result<()> {
            let root = tempfile::tempdir()?;
            let page = test_page(root.path());
            // The helper resolved the root before a symlink was retargeted, so
            // it enforces a different directory than the page's root now is.
            for (name, reported) in [
                ("other root", ReadyRoot::Other("/somewhere/else")),
                ("no root", ReadyRoot::Missing),
            ] {
                let run = run_reload(&page, &page, reported, &|| Ok(()), &|log| {
                    echo_reply(log, r#"{"kind":"reloaded","height":120}"#)
                })?;
                assert!(!run.reused, "{name}");
                assert_eq!(run.launches, 1, "{name}");
                assert!(!run.logged.contains("reload"), "{name}: {}", run.logged);
            }
            Ok(())
        }

        // The old fake would answer `reload`, so only the reuse decision can
        // make it relaunch.
        fn assert_refused_and_relaunched(run: &ReloadRun) {
            assert!(!run.reused);
            assert_eq!(run.launches, 1);
            assert_eq!(run.old_helper_gone_at_launch, [true]);
            assert!(!run.logged.contains("reload"), "{}", run.logged);
        }

        #[test]
        fn reload_does_not_follow_a_symlink_retargeted_since_launch() -> Result<()> {
            let (first, second, links) = (
                tempfile::tempdir()?,
                tempfile::tempdir()?,
                tempfile::tempdir()?,
            );
            let link = links.path().join("root");
            std::os::unix::fs::symlink(first.path(), &link)?;
            let page = test_page(&link);
            let run = run_reload(
                &page,
                &page,
                ReadyRoot::PageRoot,
                &|| {
                    fs::remove_file(&link)?;
                    std::os::unix::fs::symlink(second.path(), &link)?;
                    Ok(())
                },
                &|log| echo_reply(log, r#"{"kind":"reloaded","height":120}"#),
            )?;
            assert_refused_and_relaunched(&run);
            Ok(())
        }

        #[test]
        fn reload_relaunches_when_the_read_root_was_deleted() -> Result<()> {
            let root = tempfile::tempdir()?;
            let page = test_page(root.path());
            let run = run_reload(
                &page,
                &page,
                ReadyRoot::PageRoot,
                &|| Ok(fs::remove_dir_all(root.path())?),
                &|log| echo_reply(log, r#"{"kind":"reloaded","height":120}"#),
            )?;
            assert_refused_and_relaunched(&run);
            Ok(())
        }

        #[test]
        fn reload_returns_the_launch_error_without_a_second_attempt() -> Result<()> {
            let (first, second) = (tempfile::tempdir()?, tempfile::tempdir()?);
            let helper = fake_helper(&test_page(first.path()), "sleep 5")?;
            let mut launches = 0;
            let Err(error) = reload_helper(helper, &test_page(second.path()), |_| {
                launches += 1;
                bail!("launch failed")
            }) else {
                panic!("a failing launch should fail the reload");
            };
            assert_eq!(launches, 1);
            assert!(error.to_string().contains("launch failed"), "{error}");
            Ok(())
        }

        #[test]
        fn resize_progress_preserves_top_middle_and_bottom() {
            assert_eq!(reading_fraction(0.0, 12000.0, 1000), 0.0);
            assert_eq!(reading_fraction(5500.0, 12000.0, 1000), 0.5);
            assert_eq!(reading_fraction(11000.0, 12000.0, 1000), 1.0);
            assert_eq!(resumed_position(0.5, 24000.0, 2000), 11000.0);
            assert_eq!(resumed_position(1.0, 24000.0, 2000), 22000.0);
            assert_eq!(resumed_position(1.0, 700.0, 1000), 0.0);
        }

        #[test]
        fn webkit_theme_preserves_standalone_default_and_rejects_bad_values() {
            assert_eq!(webkit_theme(None).ok(), Some(Theme::Light));
            assert_eq!(
                webkit_theme(Some(OsStr::new("light"))).ok(),
                Some(Theme::Light)
            );
            assert_eq!(
                webkit_theme(Some(OsStr::new("dark"))).ok(),
                Some(Theme::Dark)
            );
            assert!(webkit_theme(Some(OsStr::new("neon"))).is_err());
        }

        #[test]
        fn mermaid_mode_defaults_to_standalone_behavior_and_respects_cli() {
            assert_eq!(webkit_mermaid_mode(None).ok(), Some(MermaidMode::Disabled));
            assert_eq!(
                webkit_mermaid_mode(Some(OsStr::new("enabled"))).ok(),
                Some(MermaidMode::Enabled)
            );
            assert_eq!(
                webkit_mermaid_mode(Some(OsStr::new("disabled"))).ok(),
                Some(MermaidMode::Disabled)
            );
            assert!(webkit_mermaid_mode(Some(OsStr::new("invalid"))).is_err());
        }

        #[test]
        fn markdown_html_uses_requested_theme() -> Result<()> {
            let root = tempfile::tempdir()?;
            let md = root.path().join("test-theme.md");
            fs::write(&md, "# Theme preview")?;
            let (light, light_link) = html_input(&md, Theme::Light)?;
            assert_eq!(light_link, None);
            assert!(light.html.contains("data-color-mode=\"light\""));
            let (dark, dark_link) = html_input(&md, Theme::Dark)?;
            assert_eq!(dark_link, None);
            assert!(dark.html.contains("data-color-mode=\"dark\""));
            Ok(())
        }

        fn entries(dir: &Path) -> Result<Vec<PathBuf>> {
            let mut entries = fs::read_dir(dir)?
                .map(|entry| entry.map(|entry| entry.path()))
                .collect::<io::Result<Vec<_>>>()?;
            entries.sort();
            Ok(entries)
        }

        #[test]
        fn markdown_page_is_served_without_writing_beside_the_document() -> Result<()> {
            let root = tempfile::tempdir()?;
            let documents = root.path().canonicalize()?.join("docs");
            fs::create_dir_all(documents.join("images"))?;
            fs::write(documents.join("images/a.png"), b"test image")?;
            let markdown = documents.join("README.md");
            fs::write(&markdown, "# Docs\n\n![a](images/a.png)\n")?;
            let before = entries(&documents)?;

            let (page, _) = html_input(&markdown, Theme::Light)?;

            assert_eq!(entries(&documents)?, before);
            assert_eq!(page.path, markdown);
            assert_eq!(page.read_root, documents);
            assert!(page.html.contains(&format!(
                "<base href=\"{}://",
                hybrid_image_preview::PAGE_URL_SCHEME
            )));
            assert!(!page.html.contains("\"file://"));
            Ok(())
        }

        #[test]
        fn readonly_document_folder_is_read_in_place() -> Result<()> {
            use std::os::unix::fs::PermissionsExt;

            let root = tempfile::tempdir()?;
            let documents = root.path().canonicalize()?.join("read-only docs");
            fs::create_dir(&documents)?;
            let markdown = documents.join("README.md");
            fs::write(&markdown, "# Read-only docs\n")?;

            let original = fs::metadata(&documents)?.permissions();
            fs::set_permissions(&documents, fs::Permissions::from_mode(0o555))?;
            let rendered = html_input(&markdown, Theme::Light);
            fs::set_permissions(&documents, original)?;

            let (page, _) = rendered?;
            assert_eq!(page.read_root, documents);
            assert!(page.html.contains("Read-only docs"));
            Ok(())
        }

        #[test]
        fn image_outside_the_document_tree_is_staged_instead_of_granting_root() -> Result<()> {
            let root = tempfile::tempdir()?;
            let documents = root.path().canonicalize()?.join("docs");
            fs::create_dir(&documents)?;
            // Shares only "/" with the temporary document directory.
            let markdown = documents.join("README.md");
            fs::write(&markdown, "![a](/usr/share/doc/missing.png)\n")?;
            let before = entries(&documents)?;

            let (page, _) = html_input(&markdown, Theme::Light)?;

            assert_eq!(entries(&documents)?, before);
            assert_ne!(page.read_root, Path::new("/"));
            assert!(!documents.starts_with(&page.read_root));
            Ok(())
        }

        #[test]
        fn html_input_file_urls_are_served_from_the_page_scheme() -> Result<()> {
            let root = tempfile::tempdir()?;
            let dir = root.path().canonicalize()?;
            let page_path = dir.join("page.html");
            let file_base = format!("file://{}/", dir.display());
            fs::write(
                &page_path,
                format!(
                    "<base href=\"{file_base}\"><img src='{file_base}a.png'>\
                     <img alt=\"x\" srcset=\"data:image/png;base64,iVBO 1x, {file_base}b.png 2x\">\
                     <p>See file:///etc/hosts</p><pre>IMAGE='file:///tmp/icon.png'</pre>"
                ),
            )?;
            let (page, _) = html_input(&page_path, Theme::Light)?;
            let scheme = hybrid_image_preview::PAGE_URL_SCHEME;
            assert!(page.html.contains(&format!("<base href=\"{scheme}://")));
            assert!(page.html.contains(&format!("<img src='{scheme}://")));
            assert!(page.html.contains(&format!(
                "srcset=\"data:image/png;base64,iVBO 1x, {scheme}://{}/b.png 2x\"",
                dir.display()
            )));
            // Text that only mentions a file URL is left as written.
            assert!(page.html.contains("See file:///etc/hosts"));
            assert!(
                page.html
                    .contains("<pre>IMAGE='file:///tmp/icon.png'</pre>")
            );
            assert_eq!(page.read_root, dir);
            Ok(())
        }

        #[test]
        fn staged_images_are_registered_for_signal_cleanup_until_dropped() -> Result<()> {
            let dir = tempfile::tempdir()?;
            let path = dir.path().to_path_buf();
            let lease = StagedImages::new(dir);
            let registered = |path: &Path| {
                LEASED_PATHS
                    .lock()
                    .is_ok_and(|paths| paths.iter().any(|leased| leased == path))
            };
            assert!(registered(&path));
            drop(lease);
            assert!(!registered(&path));
            assert!(!path.exists());
            Ok(())
        }

        #[test]
        fn isolated_html_copies_only_media_and_preserves_link_origin() -> Result<()> {
            let source = tempfile::tempdir()?;
            let docs = source.path().join("docs");
            let assets = source.path().join("assets");
            fs::create_dir(&docs)?;
            fs::create_dir(&assets)?;
            fs::write(assets.join("picture with spaces.png"), b"test image")?;
            let input = r#"<base href="file:///original/docs/">
                <img src="../assets/picture%20with%20spaces.png">
                <picture><source srcset="../assets/picture%20with%20spaces.png 1x"></picture>
                <a href="../other.md">Link</a>"#;
            let (staged, stage) = stage_isolated_html(input, &docs)?;
            let expected = page_url(&stage.path().join("assets/image-0.png"));
            assert_eq!(staged.matches(&expected).count(), 2);
            assert!(staged.contains("href=\"../other.md\""));
            assert!(stage.path().join("assets/image-0.png").is_file());
            assert!(!stage.path().join("assets/image-1.png").exists());
            Ok(())
        }

        #[test]
        fn markdown_link_metadata_matches_production_and_tracks_reload() -> Result<()> {
            let dir = tempfile::tempdir()?;
            let md = dir.path().join("links.md");
            fs::write(
                &md,
                "# Links\n\n[first](https://example.com/first) [second](https://example.org/)\n",
            )?;
            let (_initial_page, first_link) = html_input(&md, Theme::Light)?;
            assert_eq!(first_link.as_deref(), Some("https://example.com/first"));

            fs::write(&md, "# Updated\n\n[new](https://example.com/new)\n")?;
            let (_updated_page, updated_link) = html_input(&md, Theme::Dark)?;
            assert_eq!(updated_link.as_deref(), Some("https://example.com/new"));
            Ok(())
        }

        #[test]
        fn link_action_only_fires_on_press_not_key_repeat_or_release() {
            let mut position = 0.0;
            let mut direction = ScrollDirection::Forward;
            let mut pending_g = false;
            let pressed = key(KeyCode::Char('o'));
            assert_eq!(
                apply_key(
                    pressed,
                    &mut position,
                    &mut direction,
                    &mut pending_g,
                    2000.0,
                    1000
                ),
                InputAction::OpenLink
            );
            let mut repeated = pressed;
            repeated.kind = KeyEventKind::Repeat;
            assert_eq!(
                apply_key(
                    repeated,
                    &mut position,
                    &mut direction,
                    &mut pending_g,
                    2000.0,
                    1000
                ),
                InputAction::Continue
            );
            let mut released = pressed;
            released.kind = KeyEventKind::Release;
            assert_eq!(
                apply_key(
                    released,
                    &mut position,
                    &mut direction,
                    &mut pending_g,
                    2000.0,
                    1000
                ),
                InputAction::Continue
            );
            assert_eq!(position, 0.0);
        }

        fn mouse(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
            MouseEvent {
                kind,
                column,
                row,
                modifiers: KeyModifiers::NONE,
            }
        }

        #[test]
        fn a_click_is_a_left_press_and_release_on_one_cell() {
            use MouseButton::{Left, Right};
            use MouseEventKind::{Down, Up};
            let mut pressed = None;
            for (events, expected) in [
                (
                    vec![mouse(Down(Left), 3, 4), mouse(Up(Left), 3, 4)],
                    Some(MouseAction::Click(3, 4)),
                ),
                (vec![mouse(Down(Left), 3, 4), mouse(Up(Left), 9, 4)], None),
                (vec![mouse(Down(Right), 3, 4), mouse(Up(Left), 3, 4)], None),
                (vec![mouse(Up(Left), 3, 4)], None),
            ] {
                let mut last = None;
                for event in &events {
                    last = mouse_action(*event, &mut pressed);
                }
                assert_eq!(last, expected, "{events:?}");
            }
        }

        #[test]
        fn a_wheel_event_scrolls_as_far_as_an_arrow_key() {
            let mut arrow = 100.0;
            let mut wheel = 100.0;
            let mut direction = ScrollDirection::Forward;
            for (code, kind) in [
                (KeyCode::Down, MouseEventKind::ScrollDown),
                (KeyCode::Up, MouseEventKind::ScrollUp),
            ] {
                apply_key(
                    key(code),
                    &mut arrow,
                    &mut direction,
                    &mut false,
                    2000.0,
                    1000,
                );
                let Some(MouseAction::Scroll(delta)) = mouse_action(mouse(kind, 0, 0), &mut None)
                else {
                    panic!("{kind:?} does not scroll");
                };
                scroll_to(wheel + delta, &mut wheel, &mut direction, 2000.0, 1000);
                assert_eq!(wheel, arrow);
            }
            scroll_to(1e9, &mut wheel, &mut direction, 2000.0, 1000);
            assert_eq!(wheel, 1000.0);
        }

        #[test]
        fn a_cell_maps_to_the_page_position_under_its_middle() {
            let point = |cell| page_point(cell, (100, 50), (800, 1000), 300.0);
            assert_eq!(point((0, 0)), Some((4.0, 310.0)));
            assert_eq!(point((99, 49)), Some((796.0, 1290.0)));
            // The status row and anything outside the page.
            assert_eq!(point((0, 50)), None);
            assert_eq!(point((100, 0)), None);
        }

        // `browser` tests cover web links; these must never reach the opener.
        #[test]
        fn a_link_that_is_not_a_web_link_is_only_shown() {
            for (href, shown) in [
                ("./run.command", "link to a file: ./run.command"),
                ("#gone", "no section named #gone"),
                ("", "not opened, link without a usable address"),
                (
                    "file:///Applications/A.app",
                    "not opened, unsupported link: file:///Applications/A.app",
                ),
            ] {
                assert_eq!(open_link(href), shown);
            }
        }

        #[test]
        fn a_file_that_is_not_markdown_is_shown_as_code() -> Result<()> {
            let dir = tempfile::tempdir()?;
            let toml = dir.path().join("mise.toml");
            fs::write(&toml, "[tools]\n# See [docs](https://example.com)\n")?;
            let (page, first_link) = html_input(&toml, Theme::Light)?;
            assert!(page.html.contains(r#"<code class="language-toml"#));
            assert!(!page.html.contains("<h1"));
            assert_eq!(first_link, None);

            // Neither a fence inside nor a diagram extension changes that.
            for name in ["notes.txt", "flow.mermaid", "a.math"] {
                let file = dir.path().join(name);
                fs::write(&file, "```\ngraph TD\n````\n# <b>x</b>\n")?;
                let (page, _) = html_input(&file, Theme::Light)?;
                assert_eq!(page.html.matches("<pre").count(), 1, "{name}");
                assert!(
                    page.html.contains("```\ngraph TD\n````\n# &lt;b&gt;x"),
                    "{name}"
                );
            }
            Ok(())
        }

        #[test]
        fn watch_debounces_rapid_writes_and_triggers_once_after_settle() -> Result<()> {
            let dir = tempfile::tempdir()?;
            let source = dir.path().join("document.md");
            fs::write(&source, "old")?;
            let mut state = WatchState::new(&source)?;
            let start = Instant::now();
            let first = WatchRevision {
                modified: Some(SystemTime::UNIX_EPOCH),
                len: 7,
            };
            let second = WatchRevision {
                modified: Some(SystemTime::UNIX_EPOCH),
                len: 8,
            };
            assert!(!state.observe(first, start));
            assert!(!state.observe(first, start + WATCH_SETTLE_DELAY / 2));
            assert!(!state.observe(second, start + WATCH_SETTLE_DELAY));
            assert!(!state.observe(
                second,
                start + WATCH_SETTLE_DELAY * 2 - Duration::from_millis(1)
            ));
            assert!(state.observe(second, start + WATCH_SETTLE_DELAY * 2));
            // Detection is not acceptance: acknowledge only after a
            // successful HTML rebuild, not before.
            assert_ne!(state.applied, second);
            assert!(!state.observe(second, start + WATCH_SETTLE_DELAY * 3));
            assert!(state.observe(second, start + WATCH_SETTLE_DELAY * 4));
            state.acknowledge_loaded(second);
            assert_eq!(state.applied, second);
            assert!(!state.observe(second, start + WATCH_SETTLE_DELAY * 5));
            Ok(())
        }

        #[test]
        fn failed_watch_rebuild_keeps_revision_pending_until_success() -> Result<()> {
            let dir = tempfile::tempdir()?;
            let source = dir.path().join("watched.md");
            fs::write(&source, "old")?;
            let mut state = WatchState::new(&source)?;
            let old = state.applied;
            let changed = WatchRevision {
                modified: Some(SystemTime::UNIX_EPOCH),
                len: old.len + 10,
            };
            let start = Instant::now();
            assert!(!state.observe(changed, start));
            assert!(state.observe(changed, start + WATCH_SETTLE_DELAY));
            // Simulated HTML read/render failure: no acknowledge_loaded.
            assert_eq!(state.applied, old);
            assert!(!state.observe(changed, start + WATCH_SETTLE_DELAY * 2));
            assert!(state.observe(changed, start + WATCH_SETTLE_DELAY * 3));
            // The next successful rebuild consumes the revision only once.
            state.acknowledge_loaded(changed);
            assert!(!state.observe(changed, start + WATCH_SETTLE_DELAY * 4));
            assert_eq!(state.applied, changed);
            Ok(())
        }

        #[test]
        fn watch_file_deletion_does_not_trigger_reload() -> Result<()> {
            let dir = tempfile::tempdir()?;
            let source = dir.path().join("watched.md");
            fs::write(&source, "hello")?;
            let mut state = WatchState::new(&source)?;
            fs::remove_file(&source)?;
            assert!(!state.should_reload(Instant::now() + WATCH_POLL_INTERVAL));
            Ok(())
        }

        #[test]
        fn idle_prefetch_does_not_evict_higher_priority_cached_tiles() {
            let position = 5000.0;
            let h = 1000;
            let total = 50_000.0;
            let mut cached = vec![
                cached_at(4500.0),
                cached_at(5000.0),
                cached_at(6000.0),
                cached_at(7000.0),
            ];
            for (index, tile) in cached.iter_mut().enumerate() {
                tile.image_id = FIRST_IMAGE_ID + index as u32;
            }
            // The initial off-grid tile covers the viewport and is pinned.
            // A naive admission loop repeatedly swaps 6000/7000 for 4000.
            let next = next_tile_origin(&cached, position, h, total, ScrollDirection::Forward);
            assert_eq!(next, Some(4000.0));
            assert!(!should_admit_tile(
                &cached,
                position,
                h,
                total,
                ScrollDirection::Forward,
                4000.0,
                Some(FIRST_IMAGE_ID),
            ));
            // Moving forward must still allow required tiles to replace
            // lower-priority cache entries.
            assert!(should_admit_tile(
                &cached,
                8000.0,
                h,
                total,
                ScrollDirection::Forward,
                8000.0,
                Some(FIRST_IMAGE_ID),
            ));
        }

        #[test]
        fn rgb_tiles_declare_kitty_raw_format_and_size_in_first_chunk_only() -> Result<()> {
            let mut out = Vec::new();
            upload_rgb(&mut out, 7, &vec![0; CHUNK_SIZE], 1414, 3136)?;
            let text = String::from_utf8(out)?;
            assert!(text.starts_with("\x1b_Ga=t,t=d,f=24,o=z,s=1414,v=3136,i=7,q=2,m=1;"));
            assert_eq!(text.matches("f=24").count(), 1);
            assert!(text.contains("\x1b_Gm=0;"));
            Ok(())
        }

        #[test]
        fn snapshot_dimensions_require_positive_width_and_height() -> Result<()> {
            let reply = json!({"imageWidth": 1414, "imageHeight": 3136});
            assert_eq!(snapshot_dimensions(&reply)?, (1414, 3136));
            assert!(snapshot_dimensions(&json!({"imageWidth": 1414})).is_err());
            assert!(snapshot_dimensions(&json!({"imageWidth": 0, "imageHeight": 1})).is_err());
            Ok(())
        }

        #[test]
        fn tile_scale_comes_from_the_captured_height_when_the_reply_has_it() -> Result<()> {
            let reply = json!({"captureHeight": 1696, "imageWidth": 703, "imageHeight": 784});
            assert_eq!(snapshot_scale(&reply, 784, 703, 1520)?, 784.0 / 1696.0);
            Ok(())
        }

        #[test]
        fn snapshot_cache_built_from_a_resampled_reply_reaches_the_document_end() -> Result<()> {
            let reply = json!({
                "captureHeight": 1696, "imageWidth": 703, "imageHeight": 784,
                "height": 2382,
            });
            let cache = snapshot_cache(&reply, FIRST_IMAGE_ID, 686.0, 0, 1520)?;
            assert!(select_tile(std::slice::from_ref(&cache), 1534.0, 848).is_some());
            Ok(())
        }

        #[test]
        fn tile_scale_falls_back_to_the_width_rule_without_a_usable_captured_height() -> Result<()>
        {
            for reply in [
                json!({"imageWidth": 703, "imageHeight": 784}),
                json!({"captureHeight": 0, "imageWidth": 703, "imageHeight": 784}),
                json!({"captureHeight": -1696, "imageWidth": 703, "imageHeight": 784}),
            ] {
                assert_eq!(snapshot_scale(&reply, 784, 703, 1520)?, 703.0 / 1520.0);
            }
            Ok(())
        }

        #[test]
        fn tile_scale_rejects_a_zero_width_fallback() {
            let reply = json!({"imageWidth": 703, "imageHeight": 784});
            assert!(snapshot_scale(&reply, 784, 703, 0).is_err());
            assert!(snapshot_scale(&reply, 784, 0, 1520).is_err());
        }

        #[test]
        fn motion_is_fast_only_when_moving_faster_than_reading() {
            let start = Instant::now();
            let at = |ms: u64| start + Duration::from_millis(ms);
            let mut held_j = MotionWindow::default();
            for step in 0..20 {
                held_j.record(at(step * 30), step as f64 * 16.0);
            }
            assert!(
                !held_j.is_fast(at(600), 900),
                "line-by-line scrolling stays readable"
            );

            let mut paging = MotionWindow::default();
            paging.record(at(0), 0.0);
            assert!(
                !paging.is_fast(at(0), 900),
                "a single page jump is not a fast scroll"
            );
            paging.record(at(50), 765.0);
            assert!(paging.is_fast(at(50), 900));
            assert!(
                !paging.is_fast(at(400), 900),
                "stopping ends the fast motion"
            );
        }

        #[test]
        fn tile_timing_marks_include_skipped_snapshots_and_uploaded_tiles() {
            let mut stats = TileTimingStats::default();
            stats.observe_snapshot(420.0);
            let mut cache = cached_at(0.0);
            cache.last_snapshot_ms = 210.0;
            cache.last_capture_ms = 100.0;
            cache.last_encode_ms = 90.0;
            cache.last_write_ms = 20.0;
            cache.last_upload_ms = 95.0;
            stats.observe_uploaded(&cache);
            assert_eq!(stats.max_snapshot_ms, 420.0);
            assert_eq!(stats.max_upload_ms, 95.0);
            cache.last_snapshot_ms = 510.0;
            cache.last_upload_ms = 40.0;
            stats.observe_uploaded(&cache);
            assert_eq!(stats.max_snapshot_ms, 510.0);
            assert_eq!(stats.max_upload_ms, 95.0);
            stats.observe_stages(200.0, 180.0, 10.0);
            assert_eq!(stats.max_capture_ms, 200.0);
            assert_eq!(stats.max_encode_ms, 180.0);
            assert_eq!(stats.max_write_ms, 20.0);
        }

        #[test]
        fn obsolete_snapshots_skip_only_after_large_position_changes() {
            // Existing lookahead is useful even if its tile does not yet
            // cover the viewport at the moment it was requested.
            assert!(!snapshot_is_obsolete(0.0, 0.0, 1000.0, 1000));
            assert!(!snapshot_is_obsolete(0.0, 1000.0, 1000.0, 1000));
            assert!(!snapshot_is_obsolete(0.0, 2000.0, 1000.0, 1000));
            // A long forward or backward gesture makes an in-flight capture
            // irrelevant before its potentially costly image upload.
            assert!(snapshot_is_obsolete(0.0, 5000.0, 1000.0, 1000));
            assert!(snapshot_is_obsolete(3000.0, 0.0, 3000.0, 1000));
            // Moving rapidly within an overlapping snapshot stays valid.
            assert!(!snapshot_is_obsolete(0.0, 1750.0, 1000.0, 1000));
        }

        #[test]
        fn hybrid_preview_does_not_flicker_at_cache_boundaries() {
            assert_eq!(
                hybrid_display_mode(
                    true,
                    true,
                    Duration::from_millis(300),
                    Duration::from_millis(80),
                ),
                HybridDisplayMode::Preview
            );
            assert_eq!(
                hybrid_display_mode(true, true, Duration::from_millis(300), HYBRID_SETTLE_AFTER,),
                HybridDisplayMode::Image
            );
            assert_eq!(
                hybrid_display_mode(false, false, Duration::from_millis(50), Duration::ZERO,),
                HybridDisplayMode::Hold
            );
            assert_eq!(
                hybrid_display_mode(false, false, HYBRID_PREVIEW_AFTER, Duration::ZERO,),
                HybridDisplayMode::Preview
            );
        }

        #[test]
        fn idle_cache_miss_prioritizes_exact_position() {
            let cached = vec![cached_at(0.0), cached_at(1000.0)];
            assert_eq!(
                recovery_tile_origin(&cached, 5100.0, 1000, 10_000.0),
                Some(4600.0),
            );
            let mut centered = cached_at(4600.0);
            centered.image_id = SECOND_IMAGE_ID;
            let mut extended = cached;
            extended.push(centered);
            assert_eq!(
                recovery_tile_origin(&extended, 5100.0, 1000, 10_000.0),
                None,
            );
            assert_eq!(
                recovery_tile_origin(&[cached_at(0.0)], 9000.0, 1000, 10_000.0),
                Some(8000.0),
            );
        }

        #[test]
        fn hybrid_image_scene_parses_styles() {
            let response = json!({
                "kind": "outline",
                "background": "#0d1117",
                "items": [{"y": 20, "x": 12, "width": 400, "height": 48,
                    "fontSize": 28, "lineHeight": 32, "weight": 700,
                    "color": "#f0f6fc", "tag": "h1", "text": "Test"}]
            });
            let scene = parse_preview_scene(&response)
                .unwrap_or_else(|error| panic!("parse scene: {error}"));
            assert_eq!(scene.background, "#0d1117");
            assert_eq!(scene.items.len(), 1);
            assert_eq!(scene.items[0].font_size, 28.0);
            assert_eq!(scene.items[0].text, "Test");
        }

        #[test]
        fn hybrid_preview_matches_dom_positions() {
            let items = vec![
                OutlineItem {
                    y: 100.0,
                    text: "before".into(),
                },
                OutlineItem {
                    y: 1000.0,
                    text: "# Section".into(),
                },
                OutlineItem {
                    y: 1040.0,
                    text: "paragraph".into(),
                },
                OutlineItem {
                    y: 1180.0,
                    text: "end".into(),
                },
            ];
            assert_eq!(
                preview_lines(&items, 1000.0, 200, 10),
                vec![
                    (0, "# Section".into()),
                    (2, "paragraph".into()),
                    (9, "end".into()),
                ],
            );
            assert!(preview_lines(&items, 1400.0, 200, 10).is_empty());
        }

        #[test]
        fn hybrid_outline_rejects_invalid_entries_and_sorts() {
            let payload = json!({
                "kind": "outline",
                "items": [
                    {"y": 500, "text": "later"},
                    {"y": -1, "text": "invalid"},
                    {"y": 100, "text": "earlier"},
                    {"y": 140, "text": ""}
                ]
            });
            let outline =
                parse_outline(&payload).unwrap_or_else(|error| panic!("outline parse: {error}"));
            assert_eq!(outline.len(), 2);
            assert_eq!(outline[0].text, "earlier");
            assert_eq!(outline[1].text, "later");
        }

        #[test]
        fn tile_placement_hide_keeps_image_data_cached() {
            let mut encoded = Vec::new();
            hide_image_placement(&mut encoded, FIRST_IMAGE_ID)
                .unwrap_or_else(|error| panic!("placement hide failed: {error}"));
            assert_eq!(
                encoded,
                format!("\x1b_Ga=d,d=i,i={FIRST_IMAGE_ID},p=1,q=2;\x1b\\").into_bytes()
            );
        }

        #[test]
        fn tiled_prefetch_stays_bounded_and_prioritizes_direction() {
            let first = cached_at(0.0);
            assert_eq!(
                next_tile_origin(
                    std::slice::from_ref(&first),
                    0.0,
                    1000,
                    10_000.0,
                    ScrollDirection::Forward
                ),
                Some(1000.0)
            );
            let next = cached_at(1000.0);
            assert_eq!(
                next_tile_origin(
                    &[first.clone(), next.clone()],
                    0.0,
                    1000,
                    10_000.0,
                    ScrollDirection::Forward
                ),
                Some(2000.0)
            );
            assert_eq!(
                next_tile_origin(&[next], 1000.0, 1000, 10_000.0, ScrollDirection::Backward),
                Some(0.0)
            );
        }

        #[test]
        fn tile_eviction_preserves_visible_and_displayed_images() {
            let mut cached = vec![
                cached_at(0.0),
                cached_at(1000.0),
                cached_at(2000.0),
                cached_at(3000.0),
            ];
            for (index, tile) in cached.iter_mut().enumerate() {
                tile.image_id = FIRST_IMAGE_ID + index as u32;
            }
            let removed = evict_tile(&mut cached, 1500.0, 1000, Some(FIRST_IMAGE_ID))
                .unwrap_or_else(|| panic!("should find an unused tile"));
            assert_eq!(removed.source_y, 3000.0);
            assert_eq!(cached.len(), 3);
            assert!(cached.iter().any(|tile| tile.source_y == 0.0));
            assert!(cached.iter().any(|tile| tile.source_y == 1000.0));
        }

        #[test]
        fn tile_selection_respects_image_coverage() {
            let cached = vec![cached_at(0.0), cached_at(1000.0)];
            assert_eq!(
                select_tile(&cached, 1200.0, 1000).map(|tile| tile.source_y),
                Some(1000.0)
            );
            assert!(select_tile(&cached, 2500.0, 1000).is_none());
            assert_eq!(
                next_tile_origin(
                    &[cached_at(0.0)],
                    0.0,
                    1000,
                    2000.0,
                    ScrollDirection::Forward
                ),
                None
            );
        }

        #[test]
        fn tile_cache_remains_bounded_during_long_bidirectional_scrolls() {
            use std::collections::BTreeSet;

            let viewport = 1000;
            let document_height = 50_000.0;
            let mut first = cached_at(0.0);
            first.document_height = document_height;
            let mut cached = vec![first];
            let mut last_displayed_id = Some(FIRST_IMAGE_ID);

            // Sweep the full document, reverse direction, and repeat. Model
            // instant snapshot completion to stress admission and eviction
            // independently of WebKit/terminal timing.
            for _ in 0..3 {
                for (position, direction) in (0..=196)
                    .map(|step| (f64::from(step * 250), ScrollDirection::Forward))
                    .chain(
                        (0..=196)
                            .rev()
                            .map(|step| (f64::from(step * 250), ScrollDirection::Backward)),
                    )
                {
                    if let Some(tile) = select_tile(&cached, position, viewport) {
                        last_displayed_id = Some(tile.image_id);
                    }

                    if let Some(origin) =
                        next_tile_origin(&cached, position, viewport, document_height, direction)
                    {
                        if cached.len() == MAX_TILE_CACHE
                            && let Some(evicted) =
                                evict_tile(&mut cached, position, viewport, last_displayed_id)
                        {
                            assert_ne!(Some(evicted.image_id), last_displayed_id);
                            assert!(!evicted.covers(position, viewport));
                        }

                        if cached.len() < MAX_TILE_CACHE {
                            let image_id = tile_image_id(&cached)
                                .unwrap_or_else(|| panic!("no free tile image id"));
                            let mut tile = cached_at(origin);
                            tile.image_id = image_id;
                            tile.document_height = document_height;
                            cached.push(tile);
                        }
                    }

                    assert!(cached.len() <= MAX_TILE_CACHE);
                    assert!(cached.iter().all(|tile| {
                        (FIRST_IMAGE_ID..=LAST_TILE_IMAGE_ID).contains(&tile.image_id)
                    }));
                    let ids: BTreeSet<_> = cached.iter().map(|tile| tile.image_id).collect();
                    assert_eq!(ids.len(), cached.len(), "image ids must not collide");
                    let origins: BTreeSet<_> =
                        cached.iter().map(|tile| tile.source_y.to_bits()).collect();
                    assert_eq!(origins.len(), cached.len(), "duplicate tile snapshots");
                }
            }
        }

        #[test]
        fn tile_eviction_skips_all_current_and_displayed_images() {
            let mut cached = vec![cached_at(0.0), cached_at(0.0)];
            cached[1].image_id = SECOND_IMAGE_ID;
            assert!(evict_tile(&mut cached, 500.0, 1000, Some(FIRST_IMAGE_ID)).is_none());
            assert_eq!(cached.len(), 2);
        }

        #[test]
        fn final_document_tile_does_not_queue_duplicate_snapshots() {
            let viewport = 1000;
            let mut last = cached_at(8000.0);
            last.document_height = 10_000.0;
            assert_eq!(
                next_tile_origin(
                    &[last.clone()],
                    9000.0,
                    viewport,
                    last.document_height,
                    ScrollDirection::Forward,
                ),
                None
            );
            assert_eq!(
                select_tile(&[last], 9000.0, viewport).map(|tile| tile.source_y),
                Some(8000.0)
            );
        }

        #[test]
        fn cache_wait_counts_only_distinct_misses_and_records_duration() {
            let mut stats = CacheWaitStats::default();
            let start = Instant::now();
            stats.observe(true, start);
            stats.observe(false, start + Duration::from_millis(10));
            stats.observe(false, start + Duration::from_millis(80));
            assert_eq!(stats.episodes, 1);
            assert_eq!(
                stats.elapsed(start + Duration::from_millis(90)),
                Duration::from_millis(80)
            );
            stats.observe(true, start + Duration::from_millis(110));
            assert_eq!(stats.longest, Duration::from_millis(100));

            stats.observe(false, start + Duration::from_millis(130));
            assert_eq!(stats.episodes, 2);
            assert_eq!(
                stats.worst(start + Duration::from_millis(250)),
                Duration::from_millis(120)
            );
        }

        #[test]
        fn batches_arrow_scroll_without_losing_distance() {
            let mut position = 0.0;
            let mut direction = ScrollDirection::Forward;
            let mut pending_g = false;
            for code in [KeyCode::Down, KeyCode::Down, KeyCode::Down] {
                assert_eq!(
                    apply_key(
                        key(code),
                        &mut position,
                        &mut direction,
                        &mut pending_g,
                        10_000.0,
                        1000
                    ),
                    InputAction::Continue
                );
            }
            assert_eq!(position, 48.0);
            assert_eq!(direction, ScrollDirection::Forward);
        }

        #[test]
        fn limits_displacement_per_input_batch() {
            let mut position = 0.0;
            let mut direction = ScrollDirection::Forward;
            let mut pending_g = false;
            for _ in 0..MAX_INPUT_BATCH {
                assert_eq!(
                    apply_key(
                        key(KeyCode::Down),
                        &mut position,
                        &mut direction,
                        &mut pending_g,
                        10_000.0,
                        1000
                    ),
                    InputAction::Continue
                );
            }
            assert_eq!(position, 64.0);
        }

        #[test]
        fn preserves_clamping_and_direction_during_reversal() {
            let mut position = 0.0;
            let mut direction = ScrollDirection::Forward;
            let mut pending_g = false;
            for code in [KeyCode::Up, KeyCode::Down, KeyCode::Up] {
                let _ = apply_key(
                    key(code),
                    &mut position,
                    &mut direction,
                    &mut pending_g,
                    10_000.0,
                    1000,
                );
            }
            assert_eq!(position, 0.0);
            assert_eq!(direction, ScrollDirection::Backward);

            let _ = apply_key(
                key(KeyCode::PageDown),
                &mut position,
                &mut direction,
                &mut pending_g,
                1100.0,
                1000,
            );
            assert_eq!(position, 100.0);
            assert_eq!(direction, ScrollDirection::Forward);
        }

        #[test]
        fn keys_follow_vim_defaults() {
            let press = |code: KeyCode, modifiers: KeyModifiers| KeyEvent::new(code, modifiers);
            let run = |keys: &[KeyEvent], start: f64| {
                let mut position = start;
                let mut direction = ScrollDirection::Forward;
                let mut pending_g = false;
                for key in keys {
                    let _ = apply_key(
                        *key,
                        &mut position,
                        &mut direction,
                        &mut pending_g,
                        10_000.0,
                        1000,
                    );
                }
                position
            };
            let ctrl = |c: char| press(KeyCode::Char(c), KeyModifiers::CONTROL);
            let plain = |c: char| key(KeyCode::Char(c));

            assert_eq!(run(&[ctrl('f')], 1000.0), 1850.0, "Ctrl-f pages down");
            assert_eq!(run(&[ctrl('b')], 1000.0), 150.0, "Ctrl-b pages up");
            assert_eq!(
                run(&[ctrl('d')], 1000.0),
                1500.0,
                "Ctrl-d scrolls half a page"
            );
            assert_eq!(
                run(&[ctrl('u')], 1000.0),
                500.0,
                "Ctrl-u scrolls half a page"
            );
            assert_eq!(
                run(&[plain('f'), plain('d')], 1000.0),
                1000.0,
                "without Ctrl nothing moves"
            );
            assert_eq!(
                run(&[plain('J'), plain('K')], 1000.0),
                1000.0,
                "J and K no longer scroll"
            );

            assert_eq!(run(&[plain('g')], 1000.0), 1000.0, "a single g only waits");
            assert_eq!(
                run(&[plain('g'), plain('g')], 1000.0),
                0.0,
                "gg goes to the top"
            );
            assert_eq!(
                run(&[plain('g'), plain('j'), plain('g')], 1000.0),
                1016.0,
                "another key cancels the pending g"
            );
            assert_eq!(
                run(&[plain('g'), plain('G')], 1000.0),
                9000.0,
                "g then G goes to the bottom"
            );
            assert_eq!(
                run(&[plain('g'), ctrl('f')], 1000.0),
                1850.0,
                "g then Ctrl-f pages"
            );
        }

        #[test]
        fn g_and_capital_g_jump_to_document_edges_without_changing_scroll_contract() {
            let mut position = 320.0;
            let mut direction = ScrollDirection::Forward;
            let mut pending_g = false;
            assert_eq!(
                apply_key(
                    key(KeyCode::Char('G')),
                    &mut position,
                    &mut direction,
                    &mut pending_g,
                    10_000.0,
                    1000
                ),
                InputAction::Continue
            );
            assert_eq!(position, 9000.0);
            assert_eq!(direction, ScrollDirection::Forward);

            for _ in 0..2 {
                assert_eq!(
                    apply_key(
                        key(KeyCode::Char('g')),
                        &mut position,
                        &mut direction,
                        &mut pending_g,
                        10_000.0,
                        1000
                    ),
                    InputAction::Continue
                );
            }
            assert_eq!(position, 0.0);
            assert_eq!(direction, ScrollDirection::Backward);

            // A jump followed by a normal scroll in the same input batch
            // must retain navigation order and existing 16 px step size.
            let _ = apply_key(
                key(KeyCode::Char('G')),
                &mut position,
                &mut direction,
                &mut pending_g,
                10_000.0,
                1000,
            );
            let _ = apply_key(
                key(KeyCode::Char('k')),
                &mut position,
                &mut direction,
                &mut pending_g,
                10_000.0,
                1000,
            );
            assert_eq!(position, 8984.0);
            assert_eq!(direction, ScrollDirection::Backward);
        }

        #[test]
        fn g_and_capital_g_ignore_repeat_and_clamp_short_documents() {
            let mut position = 0.0;
            let mut direction = ScrollDirection::Forward;
            let mut pending_g = false;
            let mut repeat = key(KeyCode::Char('G'));
            repeat.kind = KeyEventKind::Repeat;
            assert_eq!(
                apply_key(
                    repeat,
                    &mut position,
                    &mut direction,
                    &mut pending_g,
                    10_000.0,
                    1000
                ),
                InputAction::Continue
            );
            assert_eq!(position, 0.0);

            let mut released = key(KeyCode::Char('g'));
            released.kind = KeyEventKind::Release;
            assert_eq!(
                apply_key(
                    released,
                    &mut position,
                    &mut direction,
                    &mut pending_g,
                    10_000.0,
                    1000
                ),
                InputAction::Continue
            );
            assert_eq!(position, 0.0);
            assert_eq!(
                apply_key(
                    key(KeyCode::Char('G')),
                    &mut position,
                    &mut direction,
                    &mut pending_g,
                    400.0,
                    1000
                ),
                InputAction::Continue
            );
            assert_eq!(position, 0.0);
        }

        #[test]
        fn manual_reload_requires_a_press_and_preserves_scroll_position() {
            let mut position = 630.0;
            let mut direction = ScrollDirection::Forward;
            let mut pending_g = false;
            let pressed = key(KeyCode::Char('r'));
            assert_eq!(
                apply_key(
                    pressed,
                    &mut position,
                    &mut direction,
                    &mut pending_g,
                    10_000.0,
                    1000
                ),
                InputAction::Reload
            );
            assert_eq!(position, 630.0);
            assert_eq!(direction, ScrollDirection::Forward);
            assert_eq!(reading_fraction(position, 10_000.0, 1000), 0.07);

            let mut repeated = pressed;
            repeated.kind = KeyEventKind::Repeat;
            assert_eq!(
                apply_key(
                    repeated,
                    &mut position,
                    &mut direction,
                    &mut pending_g,
                    10_000.0,
                    1000
                ),
                InputAction::Continue
            );
            let mut released = pressed;
            released.kind = KeyEventKind::Release;
            assert_eq!(
                apply_key(
                    released,
                    &mut position,
                    &mut direction,
                    &mut pending_g,
                    10_000.0,
                    1000
                ),
                InputAction::Continue
            );
            assert_eq!(position, 630.0);
        }

        #[test]
        fn manual_reload_acknowledges_revision_without_masking_later_writes() -> Result<()> {
            let dir = tempfile::tempdir()?;
            let source = dir.path().join("document.md");
            fs::write(&source, "old")?;
            let mut state = WatchState::new(&source)?;
            let start = Instant::now();
            let loaded = WatchRevision {
                modified: Some(SystemTime::UNIX_EPOCH),
                len: 10,
            };
            state.acknowledge_loaded(loaded);
            assert!(!state.observe(loaded, start));
            let later = WatchRevision {
                modified: Some(SystemTime::UNIX_EPOCH),
                len: 12,
            };
            assert!(!state.observe(later, start + WATCH_SETTLE_DELAY));
            assert!(state.observe(later, start + WATCH_SETTLE_DELAY * 2));
            Ok(())
        }

        #[test]
        fn preserves_control_keys_and_ignores_key_releases() {
            let mut position = 0.0;
            let mut direction = ScrollDirection::Forward;
            let mut pending_g = false;
            assert_eq!(
                apply_key(
                    key(KeyCode::Char('y')),
                    &mut position,
                    &mut direction,
                    &mut pending_g,
                    2000.0,
                    1000
                ),
                InputAction::Select
            );
            assert_eq!(
                apply_key(
                    key(KeyCode::Char('q')),
                    &mut position,
                    &mut direction,
                    &mut pending_g,
                    2000.0,
                    1000
                ),
                InputAction::Quit
            );
            assert_eq!(
                apply_key(
                    KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
                    &mut position,
                    &mut direction,
                    &mut pending_g,
                    2000.0,
                    1000
                ),
                InputAction::Quit,
                "Ctrl-C quits as in a cooked terminal"
            );
            let mut released = key(KeyCode::Down);
            released.kind = KeyEventKind::Release;
            let _ = apply_key(
                released,
                &mut position,
                &mut direction,
                &mut pending_g,
                2000.0,
                1000,
            );
            assert_eq!(position, 0.0);
        }

        fn cached_at(source_y: f64) -> ImageCache {
            ImageCache {
                image_id: FIRST_IMAGE_ID,
                source_y,
                image_width: 800,
                image_height: 2000,
                pixels_per_point: 1.0,
                document_height: 10_000.0,
                last_snapshot_ms: 0.0,
                last_capture_ms: 0.0,
                last_encode_ms: 0.0,
                last_write_ms: 0.0,
                last_upload_ms: 0.0,
                image_bytes: 100,
            }
        }

        const HERDR: usize = HERDR_PANE_IMAGE_BUDGET_BYTES;

        fn cached_with_size(image_width: u32, image_height: u32) -> ImageCache {
            ImageCache {
                image_width,
                image_height,
                ..cached_at(0.0)
            }
        }

        #[test]
        fn tile_cache_capacity_keeps_decoded_tiles_within_budget() {
            let budget = tile_budget_bytes(808, 912, HERDR);
            assert_eq!(tile_cache_capacity(&[], budget), MAX_TILE_CACHE);
            // Small tiles keep the full prefetch window.
            assert_eq!(
                tile_cache_capacity(&[cached_with_size(800, 2000)], budget),
                MAX_TILE_CACHE
            );
            // A 101x58-cell Herdr pane at its 1414px pixel width: about 18 MB
            // per tile, so two cached tiles plus one in flight fit.
            let capacity = tile_cache_capacity(&[cached_with_size(1414, 3192)], budget);
            assert_eq!(capacity, 2);
            assert!((capacity + 1) * 1414 * 3192 * 4 <= budget);
        }

        #[test]
        fn tile_cache_capacity_never_drops_below_displayed_plus_one() {
            // Below two, the displayed tile could never be replaced.
            let budget = tile_budget_bytes(808, 912, HERDR);
            assert_eq!(
                tile_cache_capacity(&[cached_with_size(4000, 8000)], budget),
                2
            );
        }

        fn tile_bytes(pixel_width: u32, width: u32, height: u32) -> usize {
            // Tiles are two viewports tall at the snapshot's aspect ratio.
            let tile_height = u64::from(pixel_width) * u64::from(height) * 2 / u64::from(width);
            pixel_width as usize * tile_height as usize * 4
        }

        fn preview_reserve(width: u32, height: u32) -> usize {
            let (preview_width, preview_height) =
                hybrid_image_preview::raster_size(width, height, HERDR);
            hybrid_image_preview::MAX_PREVIEW_CACHE
                * preview_width as usize
                * preview_height as usize
                * 4
        }

        #[test]
        fn tile_budget_leaves_room_for_cached_previews() {
            for (width, height) in [(808, 912), (1632, 912), (2560, 1440)] {
                assert_eq!(
                    tile_budget_bytes(width, height, HERDR) + preview_reserve(width, height),
                    HERDR
                );
            }
        }

        #[test]
        fn viewport_height_follows_the_terminal_cell_shape() {
            let window = |width, height| terminal::WindowSize {
                rows: 41,
                columns: 100,
                width,
                height,
            };
            // 10x24 px cells: 40 rows show 40 * 8 * 2.4 CSS px, not 40 * 16.
            assert_eq!(viewport_size(100, 40, Ok(window(1000, 984))), (800, 768));
            assert_eq!(viewport_size(100, 40, Ok(window(1000, 820))), (800, 640));
            // Without a pixel size the cells are taken as 1:2.
            assert_eq!(viewport_size(100, 40, Ok(window(0, 0))), (800, 640));
            assert_eq!(
                viewport_size(100, 40, Err(io::Error::other("no size"))),
                (800, 640)
            );
        }

        #[test]
        fn a_resize_that_only_changes_the_cell_shape_needs_a_new_viewport() {
            let window = |height| {
                Ok(terminal::WindowSize {
                    rows: 41,
                    columns: 100,
                    width: 1000,
                    height,
                })
            };
            assert!(!viewport_changed(100, 40, 768, (100, 41), window(984)));
            assert!(viewport_changed(100, 40, 768, (100, 41), window(1148)));
            assert!(viewport_changed(100, 40, 768, (120, 41), window(984)));
        }

        #[test]
        fn snapshot_pixel_width_keeps_terminal_width_when_tiles_fit() {
            // 101x57 cells at 1414 px: 1414x3192 tiles (18 MB) already fit.
            assert_eq!(snapshot_pixel_width(808, 912, 1414, HERDR), 1414);
            // Without reported pixels a pane whose 2x tile fits keeps the
            // backing scale; 808x912 points at 2x would be 23.6 MB.
            assert_eq!(snapshot_pixel_width(640, 400, 0, HERDR), 0);
            assert!(snapshot_pixel_width(808, 912, 0, HERDR) < 808 * 2);
        }

        #[test]
        fn snapshot_pixel_width_caps_tall_panes_and_unreported_pixels() {
            // 101x80 cells: 1414x4424 tiles would be 25 MB.
            let pixel_width = snapshot_pixel_width(808, 1264, 1414, HERDR);
            assert!(pixel_width < 1414);
            assert!(tile_bytes(pixel_width, 808, 1264) <= tile_budget_bytes(808, 1264, HERDR) / 3);
            // A wide pane must be capped even if the terminal reports no
            // pixels; WebKit would otherwise use up to a 2x backing scale.
            let pixel_width = snapshot_pixel_width(1632, 912, 0, HERDR);
            assert!(pixel_width > 0 && pixel_width <= 1632 * 2);
            assert!(tile_bytes(pixel_width, 1632, 912) <= tile_budget_bytes(1632, 912, HERDR) / 3);
        }

        #[test]
        fn snapshot_pixel_width_keeps_tiles_and_previews_within_the_pane_budget() {
            // 204x57 cells at 2856 px: 36.5 MB tiles plus 3 MB previews.
            // 5K full screen: previews alone are 22 MB. The last two panes had
            // previews of over 40 MiB, more than the budget leaves for them.
            for (width, height, pixels) in [
                (1632, 912, 2856),
                (2560, 1440, 5120),
                (4000, 2280, 5000),
                (4000, 4800, 5000),
            ] {
                let pixel_width = snapshot_pixel_width(width, height, pixels, HERDR);
                assert!(pixel_width > 0 && pixel_width < pixels);
                let per_tile = tile_budget_bytes(width, height, HERDR) / 3;
                assert!(tile_bytes(pixel_width, width, height) <= per_tile);
                assert!(tile_bytes(pixel_width + 8, width, height) > per_tile);
                // Two cached tiles plus one in flight, plus all previews.
                assert!(
                    3 * tile_bytes(pixel_width, width, height) + preview_reserve(width, height)
                        <= HERDR
                );
            }
        }

        #[test]
        fn snapshot_pixel_width_keeps_terminal_width_outside_herdr() {
            // 190x55 and 204x57 cells in Ghostty: Herdr's budget would cut
            // these to about 70% of the terminal's pixel width.
            for (width, height, pixels) in [(1520, 864, 2850), (1632, 912, 2856)] {
                assert_eq!(
                    snapshot_pixel_width(width, height, pixels, PANE_IMAGE_BUDGET_BYTES),
                    pixels
                );
            }
            // 5K full screen still keeps two cached tiles plus one in flight,
            // plus all previews, within the terminal's image storage.
            let pixel_width = snapshot_pixel_width(2560, 1440, 5120, PANE_IMAGE_BUDGET_BYTES);
            assert!(pixel_width > 0 && pixel_width <= 5120);
            assert!(
                3 * tile_bytes(pixel_width, 2560, 1440) + preview_reserve(2560, 1440)
                    <= PANE_IMAGE_BUDGET_BYTES
            );
        }

        #[test]
        fn snapshot_pixel_width_keeps_tiles_within_kitty_image_dimensions() {
            // 100x161 cells at 1600 px: a 1600x10240 tile fits the bytes
            // budget, but terminals reject images over 10000 px.
            for pixels in [1600, 0] {
                let pixel_width = snapshot_pixel_width(800, 2560, pixels, PANE_IMAGE_BUDGET_BYTES);
                assert!(pixel_width > 0);
                assert!(u64::from(pixel_width) * 2560 * 2 / 800 < u64::from(MAX_IMAGE_DIMENSION));
            }
        }

        #[test]
        fn pane_image_budget_uses_herdr_limit_only_in_herdr_panes() {
            assert_eq!(pane_image_budget_bytes(Some(OsStr::new("1"))), HERDR);
            assert_eq!(pane_image_budget_bytes(None), PANE_IMAGE_BUDGET_BYTES);
        }

        #[test]
        fn prefetches_early_in_the_scroll_direction() {
            let first = cached_at(0.0);
            // Do not spend cache memory on a document that has not moved yet.
            assert_eq!(
                prefetch_origin(&first, 0.0, 1000, ScrollDirection::Forward),
                None
            );
            // One key scroll is enough to schedule the next page.
            assert_eq!(
                prefetch_origin(&first, 16.0, 1000, ScrollDirection::Forward),
                Some(1000.0)
            );
            assert_eq!(
                prefetch_origin(&first, 300.0, 1000, ScrollDirection::Forward),
                Some(1000.0)
            );
            assert_eq!(
                prefetch_origin(&first, 300.0, 1000, ScrollDirection::Backward),
                None
            );
            assert_eq!(
                prefetch_origin(&cached_at(1000.0), 1000.0, 1000, ScrollDirection::Forward),
                None
            );
            assert_eq!(
                prefetch_origin(&cached_at(1000.0), 1000.0, 1000, ScrollDirection::Backward),
                Some(0.0)
            );
            // Reversing near the far edge of an existing cache starts a
            // backward prefetch before the viewport leaves that cache.
            assert_eq!(
                prefetch_origin(&cached_at(1000.0), 1950.0, 1000, ScrollDirection::Backward),
                Some(0.0)
            );
        }

        #[test]
        fn rejects_prefetch_from_opposite_direction() {
            let active = cached_at(1000.0);
            assert!(prefetch_is_stale(
                &active,
                &cached_at(2000.0),
                ScrollDirection::Backward
            ));
            assert!(prefetch_is_stale(
                &active,
                &cached_at(0.0),
                ScrollDirection::Forward
            ));
            assert!(!prefetch_is_stale(
                &active,
                &cached_at(2000.0),
                ScrollDirection::Forward
            ));
        }

        #[test]
        fn does_not_prefetch_past_document_end() {
            let mut last = cached_at(8000.0);
            last.document_height = 10_000.0;
            assert_eq!(
                prefetch_origin(&last, 9000.0, 1000, ScrollDirection::Forward),
                None
            );
        }
    }
}
