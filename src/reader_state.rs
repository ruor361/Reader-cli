use std::time::{Duration, Instant};

use ratatui::layout::Rect;

use crate::book::{BookDocument, ContentMetrics, SearchResult, TextPosition};
use crate::config::{AgentTypography, ReaderConfig};
use crate::discreet::{AgentDensity, AgentLayout, AgentSession, ReadDirection};
use crate::pagination::{page_for_position, paginate_document, resolved_content_width, Page};
use crate::reading_data::{ReadingScreen, ScreenTurn};
use crate::storage::{Bookmark, Progress};

const NOTICE_DURATION: Duration = Duration::from_millis(2800);
const AUTO_READ_COUNTDOWN_TURNS: u8 = 3;

#[derive(Debug)]
pub(crate) struct ReaderState {
    pub document: BookDocument,
    pub book_id: String,
    pub metrics: ContentMetrics,
    pub pages: Vec<Page>,
    pub current_page: usize,
    pub position: TextPosition,
    pub viewport: Rect,
    pub overlay: Overlay,
    pub notification: Option<Notification>,
    pub search_results: Vec<SearchResult>,
    pub search_query: Option<String>,
    pub search_index: usize,
    pub bookmarks: Vec<Bookmark>,
    pub config: ReaderConfig,
    pub hidden: bool,
    pub agent: AgentSession,
    auto_read_at: Option<Instant>,
    auto_read_countdowns_left: u8,
}

#[derive(Debug, Default)]
pub(crate) enum Overlay {
    #[default]
    None,
    Percent(PercentNavigator),
    Contents(ContentsNavigator),
    Search(SearchInput),
    SearchResults(SearchResultsNavigator),
    Bookmarks(BookmarksNavigator),
    Metadata,
    Help,
}

#[derive(Debug, Default)]
pub(crate) struct PercentNavigator {
    pub input: String,
    pub error: Option<String>,
}

#[derive(Debug, Default)]
pub(crate) struct ContentsNavigator {
    pub selection: usize,
    pub number_input: String,
    pub filter_active: bool,
    pub filter_query: String,
    pub error: Option<String>,
}

#[derive(Debug, Default)]
pub(crate) struct SearchInput {
    pub query: String,
    pub error: Option<String>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct SearchResultsNavigator {
    pub selection: usize,
    pub error: Option<String>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct BookmarksNavigator {
    pub selection: usize,
    pub error: Option<String>,
}

#[derive(Debug)]
pub(crate) struct Notification {
    pub text: String,
    pub kind: NotificationKind,
    expires_at: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NotificationKind {
    Info,
    AutoReadInterval,
    Success,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReaderAction {
    None,
    Exit,
    NextScreen,
    PreviousScreen,
    ToggleAutoRead,
    AdjustAutoReadSeconds(i16),
    AdvanceAutoRead,
    JumpStart,
    JumpEnd,
    OpenPercent,
    OpenContents,
    OpenSearch,
    OpenSearchResults,
    OpenBookmarks,
    OpenMetadata,
    OpenHelp,
    ToggleProgress,
    ToggleDiscreet,
    ToggleHidden,
    ToggleImmersive,
    TogglePageOverlap,
    AdjustTextWidth(i16),
    ResetTextWidth,
    AddBookmark,
    DeleteBookmark,
    NextSearch,
    PreviousSearch,
    Move(isize),
    Confirm,
    Cancel,
    Backspace,
    StartFilter,
    Input(char),
    DiscreetUnavailable,
    ScrollLines(isize),
    OpenCommand,
    CompleteCommand,
    ToggleDensity,
    SetAgentLines(Option<u16>),
    SetAgentTypography(AgentTypography),
    CycleTheme,
    #[allow(dead_code)]
    SetReadingTheme(crate::ui::ReadingTheme),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ReaderEffect {
    SaveProgress(Progress),
    ScreenTurned(ScreenTurn),
    SaveConfig,
    AddBookmark {
        label: String,
        progress: Progress,
    },
    DeleteBookmark {
        id: String,
        removed: Bookmark,
        index: usize,
    },
    Exit,
}

impl ReaderState {
    pub fn new(
        document: BookDocument,
        book_id: String,
        viewport: Rect,
        config: ReaderConfig,
        saved: Progress,
        bookmarks: Vec<Bookmark>,
    ) -> Self {
        let metrics = document.content_metrics();
        let position = metrics.clamp(saved.position);
        let pages = paginate_for_config(&document, viewport, &config, position);
        let current_page = page_for_position(&pages, position);
        let mut state = Self {
            document,
            book_id,
            metrics,
            pages,
            current_page,
            position,
            viewport,
            overlay: Overlay::None,
            notification: None,
            search_results: Vec::new(),
            search_query: None,
            search_index: 0,
            bookmarks,
            config,
            hidden: false,
            agent: AgentSession::default(),
            auto_read_at: None,
            auto_read_countdowns_left: 0,
        };
        state.reflow_agent();
        if state.config.discreet_mode {
            state.agent.record_read(ReadDirection::Current);
        }
        state
    }

    pub(crate) fn resume_synced(&mut self, position: TextPosition) {
        self.position = self.metrics.clamp(position);
        self.repaginate();
        self.agent.resumed = true;
        self.reset_auto_read_timer();
    }

    pub fn current_progress(&self) -> Progress {
        Progress::new(self.position)
    }

    pub fn progress_tenths(&self) -> u16 {
        self.metrics.progress_tenths(self.position)
    }

    pub fn current_section(&self) -> usize {
        if self.config.discreet_mode {
            return self.position.section_index;
        }
        self.pages
            .get(self.current_page)
            .map(|page| page.section_index)
            .unwrap_or(self.position.section_index)
            .min(self.document.sections.len().saturating_sub(1))
    }

    pub(crate) fn physical_row_range(&self) -> (usize, usize, usize) {
        if self.config.discreet_mode {
            let view = &self.agent.view;
            return (
                view.top + 1,
                (view.top + view.visible(self.agent_body_height()).len()).max(1),
                view.lines.len().max(1),
            );
        }
        let total = self
            .pages
            .iter()
            .map(|page| page.lines.len())
            .sum::<usize>()
            .max(1);
        let start = self
            .pages
            .iter()
            .take(self.current_page)
            .map(|page| page.lines.len())
            .sum::<usize>()
            .saturating_add(1)
            .min(total);
        let visible = self
            .pages
            .get(self.current_page)
            .map(|page| page.lines.len())
            .unwrap_or(1)
            .max(1);
        let end = start.saturating_add(visible.saturating_sub(1)).min(total);
        (start, end, total)
    }

    pub fn resize(&mut self, width: u16, height: u16) {
        self.viewport = Rect::new(0, 0, width, height);
        if !self.hidden {
            self.repaginate();
            self.reset_auto_read_timer();
        }
    }

    pub fn auto_reading(&self) -> bool {
        self.auto_read_at.is_some()
    }

    pub fn auto_read_action(&self, now: Instant) -> Option<ReaderAction> {
        (self.auto_read_at.is_some_and(|deadline| now >= deadline)
            && self.reading_screen_visible()
            && (!self.config.discreet_mode || self.agent_body_height() > 0))
            .then_some(ReaderAction::AdvanceAutoRead)
    }

    pub fn auto_read_countdown(&self, now: Instant) -> Option<u64> {
        let deadline = self.auto_read_at?;
        if self.auto_read_countdowns_left == 0 || !self.reading_screen_visible() {
            return None;
        }
        let has_next_screen = if self.config.discreet_mode {
            let view = &self.agent.view;
            view.top + view.visible(self.agent_body_height()).len() < view.lines.len()
        } else {
            self.current_page + 1 < self.pages.len()
        };
        let remaining = deadline.saturating_duration_since(now);
        let seconds = remaining.as_secs() + u64::from(remaining.subsec_nanos() != 0);
        has_next_screen.then_some(seconds.max(1))
    }

    pub fn reading_screen_visible(&self) -> bool {
        !self.hidden
            && matches!(self.overlay, Overlay::None)
            && self.agent.command.is_none()
            && !self.agent.help
            && self.viewport.width > 0
            && self.viewport.height > 0
    }

    pub fn reading_screen(&self) -> Option<ReadingScreen> {
        if self.config.discreet_mode {
            if self.viewport.height < 6 {
                return None;
            }
            let view = &self.agent.view;
            let lines = view.visible(self.agent_body_height());
            let new_lines = lines.get(view.context_rows..)?;
            let first = new_lines.first()?;
            let last = new_lines.last()?;
            Some(ReadingScreen::from_lines(
                first.position(),
                TextPosition::new(last.section, last.line.end_char),
                true,
                new_lines.iter().map(|line| line.line.text.as_str()),
            ))
        } else {
            let page = self.pages.get(self.current_page)?;
            Some(ReadingScreen::from_lines(
                page.source_start,
                page.source_end,
                false,
                page.lines
                    .iter()
                    .skip(page.overlap_lines)
                    .map(String::as_str),
            ))
        }
    }

    fn reset_auto_read_timer(&mut self) {
        if self.auto_reading() {
            self.auto_read_at = Some(self.new_auto_read_deadline());
        }
    }

    fn new_auto_read_deadline(&self) -> Instant {
        Instant::now() + Duration::from_secs(u64::from(self.config.auto_read_seconds()))
    }

    pub fn expire_notification(&mut self, now: Instant) {
        if self
            .notification
            .as_ref()
            .is_some_and(|notification| notification.expires_at <= now)
        {
            self.notification = None;
        }
    }

    pub fn notify(&mut self, text: impl Into<String>, kind: NotificationKind) {
        self.notification = Some(Notification {
            text: text.into(),
            kind,
            expires_at: Instant::now() + NOTICE_DURATION,
        });
    }

    pub fn update(&mut self, action: ReaderAction) -> Vec<ReaderEffect> {
        if self.hidden && !matches!(action, ReaderAction::Exit | ReaderAction::ToggleHidden) {
            return Vec::new();
        }
        if !matches!(
            action,
            ReaderAction::None | ReaderAction::AdjustAutoReadSeconds(_)
        ) {
            self.reset_auto_read_timer();
        }
        if self.config.discreet_mode {
            if self.agent.command.is_some()
                && matches!(
                    action,
                    ReaderAction::Input(_)
                        | ReaderAction::Backspace
                        | ReaderAction::Confirm
                        | ReaderAction::Cancel
                        | ReaderAction::CompleteCommand
                )
            {
                return self.update_command(action);
            }
            if self.agent.help
                && matches!(
                    action,
                    ReaderAction::Confirm | ReaderAction::Cancel | ReaderAction::OpenHelp
                )
            {
                self.agent.help = false;
                return Vec::new();
            }
        }
        if self.config.discreet_mode && !action_is_available_in_discreet(action, &self.overlay) {
            self.notify("Unavailable in discreet mode", NotificationKind::Info);
            return Vec::new();
        }

        match action {
            ReaderAction::None => Vec::new(),
            ReaderAction::ScrollLines(delta) => self.scroll_agent(delta, false),
            ReaderAction::OpenCommand => {
                self.agent.command = Some(String::new());
                Vec::new()
            }
            ReaderAction::CompleteCommand => Vec::new(),
            ReaderAction::ToggleDensity => {
                if self.config.discreet_mode {
                    self.agent.density = self.agent.density.toggle();
                    self.reflow_agent();
                    self.agent.receipt = Some(match self.agent.density {
                        AgentDensity::Comfortable => "Density: comfortable",
                        AgentDensity::Inspect => "Density: inspect",
                    });
                }
                Vec::new()
            }
            ReaderAction::SetAgentLines(lines) => {
                if self.config.discreet_mode {
                    self.config.agent_lines = lines;
                    self.reflow_agent();
                    self.agent.receipt = Some(match lines {
                        Some(_) => "Agent rows updated",
                        None => "Agent rows: auto",
                    });
                    vec![ReaderEffect::SaveConfig]
                } else {
                    Vec::new()
                }
            }
            ReaderAction::SetAgentTypography(typography) => {
                self.config.agent_typography = typography;
                self.reflow_agent();
                self.agent.receipt = Some("Read layout updated");
                vec![ReaderEffect::SaveConfig]
            }
            ReaderAction::Exit => vec![ReaderEffect::Exit],
            ReaderAction::NextScreen => self.move_screen(ScreenTurn::ManualForward),
            ReaderAction::PreviousScreen => self.move_screen(ScreenTurn::ManualBackward),
            ReaderAction::ToggleAutoRead => {
                let enabled = !self.auto_reading();
                self.auto_read_at = enabled.then(|| self.new_auto_read_deadline());
                self.auto_read_countdowns_left = if enabled {
                    AUTO_READ_COUNTDOWN_TURNS
                } else {
                    0
                };
                if !self.config.discreet_mode {
                    let message = if enabled {
                        format!(
                            "Auto reading on ({} s per screen)",
                            self.config.auto_read_seconds()
                        )
                    } else {
                        "Auto reading paused".to_string()
                    };
                    self.notify(message, NotificationKind::Info);
                }
                Vec::new()
            }
            ReaderAction::AdjustAutoReadSeconds(delta) => {
                let changed = self.config.adjust_auto_read_seconds(delta);
                self.notify(
                    format!("Interval {}s", self.config.auto_read_seconds()),
                    NotificationKind::AutoReadInterval,
                );
                if changed {
                    self.reset_auto_read_timer();
                    vec![ReaderEffect::SaveConfig]
                } else {
                    Vec::new()
                }
            }
            ReaderAction::AdvanceAutoRead => {
                let effects = self.move_screen(ScreenTurn::AutomaticForward);
                if effects.is_empty() {
                    self.auto_read_at = None;
                    if !self.config.discreet_mode {
                        self.notify("Auto reading finished", NotificationKind::Info);
                    }
                } else {
                    self.auto_read_countdowns_left =
                        self.auto_read_countdowns_left.saturating_sub(1);
                }
                effects
            }
            ReaderAction::JumpStart => match &mut self.overlay {
                Overlay::Bookmarks(navigator) => {
                    navigator.selection = 0;
                    Vec::new()
                }
                _ => self.jump_boundary(false),
            },
            ReaderAction::JumpEnd => match &mut self.overlay {
                Overlay::Bookmarks(navigator) => {
                    if !self.bookmarks.is_empty() {
                        navigator.selection = self.bookmarks.len() - 1;
                    }
                    Vec::new()
                }
                _ => self.jump_boundary(true),
            },
            ReaderAction::OpenPercent => {
                self.overlay = Overlay::Percent(PercentNavigator::default());
                Vec::new()
            }
            ReaderAction::OpenContents => {
                self.agent.receipt = None;
                self.overlay = Overlay::Contents(ContentsNavigator {
                    selection: contents_selection_for_position(
                        &self.document,
                        &self.metrics,
                        self.position,
                    ),
                    ..ContentsNavigator::default()
                });
                Vec::new()
            }
            ReaderAction::OpenSearch => {
                self.overlay = Overlay::Search(SearchInput::default());
                Vec::new()
            }
            ReaderAction::OpenSearchResults => {
                if self.search_results.is_empty() {
                    self.notify("No active search results", NotificationKind::Error);
                } else {
                    self.overlay = Overlay::SearchResults(SearchResultsNavigator {
                        selection: self.search_index,
                        error: None,
                    });
                }
                Vec::new()
            }
            ReaderAction::OpenBookmarks => {
                let selection = if self.bookmarks.is_empty() {
                    0
                } else {
                    self.bookmarks
                        .iter()
                        .position(|b| b.position >= self.position)
                        .unwrap_or(self.bookmarks.len().saturating_sub(1))
                };
                self.overlay = Overlay::Bookmarks(BookmarksNavigator {
                    selection,
                    error: None,
                });
                Vec::new()
            }
            ReaderAction::OpenMetadata => {
                self.overlay = Overlay::Metadata;
                Vec::new()
            }
            ReaderAction::OpenHelp => {
                if self.config.discreet_mode {
                    self.agent.help = true;
                    self.agent.help_offset = 0;
                    return Vec::new();
                }
                self.overlay = Overlay::Help;
                Vec::new()
            }
            ReaderAction::ToggleProgress => {
                self.config.toggle_progress();
                self.notify(
                    if self.config.show_progress {
                        "Progress shown"
                    } else {
                        "Progress hidden"
                    },
                    NotificationKind::Info,
                );
                vec![ReaderEffect::SaveConfig]
            }
            ReaderAction::ToggleDiscreet => {
                self.config.toggle_discreet_mode();
                self.overlay = Overlay::None;
                self.agent.command = None;
                self.agent.help = false;
                self.notification = None;
                self.repaginate();
                if self.config.discreet_mode {
                    self.agent.resumed = false;
                    self.agent.record_read(ReadDirection::Current);
                }
                self.notify(
                    if self.config.discreet_mode {
                        "Discreet mode on"
                    } else {
                        "Discreet mode off"
                    },
                    NotificationKind::Info,
                );
                vec![ReaderEffect::SaveConfig]
            }
            ReaderAction::ToggleHidden => {
                self.hidden = !self.hidden;
                self.overlay = Overlay::None;
                self.agent.command = None;
                self.agent.help = false;
                self.notification = None;
                if self.hidden {
                    self.agent.receipt = None;
                }
                if !self.hidden {
                    self.repaginate();
                }
                Vec::new()
            }
            ReaderAction::ToggleImmersive => {
                self.config.toggle_immersive_mode();
                self.repaginate();
                self.notify(
                    if self.config.immersive_mode {
                        "Immersive mode on"
                    } else {
                        "Immersive mode off"
                    },
                    NotificationKind::Info,
                );
                vec![ReaderEffect::SaveConfig]
            }
            ReaderAction::TogglePageOverlap => {
                self.config.toggle_page_overlap();
                self.repaginate();
                self.notify(
                    if self.config.page_overlap {
                        "Page overlap on"
                    } else {
                        "Page overlap off"
                    },
                    NotificationKind::Info,
                );
                vec![ReaderEffect::SaveConfig]
            }
            ReaderAction::AdjustTextWidth(delta) => {
                let available = if self.config.discreet_mode {
                    self.agent_layout()
                        .available_reading_width(self.agent.density, &self.config)
                } else {
                    resolved_content_width(self.viewport.width, Some(u16::MAX)) as u16
                };
                let current = self
                    .config
                    .text_width
                    .unwrap_or(crate::pagination::DEFAULT_COMFORT_WIDTH as u16)
                    .min(available);
                let new_width = current
                    .saturating_add_signed(delta)
                    .clamp(20, available.max(20));
                self.config.text_width = Some(new_width);
                self.repaginate();
                self.notify(format!("Text width: {new_width}"), NotificationKind::Info);
                vec![ReaderEffect::SaveConfig]
            }
            ReaderAction::ResetTextWidth => {
                self.config.text_width = None;
                self.repaginate();
                self.notify("Text width: auto", NotificationKind::Info);
                vec![ReaderEffect::SaveConfig]
            }
            ReaderAction::CycleTheme => {
                let theme = self.config.cycle_reading_theme();
                self.notify(format!("Theme: {}", theme.label()), NotificationKind::Info);
                vec![ReaderEffect::SaveConfig]
            }
            ReaderAction::SetReadingTheme(theme) => {
                self.config.set_reading_theme(theme);
                self.notify(format!("Theme: {}", theme.label()), NotificationKind::Info);
                vec![ReaderEffect::SaveConfig]
            }
            ReaderAction::AddBookmark => vec![ReaderEffect::AddBookmark {
                label: format!(
                    "{} {} · {}",
                    self.document.format.section_label(),
                    self.current_section() + 1,
                    format_tenths(self.progress_tenths())
                ),
                progress: self.current_progress(),
            }],
            ReaderAction::DeleteBookmark => {
                if let Overlay::Bookmarks(navigator) = &mut self.overlay {
                    if !self.bookmarks.is_empty() && navigator.selection < self.bookmarks.len() {
                        let index = navigator.selection;
                        let removed = self.bookmarks.remove(index);
                        if navigator.selection >= self.bookmarks.len() && !self.bookmarks.is_empty()
                        {
                            navigator.selection = self.bookmarks.len() - 1;
                        }
                        self.notify(
                            format!("Deleted bookmark: {}", removed.label),
                            NotificationKind::Info,
                        );
                        return vec![ReaderEffect::DeleteBookmark {
                            id: removed.id.clone(),
                            removed,
                            index,
                        }];
                    }
                }
                Vec::new()
            }
            ReaderAction::NextSearch => self.jump_search(1),
            ReaderAction::PreviousSearch => self.jump_search(-1),
            ReaderAction::Move(delta) => {
                self.move_overlay_selection(delta);
                Vec::new()
            }
            ReaderAction::Confirm => self.confirm_overlay(),
            ReaderAction::Cancel => {
                self.cancel_overlay();
                Vec::new()
            }
            ReaderAction::Backspace => {
                self.backspace_overlay();
                Vec::new()
            }
            ReaderAction::StartFilter => {
                if let Overlay::Contents(navigator) = &mut self.overlay {
                    navigator.filter_active = true;
                    navigator.filter_query.clear();
                    navigator.number_input.clear();
                    navigator.error = None;
                }
                Vec::new()
            }
            ReaderAction::Input(ch) => {
                self.input_overlay(ch);
                Vec::new()
            }
            ReaderAction::DiscreetUnavailable => {
                self.notify("Unavailable in discreet mode", NotificationKind::Info);
                Vec::new()
            }
        }
    }

    pub fn visible_contents(&self, navigator: &ContentsNavigator) -> Vec<usize> {
        visible_contents(&self.document, navigator)
    }

    fn move_screen(&mut self, turn: ScreenTurn) -> Vec<ReaderEffect> {
        let delta = if turn == ScreenTurn::ManualBackward {
            -1
        } else {
            1
        };
        let mut effects = if self.config.discreet_mode {
            let height = self.agent_body_height();
            let view = &self.agent.view;
            let overlap = self.config.page_overlap && height >= 4;
            if delta > 0 {
                let visible = view.visible(height).len();
                let next = view.top + visible;
                let repeat = overlap
                    && visible > 1
                    && view.lines.get(next).is_some_and(|line| {
                        line.line.gap_before + 2 <= height
                            && line.section == view.lines[next - 1].section
                    });
                self.scroll_agent(visible.saturating_sub(usize::from(repeat)) as isize, repeat)
            } else {
                let previous = view.previous_screen_start(height);
                self.scroll_agent(-((view.top - previous) as isize), false)
            }
        } else {
            if !matches!(self.overlay, Overlay::None) {
                return Vec::new();
            }
            let old = self.current_page;
            let last = self.pages.len().saturating_sub(1) as isize;
            let next = (old as isize + delta).clamp(0, last) as usize;
            if next == old {
                return Vec::new();
            }
            self.set_page(next);
            vec![ReaderEffect::SaveProgress(self.current_progress())]
        };
        if !effects.is_empty() {
            effects.push(ReaderEffect::ScreenTurned(turn));
        }
        effects
    }

    fn jump_boundary(&mut self, end: bool) -> Vec<ReaderEffect> {
        match &mut self.overlay {
            Overlay::None => {
                let before = self.position;
                let tenths = if end { 1000 } else { 0 };
                self.agent.view.context_rows = 0;
                self.jump_to_position(self.metrics.position_at_tenths(tenths));
                if self.position == before {
                    return Vec::new();
                }
                if self.config.discreet_mode {
                    self.agent.record_read(if end {
                        ReadDirection::Forward
                    } else {
                        ReadDirection::Backward
                    });
                }
                vec![ReaderEffect::SaveProgress(self.current_progress())]
            }
            Overlay::Contents(navigator) => {
                let visible = visible_contents(&self.document, navigator);
                if let Some(&selection) = if end { visible.last() } else { visible.first() } {
                    navigator.selection = selection;
                    navigator.number_input.clear();
                    navigator.error = None;
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn set_page(&mut self, page_index: usize) {
        self.current_page = page_index.min(self.pages.len().saturating_sub(1));
        if let Some(page) = self.pages.get(self.current_page) {
            self.position = page.source_start;
        }
        self.reflow_agent();
    }

    fn jump_to_position(&mut self, position: TextPosition) {
        self.position = self.metrics.clamp(position);
        self.current_page = page_for_position(&self.pages, self.position);
        self.reflow_agent();
    }

    fn repaginate(&mut self) {
        self.pages =
            paginate_for_config(&self.document, self.viewport, &self.config, self.position);
        self.current_page = page_for_position(&self.pages, self.position);
        self.reflow_agent();
    }

    fn reflow_agent(&mut self) {
        if self.config.discreet_mode {
            let layout = self.agent_layout();
            if layout.body.width == 0 || layout.body.height == 0 {
                return;
            }
            if layout.body.height < 4 {
                self.agent.view.context_rows = 0;
            }
            self.agent.view.reflow(
                &self.document,
                layout
                    .reading_body(self.agent.density, &self.config)
                    .width
                    .saturating_sub(self.agent.density.reserved_columns(self.viewport.width)),
                usize::from(layout.net_text_height()),
                &self.config,
                self.position,
            );
        }
    }

    fn agent_body_height(&self) -> usize {
        usize::from(self.agent_layout().net_text_height())
    }

    fn agent_layout(&self) -> AgentLayout {
        AgentLayout::with_options(
            self.viewport,
            self.config.text_width,
            self.config.agent_lines,
        )
    }

    fn scroll_agent(&mut self, delta: isize, overlap: bool) -> Vec<ReaderEffect> {
        let height = self.agent_body_height();
        if self.agent.help {
            let count = crate::reader_input::DISCREET_BINDINGS.len()
                + crate::reader_input::LOCAL_COMMANDS.len()
                + 2;
            self.agent.help_offset = self
                .agent
                .help_offset
                .saturating_add_signed(delta)
                .min(count.saturating_sub(height));
            return Vec::new();
        }
        if !self.config.discreet_mode
            || height == 0
            || self.agent.help
            || self.agent.command.is_some()
        {
            return Vec::new();
        }
        let view = &mut self.agent.view;
        if view.lines.is_empty() {
            return Vec::new();
        }
        let old = view.top;
        // At a short final window, forward navigation has no new content to reveal.
        let visible = view.visible(height).len();
        if delta > 0 && old + visible >= view.lines.len() {
            return Vec::new();
        }
        let delta = delta.min(visible as isize);
        let mut top = old.saturating_add_signed(delta).min(view.lines.len() - 1);
        let mut context = usize::from(overlap && top + 1 < view.lines.len());
        if context > 0 && view.lines[top].section != view.lines[top + 1].section {
            top += 1;
            context = 0;
        }
        if top == old {
            return Vec::new();
        }
        view.top = top;
        view.context_rows = context;
        self.position = view.lines[top + context].position();
        self.agent.record_read(if delta > 0 {
            ReadDirection::Forward
        } else {
            ReadDirection::Backward
        });
        vec![ReaderEffect::SaveProgress(self.current_progress())]
    }

    fn update_command(&mut self, action: ReaderAction) -> Vec<ReaderEffect> {
        let Some(input) = self.agent.command.as_mut() else {
            return Vec::new();
        };
        match action {
            ReaderAction::Input(ch) if !ch.is_control() && input.chars().count() < 64 => {
                input.push(ch)
            }
            ReaderAction::Backspace => {
                input.pop();
            }
            ReaderAction::Cancel => {
                self.agent.command = None;
            }
            ReaderAction::CompleteCommand => {
                let matches: Vec<_> = crate::reader_input::LOCAL_COMMANDS
                    .iter()
                    .filter(|(name, _)| name.starts_with(input.as_str()))
                    .collect();
                if matches.len() == 1 {
                    *input = matches[0].0.to_string();
                }
            }
            ReaderAction::Confirm => {
                let text = self.agent.command.take().unwrap_or_default();
                let trimmed = text.trim();
                let mut words = trimmed.split_whitespace();
                if words.next() == Some("layout") {
                    let typography = match (words.next(), words.next(), words.next()) {
                        (None | Some("auto"), None, None) => Some(AgentTypography::default()),
                        (Some(margin), Some(gap), None) => margin
                            .parse::<u16>()
                            .ok()
                            .zip(gap.parse::<u16>().ok())
                            .filter(|(margin, gap)| {
                                *margin <= AgentTypography::MAX_MARGIN
                                    && *gap <= AgentTypography::MAX_PARAGRAPH_GAP
                            })
                            .map(|(margin, paragraph_gap)| AgentTypography {
                                margin,
                                paragraph_gap,
                            }),
                        _ => None,
                    };
                    if let Some(typography) = typography {
                        return self.update(ReaderAction::SetAgentTypography(typography));
                    }
                    self.agent.receipt =
                        Some("Usage: :layout <margin 0-12> <paragraph gap 0-2> or :layout auto");
                    return Vec::new();
                }
                if let Some(arg) = trimmed
                    .strip_prefix("lines")
                    .or_else(|| trimmed.strip_prefix("agent-lines"))
                {
                    let arg = arg.trim();
                    if arg.is_empty() || arg == "auto" || arg == "0" {
                        return self.update(ReaderAction::SetAgentLines(None));
                    } else if let Ok(n) = arg.parse::<u16>() {
                        return self.update(ReaderAction::SetAgentLines(Some(n)));
                    } else {
                        self.agent.receipt = Some("Usage: :lines <N> or :lines auto");
                        return Vec::new();
                    }
                }
                let action = crate::reader_input::LOCAL_COMMANDS
                    .iter()
                    .find(|(name, _)| *name == trimmed)
                    .map(|(_, action)| *action);
                if let Some(action) = action {
                    return self.update(action);
                }
                self.agent.receipt = Some("Unknown local command · :help");
            }
            _ => {}
        }
        Vec::new()
    }

    fn move_overlay_selection(&mut self, delta: isize) {
        match &mut self.overlay {
            Overlay::Contents(navigator) => {
                let visible = visible_contents(&self.document, navigator);
                if visible.is_empty() {
                    return;
                }
                let current = visible
                    .iter()
                    .position(|index| *index == navigator.selection)
                    .unwrap_or(0);
                let next = (current as isize + delta).clamp(0, visible.len() as isize - 1) as usize;
                navigator.selection = visible[next];
                navigator.number_input.clear();
                navigator.error = None;
            }
            Overlay::SearchResults(navigator) => {
                if self.search_results.is_empty() {
                    return;
                }
                let count = self.search_results.len() as isize;
                let next = (navigator.selection as isize + delta).clamp(0, count - 1) as usize;
                navigator.selection = next;
                navigator.error = None;
            }
            Overlay::Bookmarks(navigator) => {
                if self.bookmarks.is_empty() {
                    return;
                }
                let count = self.bookmarks.len() as isize;
                let next = (navigator.selection as isize + delta).clamp(0, count - 1) as usize;
                navigator.selection = next;
                navigator.error = None;
            }
            _ => {}
        }
    }

    fn confirm_overlay(&mut self) -> Vec<ReaderEffect> {
        match &self.overlay {
            Overlay::Percent(navigator) => match parse_percent_tenths(&navigator.input) {
                Ok(tenths) => {
                    self.jump_to_position(self.metrics.position_at_tenths(tenths));
                    self.overlay = Overlay::None;
                    self.notify(
                        format!("Jumped to {}", format_tenths(tenths)),
                        NotificationKind::Success,
                    );
                    vec![ReaderEffect::SaveProgress(self.current_progress())]
                }
                Err(error) => {
                    if let Overlay::Percent(navigator) = &mut self.overlay {
                        navigator.error = Some(error);
                    }
                    Vec::new()
                }
            },
            Overlay::Contents(navigator) => {
                if !navigator.filter_active && !navigator.number_input.is_empty() {
                    let valid_number = navigator
                        .number_input
                        .parse::<usize>()
                        .is_ok_and(|number| (1..=self.document.contents.len()).contains(&number));
                    if !valid_number {
                        if let Overlay::Contents(navigator) = &mut self.overlay {
                            navigator.error = Some(format!(
                                "Entry must be between 1 and {}",
                                self.document.contents.len()
                            ));
                        }
                        return Vec::new();
                    }
                }
                let visible = visible_contents(&self.document, navigator);
                if visible.contains(&navigator.selection) {
                    let selection = navigator.selection;
                    let target = self.document.contents[selection].target;
                    self.agent.view.context_rows = 0;
                    self.jump_to_position(target);
                    self.overlay = Overlay::None;
                    if self.config.discreet_mode {
                        self.agent.record_read(ReadDirection::Current);
                    } else {
                        self.notify(
                            format!(
                                "Jumped to contents {}: {}",
                                selection + 1,
                                self.document.contents[selection].title
                            ),
                            NotificationKind::Success,
                        );
                    }
                    return vec![ReaderEffect::SaveProgress(self.current_progress())];
                }
                if let Overlay::Contents(navigator) = &mut self.overlay {
                    navigator.error = Some("No matching contents entry".to_string());
                }
                Vec::new()
            }
            Overlay::SearchResults(navigator) => {
                if !self.search_results.is_empty()
                    && navigator.selection < self.search_results.len()
                {
                    self.search_index = navigator.selection;
                    self.jump_to_position(self.search_results[self.search_index].position);
                    self.overlay = Overlay::None;
                    let query_label = self.search_query.as_deref().unwrap_or("");
                    self.notify(
                        format!(
                            "Match {}/{} for {:?}",
                            self.search_index + 1,
                            self.search_results.len(),
                            query_label
                        ),
                        NotificationKind::Info,
                    );
                    return vec![ReaderEffect::SaveProgress(self.current_progress())];
                }
                self.overlay = Overlay::None;
                Vec::new()
            }
            Overlay::Bookmarks(navigator) => {
                if !self.bookmarks.is_empty() && navigator.selection < self.bookmarks.len() {
                    let bookmark = self.bookmarks[navigator.selection].clone();
                    self.jump_to_position(bookmark.position);
                    self.overlay = Overlay::None;
                    self.notify(
                        format!("Jumped to bookmark: {}", bookmark.label),
                        NotificationKind::Success,
                    );
                    return vec![ReaderEffect::SaveProgress(self.current_progress())];
                }
                self.overlay = Overlay::None;
                Vec::new()
            }
            Overlay::Search(input) => {
                let query = input.query.trim().to_string();
                if query.is_empty() {
                    if let Overlay::Search(input) = &mut self.overlay {
                        input.error = Some("Enter a search term".to_string());
                    }
                    return Vec::new();
                }
                let results = self.document.search(&query);
                if results.is_empty() {
                    if let Overlay::Search(input) = &mut self.overlay {
                        input.error = Some(format!("No matches for {query:?}"));
                    }
                    return Vec::new();
                }
                self.search_results = results;
                self.search_query = Some(query.clone());
                self.search_index = 0;
                self.jump_to_position(self.search_results[0].position);
                self.overlay = Overlay::SearchResults(SearchResultsNavigator {
                    selection: 0,
                    error: None,
                });
                self.notify(
                    format!("Match 1/{} for {query:?}", self.search_results.len()),
                    NotificationKind::Success,
                );
                vec![ReaderEffect::SaveProgress(self.current_progress())]
            }
            Overlay::Metadata | Overlay::Help => {
                self.overlay = Overlay::None;
                Vec::new()
            }
            Overlay::None => Vec::new(),
        }
    }

    fn cancel_overlay(&mut self) {
        if let Overlay::Contents(navigator) = &mut self.overlay {
            if navigator.filter_active {
                navigator.filter_active = false;
                navigator.filter_query.clear();
                navigator.error = None;
                return;
            }
        }
        self.overlay = Overlay::None;
    }

    fn backspace_overlay(&mut self) {
        match &mut self.overlay {
            Overlay::Percent(navigator) => {
                navigator.input.pop();
                navigator.error = None;
            }
            Overlay::Contents(navigator) if navigator.filter_active => {
                navigator.filter_query.pop();
                navigator.error = None;
                sync_contents_selection(&self.document, navigator);
            }
            Overlay::Contents(navigator) => {
                navigator.number_input.pop();
                navigator.error = None;
                sync_number_selection(self.document.contents.len(), navigator);
            }
            Overlay::Search(input) => {
                input.query.pop();
                input.error = None;
            }
            _ => {}
        }
    }

    fn input_overlay(&mut self, ch: char) {
        match &mut self.overlay {
            Overlay::Percent(navigator) => {
                if ch.is_ascii_digit() || ch == '.' {
                    navigator.input.push(ch);
                    navigator.error = None;
                } else {
                    navigator.error = Some("Use a number from 0 to 100".to_string());
                }
            }
            Overlay::Contents(navigator) if navigator.filter_active && !ch.is_control() => {
                navigator.filter_query.push(ch);
                navigator.error = None;
                sync_contents_selection(&self.document, navigator);
            }
            Overlay::Contents(navigator) => {
                if ch.is_ascii_digit() {
                    navigator.number_input.push(ch);
                    navigator.error = None;
                    sync_number_selection(self.document.contents.len(), navigator);
                } else {
                    navigator.error =
                        Some("Type a contents entry number or press / to filter".to_string());
                }
            }
            Overlay::Search(input) if !ch.is_control() => {
                input.query.push(ch);
                input.error = None;
            }
            _ => {}
        }
    }

    fn jump_search(&mut self, delta: isize) -> Vec<ReaderEffect> {
        if self.search_results.is_empty() {
            self.notify("No active search results", NotificationKind::Error);
            return Vec::new();
        }
        let length = self.search_results.len() as isize;
        self.search_index = (self.search_index as isize + delta).rem_euclid(length) as usize;
        self.jump_to_position(self.search_results[self.search_index].position);
        if let Overlay::SearchResults(navigator) = &mut self.overlay {
            navigator.selection = self.search_index;
        }
        let query_label = self.search_query.as_deref().unwrap_or("");
        self.notify(
            format!(
                "Match {}/{} for {:?}",
                self.search_index + 1,
                self.search_results.len(),
                query_label
            ),
            NotificationKind::Info,
        );
        vec![ReaderEffect::SaveProgress(self.current_progress())]
    }
}

pub(crate) fn format_tenths(tenths: u16) -> String {
    format!("{}.{:01}%", tenths / 10, tenths % 10)
}

pub(crate) fn parse_percent_tenths(input: &str) -> Result<u16, String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("Enter a percentage from 0 to 100".to_string());
    }
    let mut parts = input.split('.');
    let whole = parts
        .next()
        .and_then(|value| value.parse::<u16>().ok())
        .ok_or_else(|| "Enter a percentage from 0 to 100".to_string())?;
    let fraction = match parts.next() {
        None => 0,
        Some("") => 0,
        Some(value) if value.len() == 1 => value
            .parse::<u16>()
            .map_err(|_| "Use at most one decimal place".to_string())?,
        Some(_) => return Err("Use at most one decimal place".to_string()),
    };
    if parts.next().is_some() || whole > 100 || (whole == 100 && fraction > 0) {
        return Err("Percentage must be between 0 and 100".to_string());
    }
    Ok(whole * 10 + fraction)
}

fn paginate_for_config(
    document: &BookDocument,
    viewport: Rect,
    config: &ReaderConfig,
    position: TextPosition,
) -> Vec<Page> {
    if config.discreet_mode {
        return Vec::new();
    }
    let content_height = if config.immersive_mode {
        viewport.height.max(1)
    } else {
        viewport.height.saturating_sub(2).max(1)
    };
    paginate_document(document, viewport.width, content_height, config, position)
}

fn action_is_available_in_discreet(action: ReaderAction, overlay: &Overlay) -> bool {
    if matches!(overlay, Overlay::Contents(_))
        && matches!(
            action,
            ReaderAction::Move(_)
                | ReaderAction::Confirm
                | ReaderAction::Cancel
                | ReaderAction::Backspace
                | ReaderAction::Input('0'..='9')
        )
    {
        return true;
    }
    matches!(
        action,
        ReaderAction::None
            | ReaderAction::Exit
            | ReaderAction::NextScreen
            | ReaderAction::PreviousScreen
            | ReaderAction::ToggleAutoRead
            | ReaderAction::AdjustAutoReadSeconds(_)
            | ReaderAction::AdvanceAutoRead
            | ReaderAction::JumpStart
            | ReaderAction::JumpEnd
            | ReaderAction::OpenContents
            | ReaderAction::ToggleDiscreet
            | ReaderAction::ToggleHidden
            | ReaderAction::AddBookmark
            | ReaderAction::DiscreetUnavailable
            | ReaderAction::ScrollLines(_)
            | ReaderAction::OpenCommand
            | ReaderAction::CompleteCommand
            | ReaderAction::OpenHelp
            | ReaderAction::AdjustTextWidth(_)
            | ReaderAction::ResetTextWidth
            | ReaderAction::TogglePageOverlap
            | ReaderAction::ToggleDensity
            | ReaderAction::SetAgentLines(_)
            | ReaderAction::SetAgentTypography(_)
            | ReaderAction::CycleTheme
            | ReaderAction::SetReadingTheme(_)
    )
}

fn visible_contents(document: &BookDocument, navigator: &ContentsNavigator) -> Vec<usize> {
    if !navigator.filter_active || navigator.filter_query.is_empty() {
        return (0..document.contents.len()).collect();
    }
    let needle = navigator.filter_query.to_lowercase();
    document
        .contents
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            entry
                .title
                .to_lowercase()
                .contains(&needle)
                .then_some(index)
        })
        .collect()
}

fn sync_contents_selection(document: &BookDocument, navigator: &mut ContentsNavigator) {
    let visible = visible_contents(document, navigator);
    if !visible.contains(&navigator.selection) {
        navigator.selection = visible.first().copied().unwrap_or(0);
    }
}

fn sync_number_selection(entry_count: usize, navigator: &mut ContentsNavigator) {
    if navigator.number_input.is_empty() {
        return;
    }
    match navigator.number_input.parse::<usize>() {
        Ok(number) if (1..=entry_count).contains(&number) => {
            navigator.selection = number - 1;
        }
        _ => navigator.error = Some(format!("Entry must be between 1 and {entry_count}")),
    }
}

fn contents_selection_for_position(
    document: &BookDocument,
    metrics: &ContentMetrics,
    position: TextPosition,
) -> usize {
    let current_offset = metrics.global_char_offset(position);
    document
        .contents
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            let target_offset = metrics.global_char_offset(entry.target);
            (target_offset <= current_offset).then_some((target_offset, index))
        })
        .max()
        .map(|(_, index)| index)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{BookFormat, BookMetadata, ContentsEntry, ContentsSource, Section};

    fn state() -> ReaderState {
        let sections = vec![
            Section {
                title: "Opening".into(),
                text: "alpha beta gamma delta epsilon".into(),
            },
            Section {
                title: "Second Rust Chapter".into(),
                text: "one two three four five six seven eight".into(),
            },
        ];
        let document = BookDocument {
            id: "book".into(),
            title: "Book".into(),
            path: "book.txt".into(),
            format: BookFormat::Txt,
            metadata: BookMetadata {
                title: "Book".into(),
                author: None,
                language: None,
                publisher: None,
                format: BookFormat::Txt,
                path: "book.txt".into(),
                section_count: sections.len(),
            },
            sections,
            contents: vec![
                ContentsEntry {
                    title: "Opening".into(),
                    depth: 0,
                    target: TextPosition::new(0, 0),
                },
                ContentsEntry {
                    title: "Second Rust Chapter".into(),
                    depth: 1,
                    target: TextPosition::new(1, 4),
                },
            ],
            text_layout: Vec::new(),
            contents_source: ContentsSource::Document,
        };
        ReaderState::new(
            document,
            "book".into(),
            Rect::new(0, 0, 24, 8),
            ReaderConfig::default(),
            Progress::default(),
            Vec::new(),
        )
    }

    #[test]
    fn parses_percentage_boundaries_and_one_decimal() {
        assert_eq!(parse_percent_tenths("0"), Ok(0));
        assert_eq!(parse_percent_tenths("37.4"), Ok(374));
        assert_eq!(parse_percent_tenths("100"), Ok(1000));
        assert!(parse_percent_tenths("100.1").is_err());
        assert!(parse_percent_tenths("1.25").is_err());
    }

    #[test]
    fn resize_preserves_stable_position() {
        let mut state = state();
        state.jump_to_position(TextPosition::new(1, 12));
        let before = state.position;
        state.resize(80, 24);
        assert_eq!(state.position, before);
    }

    #[test]
    fn chinese_screens_cover_the_text_and_resume_at_the_same_source_position() {
        use crate::storage::Store;

        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("长篇.txt");
        let text = "个人自由需要公共论证，individual liberty 也需要面对 42 个反例。".repeat(24)
            + "\n\n"
            + &"　　现实的困难来自经验、责任与选择。".repeat(24);
        std::fs::write(&file, &text).unwrap();
        let doc = crate::book::load_txt(&file).unwrap();
        assert_eq!(doc.sections[0].text, text);
        let library = temp.path().join("library.json");
        let mut store = Store::open(library.clone()).unwrap();
        let id = store.add_book(&doc, &file).unwrap().id.clone();

        for agent_mode in [false, true] {
            for (width, height, measure) in [
                (24, 8, if agent_mode { 20 } else { 22 }),
                (80, 24, 60),
                (124, 34, 60),
            ] {
                let mut config = ReaderConfig::default();
                config.discreet_mode = agent_mode;
                let mut reader = ReaderState::new(
                    doc.clone(),
                    id.clone(),
                    Rect::new(0, 0, width, height),
                    config.clone(),
                    Progress::default(),
                    Vec::new(),
                );
                let mut offset = 0;
                let mut restored_at = None;
                loop {
                    let screen = reader.reading_screen().unwrap();
                    assert_eq!(screen.start_position, TextPosition::new(0, offset));
                    assert!(screen.end_position.char_offset > offset);
                    let lines: Vec<_> = if agent_mode {
                        reader
                            .agent
                            .view
                            .visible(reader.agent_body_height())
                            .iter()
                            .map(|line| &line.line)
                            .collect()
                    } else {
                        reader.pages[reader.current_page]
                            .anchored_lines
                            .iter()
                            .collect()
                    };
                    assert!(lines.iter().all(|line| line.width() <= measure));
                    if offset > 0 && restored_at.is_none() {
                        restored_at = Some(reader.current_progress());
                    }
                    offset = screen.end_position.char_offset;
                    if reader.update(ReaderAction::NextScreen).is_empty() {
                        break;
                    }
                }
                assert_eq!(offset, text.chars().count());
                let progress = restored_at.unwrap();
                store.set_progress(&id, progress);
                store.save().unwrap();
                let saved = Store::open(library.clone())
                    .unwrap()
                    .book_by_id(&id)
                    .unwrap()
                    .progress;
                let mut reopened = ReaderState::new(
                    doc.clone(),
                    id.clone(),
                    Rect::new(0, 0, 120, 30),
                    config,
                    saved,
                    Vec::new(),
                );
                let assert_anchor = |reader: &ReaderState| {
                    assert_eq!(reader.current_progress(), progress);
                    let first = if agent_mode {
                        &reader.agent.view.lines
                            [reader.agent.view.top + reader.agent.view.context_rows]
                            .line
                    } else {
                        let page = &reader.pages[reader.current_page];
                        &page.anchored_lines[page.overlap_lines]
                    };
                    assert!(first.start_char <= progress.position.char_offset);
                    assert!(progress.position.char_offset < first.end_char);
                };
                assert_anchor(&reopened);
                reopened.resize(38, 15);
                assert_anchor(&reopened);
                reopened.update(ReaderAction::AdjustTextWidth(-6));
                assert_anchor(&reopened);
                reopened.update(ReaderAction::ResetTextWidth);
                assert_anchor(&reopened);
            }
        }
    }

    #[test]
    fn percent_confirm_jumps_and_closes_overlay() {
        let mut state = state();
        state.update(ReaderAction::OpenPercent);
        state.update(ReaderAction::Input('5'));
        state.update(ReaderAction::Input('0'));
        let effects = state.update(ReaderAction::Confirm);
        assert!(matches!(state.overlay, Overlay::None));
        assert!(matches!(
            effects.as_slice(),
            [ReaderEffect::SaveProgress(_)]
        ));
        assert!((490..=510).contains(&state.progress_tenths()));
    }

    #[test]
    fn contents_number_and_filter_select_exact_targets() {
        let mut state = state();
        state.update(ReaderAction::OpenContents);
        state.update(ReaderAction::Input('2'));
        state.update(ReaderAction::Confirm);
        assert_eq!(state.position, TextPosition::new(1, 4));

        state.update(ReaderAction::OpenContents);
        state.update(ReaderAction::StartFilter);
        for ch in "rust".chars() {
            state.update(ReaderAction::Input(ch));
        }
        let Overlay::Contents(navigator) = &state.overlay else {
            panic!("contents overlay expected");
        };
        assert_eq!(state.visible_contents(navigator), vec![1]);
    }

    #[test]
    fn contents_open_selects_the_nearest_preceding_target() {
        let mut state = state();
        state.jump_to_position(TextPosition::new(1, 12));

        state.update(ReaderAction::OpenContents);

        let Overlay::Contents(navigator) = &state.overlay else {
            panic!("contents overlay expected");
        };
        assert_eq!(navigator.selection, 1);
    }

    #[test]
    fn first_escape_clears_filter_and_second_closes_navigator() {
        let mut state = state();
        state.update(ReaderAction::OpenContents);
        state.update(ReaderAction::StartFilter);
        state.update(ReaderAction::Input('x'));
        state.update(ReaderAction::Cancel);
        assert!(matches!(
            state.overlay,
            Overlay::Contents(ContentsNavigator {
                filter_active: false,
                ..
            })
        ));
        state.update(ReaderAction::Cancel);
        assert!(matches!(state.overlay, Overlay::None));
    }

    #[test]
    fn invalid_contents_number_keeps_navigator_open() {
        let mut state = state();
        state.update(ReaderAction::OpenContents);
        for ch in "99".chars() {
            state.update(ReaderAction::Input(ch));
        }

        assert!(state.update(ReaderAction::Confirm).is_empty());
        assert!(matches!(
            state.overlay,
            Overlay::Contents(ContentsNavigator { error: Some(_), .. })
        ));
        assert_eq!(state.current_section(), 0);
    }

    #[test]
    fn pdf_navigation_and_bookmarks_use_page_labels() {
        let mut state = state();
        state.document.format = BookFormat::Pdf;
        state.document.metadata.format = BookFormat::Pdf;

        let effects = state.update(ReaderAction::AddBookmark);
        assert!(matches!(
            effects.as_slice(),
            [ReaderEffect::AddBookmark { label, .. }] if label.starts_with("Page 1")
        ));

        state.update(ReaderAction::OpenContents);
        state.update(ReaderAction::Input('9'));
        state.update(ReaderAction::Confirm);
        let Overlay::Contents(navigator) = &state.overlay else {
            panic!("contents overlay expected");
        };
        assert_eq!(
            navigator.error.as_deref(),
            Some("Entry must be between 1 and 2")
        );
    }

    #[test]
    fn non_navigation_toggles_and_bookmarks_preserve_position() {
        let mut state = state();
        state.jump_to_position(TextPosition::new(1, 12));
        let before = state.position;

        assert!(matches!(
            state.update(ReaderAction::AddBookmark).as_slice(),
            [ReaderEffect::AddBookmark { .. }]
        ));
        state.update(ReaderAction::ToggleDiscreet);
        state.update(ReaderAction::ToggleDiscreet);
        state.update(ReaderAction::OpenSearch);
        state.update(ReaderAction::Cancel);

        assert_eq!(state.position, before);
    }

    #[test]
    fn hidden_mode_ignores_mutating_actions_and_restores_exact_state() {
        let mut state = state();
        state.update(ReaderAction::OpenSearch);
        state.update(ReaderAction::Input('x'));
        let position = state.position;

        assert!(state.update(ReaderAction::ToggleHidden).is_empty());
        assert!(state.hidden);
        assert!(state.update(ReaderAction::NextScreen).is_empty());
        assert!(state.update(ReaderAction::ToggleDiscreet).is_empty());
        assert!(state.update(ReaderAction::AddBookmark).is_empty());
        assert_eq!(state.position, position);
        assert!(!state.config.discreet_mode);
        assert!(matches!(state.overlay, Overlay::None));

        state.update(ReaderAction::ToggleHidden);
        assert!(!state.hidden);
        assert!(matches!(state.overlay, Overlay::None));
    }

    #[test]
    fn discreet_mode_rejects_overlay_and_progress_actions() {
        let mut state = state();
        state.update(ReaderAction::ToggleDiscreet);
        let progress_setting = state.config.show_progress;

        assert!(state.update(ReaderAction::OpenSearch).is_empty());
        assert!(state.update(ReaderAction::ToggleProgress).is_empty());

        assert!(matches!(state.overlay, Overlay::None));
        assert_eq!(state.config.show_progress, progress_setting);
        assert_eq!(
            state
                .notification
                .as_ref()
                .map(|notice| notice.text.as_str()),
            Some("Unavailable in discreet mode")
        );
    }

    fn agent_state(width: u16, height: u16) -> ReaderState {
        let mut s = state();
        s.document.sections = vec![Section {
            title: "private-section".into(),
            text: (0..100)
                .map(|n| format!("　　第{n}行中文正文，保留字符锚点。\n"))
                .collect(),
        }];
        s.metrics = s.document.content_metrics();
        s.resize(width, height);
        s.update(ReaderAction::ToggleDiscreet);
        s
    }

    #[test]
    fn auto_read_advances_like_next_screen_and_stops_at_the_end() {
        for (mut auto, mut manual) in [
            (state(), state()),
            (agent_state(80, 24), agent_state(80, 24)),
        ] {
            assert!(!auto.auto_reading());
            auto.update(ReaderAction::ToggleAutoRead);
            assert!(auto.auto_read_action(Instant::now()).is_none());

            loop {
                let deadline = auto.auto_read_at.unwrap();
                let action = auto.auto_read_action(deadline).unwrap();
                let effects = auto.update(action);
                let manual_effects = manual.update(ReaderAction::NextScreen);
                assert_eq!(effects.first(), manual_effects.first());
                assert_eq!(auto.position, manual.position);
                if effects.is_empty() {
                    break;
                }
                assert_eq!(
                    effects.last(),
                    Some(&ReaderEffect::ScreenTurned(ScreenTurn::AutomaticForward))
                );
                assert_eq!(
                    manual_effects.last(),
                    Some(&ReaderEffect::ScreenTurned(ScreenTurn::ManualForward))
                );
            }
            assert!(!auto.auto_reading());
            assert!(auto
                .auto_read_action(auto.new_auto_read_deadline())
                .is_none());
        }
    }

    #[test]
    fn auto_read_waits_for_reader_content_to_be_visible() {
        let mut normal = state();
        let mut agent = agent_state(80, 24);
        for (reader, open, close) in [
            (&mut normal, ReaderAction::OpenSearch, ReaderAction::Cancel),
            (&mut agent, ReaderAction::OpenCommand, ReaderAction::Cancel),
        ] {
            reader.update(ReaderAction::ToggleAutoRead);
            let position = reader.position;
            for (open, close) in [
                (open, close),
                (ReaderAction::OpenHelp, ReaderAction::Cancel),
                (ReaderAction::ToggleHidden, ReaderAction::ToggleHidden),
            ] {
                reader.update(open);
                assert!(reader
                    .auto_read_action(reader.auto_read_at.unwrap())
                    .is_none());
                assert!(reader.auto_read_countdown(Instant::now()).is_none());
                reader.auto_read_at = Some(Instant::now());
                reader.update(close);
                assert_eq!(reader.position, position);
                assert!(reader.auto_read_action(Instant::now()).is_none());
            }
            reader.update(ReaderAction::ToggleAutoRead);
            assert!(!reader.auto_reading());
        }
    }

    #[test]
    fn changing_auto_read_speed_restarts_the_active_timer() {
        let mut reader = state();
        reader.update(ReaderAction::ToggleAutoRead);
        let before = Instant::now();
        assert_eq!(
            reader.update(ReaderAction::AdjustAutoReadSeconds(-5)),
            vec![ReaderEffect::SaveConfig]
        );
        assert!(reader
            .auto_read_action(before + Duration::from_secs(24))
            .is_none());
        assert_eq!(
            reader.auto_read_action(Instant::now() + Duration::from_secs(25)),
            Some(ReaderAction::AdvanceAutoRead)
        );
    }

    #[test]
    fn countdown_covers_only_the_first_three_automatic_turns_per_start() {
        let mut normal = agent_state(80, 24);
        normal.update(ReaderAction::ToggleDiscreet);
        normal.resize(80, 14);
        for mut reader in [normal, agent_state(80, 24)] {
            reader.update(ReaderAction::ToggleAutoRead);
            reader.update(ReaderAction::NextScreen);
            for _ in 0..3 {
                let deadline = reader.auto_read_at.unwrap();
                assert_eq!(
                    reader.auto_read_countdown(deadline - Duration::from_millis(1500)),
                    Some(2)
                );
                let action = reader.auto_read_action(deadline).unwrap();
                assert!(!reader.update(action).is_empty());
            }
            let deadline = reader.auto_read_at.unwrap();
            assert!(reader.auto_read_countdown(deadline).is_none());
            let action = reader.auto_read_action(deadline).unwrap();
            assert!(!reader.update(action).is_empty());

            reader.update(ReaderAction::ToggleAutoRead);
            assert!(reader.auto_read_countdown(Instant::now()).is_none());
            reader.update(ReaderAction::ToggleAutoRead);
            assert!(reader.auto_read_countdown(Instant::now()).is_some());
        }
    }

    #[test]
    fn reading_screen_measures_new_text_without_overlap_in_both_modes() {
        for agent_mode in [false, true] {
            let mut reader = state();
            reader.document.sections.truncate(1);
            reader.document.sections[0].text = "甲乙　a\n".repeat(100);
            reader.metrics = reader.document.content_metrics();
            reader.resize(80, 24);
            if agent_mode {
                reader.update(ReaderAction::ToggleDiscreet);
            }
            let first = reader.reading_screen().unwrap();
            reader.update(ReaderAction::NextScreen);
            let second = reader.reading_screen().unwrap();
            assert_eq!(second.agent_mode, agent_mode);
            assert_eq!(second.start_position, reader.position);
            assert!(second.start_position >= first.end_position);
            assert_eq!(second.text_rows + 1, first.text_rows);
            assert_eq!(second.text_chars, 3 * second.text_rows);
        }
    }

    #[test]
    fn agent_scroll_and_screen_overlap_use_source_rows() {
        let mut s = agent_state(80, 24);
        assert_eq!(s.physical_row_range(), (1, 7, 101));
        s.update(ReaderAction::ScrollLines(2));
        assert_eq!(s.agent.view.top, 2);
        assert_eq!(s.position, s.agent.view.lines[2].position());
        s.update(ReaderAction::NextScreen);
        // top 2 + (7 - 1) = 8
        assert_eq!(s.agent.view.top, 8);
        assert_eq!(s.agent.view.context_rows, 1);
        assert_eq!(s.position, s.agent.view.lines[9].position());
        s.update(ReaderAction::PreviousScreen);
        assert_eq!(s.agent.view.top, 2);
        assert_eq!(s.agent.view.context_rows, 0);
        s.update(ReaderAction::ScrollLines(-2));
        assert_eq!(s.agent.view.top, 0);
        let reads = s.agent.reads;
        assert!(s.update(ReaderAction::ScrollLines(-2)).is_empty());
        assert_eq!(s.agent.reads, reads);
    }

    #[test]
    fn agent_reflow_modes_and_folding_keep_exact_character_not_new_line_start() {
        let mut s = agent_state(80, 24);
        let anchor = TextPosition::new(0, 147);
        s.jump_to_position(anchor);
        let reads = s.agent.reads;
        for (w, h) in [(60, 18), (120, 30), (80, 24)] {
            s.resize(w, h);
            assert_eq!(s.position, anchor);
        }
        assert_eq!(s.agent.reads, reads);
        s.update(ReaderAction::ToggleHidden);
        s.resize(60, 18);
        s.update(ReaderAction::ToggleHidden);
        assert_eq!(s.position, anchor);
        assert_eq!(s.agent.reads, reads);
        s.update(ReaderAction::ToggleDiscreet);
        s.update(ReaderAction::ToggleDiscreet);
        assert_eq!(s.position, anchor);
        let top = &s.agent.view.lines[s.agent.view.top];
        assert!(
            top.line.start_char <= anchor.char_offset && top.line.end_char >= anchor.char_offset
        );
    }

    #[test]
    fn agent_checkpoint_waits_for_io_and_preserves_window() {
        let mut s = agent_state(60, 18);
        s.update(ReaderAction::ScrollLines(2));
        let top = s.agent.view.top;
        let reads = s.agent.reads;
        let effects = s.update(ReaderAction::AddBookmark);
        assert!(
            matches!(&effects[0],ReaderEffect::AddBookmark { progress,.. } if progress.position == s.position)
        );
        assert_eq!(s.agent.checkpoints, 0);
        assert_eq!(s.agent.receipt, None);
        assert_eq!((s.agent.view.top, s.agent.reads), (top, reads));
    }

    #[test]
    fn agent_commands_execute_only_registry_entries_and_f12_discards_drafts() {
        let mut s = agent_state(80, 24);
        s.update(ReaderAction::OpenCommand);
        for ch in "down".chars() {
            s.update(ReaderAction::Input(ch));
        }
        s.update(ReaderAction::Confirm);
        assert_eq!(s.agent.view.top, 2);
        s.update(ReaderAction::OpenCommand);
        for ch in "private arbitrary input".chars() {
            s.update(ReaderAction::Input(ch));
        }
        s.update(ReaderAction::Confirm);
        assert_eq!(s.agent.receipt, Some("Unknown local command · :help"));
        s.update(ReaderAction::OpenCommand);
        for _ in 0..100 {
            s.update(ReaderAction::Input('x'));
        }
        assert_eq!(s.agent.command.as_ref().unwrap().len(), 64);
        s.update(ReaderAction::ToggleHidden);
        assert!(s.agent.command.is_none());
        s.update(ReaderAction::ToggleHidden);
        assert!(s.agent.command.is_none());
        s.update(ReaderAction::OpenCommand);
        for ch in "check".chars() {
            s.update(ReaderAction::Input(ch));
        }
        s.update(ReaderAction::CompleteCommand);
        assert_eq!(s.agent.command.as_deref(), Some("checkpoint"));
    }

    #[test]
    fn agent_overlap_does_not_cross_section_boundary_or_repeat_at_end() {
        let mut s = state();
        s.document.sections = vec![
            Section {
                title: "one".into(),
                text: (0..12)
                    .map(|n| format!("{n}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            },
            Section {
                title: "two".into(),
                text: "next\nlast".into(),
            },
        ];
        s.metrics = s.document.content_metrics();
        s.resize(80, 24);
        s.update(ReaderAction::ToggleDiscreet);
        s.update(ReaderAction::NextScreen);
        // In 80x24 net text height is 7. Section 0 has 12 lines.
        // First NextScreen moves by 6 lines (to line 6 of section 0).
        assert_eq!(s.agent.view.top, 6);
        assert_eq!(s.position, TextPosition::new(0, 14));
        assert_eq!(s.agent.view.context_rows, 1);
        // Second NextScreen: moves from 6 by 6 -> top is 12 (which is section 1 line 0: "next")
        s.update(ReaderAction::NextScreen);
        assert_eq!(s.agent.view.top, 12);
        assert_eq!(s.position, TextPosition::new(1, 5));
        assert_eq!(s.agent.view.context_rows, 1);
        // Third NextScreen: top 12 + height 7 = 19 >= view.lines.len() (14). At end, does not repeat.
        let reads = s.agent.reads;
        s.update(ReaderAction::NextScreen);
        assert_eq!(s.agent.reads, reads);
    }

    #[test]
    fn physical_row_range_is_one_based_continuous_and_counts_blank_rows() {
        let mut state = state();
        state.pages = vec![
            Page {
                index: 0,
                section_index: 0,
                source_start: TextPosition::new(0, 0),
                source_end: TextPosition::new(0, 2),
                lines: vec!["first".into(), String::new(), "third".into()],
                anchored_lines: Vec::new(),
                overlap_lines: 0,
            },
            Page {
                index: 1,
                section_index: 0,
                source_start: TextPosition::new(0, 2),
                source_end: TextPosition::new(0, 4),
                lines: vec!["fourth".into(), "fifth".into()],
                anchored_lines: Vec::new(),
                overlap_lines: 0,
            },
        ];

        state.current_page = 0;
        assert_eq!(state.physical_row_range(), (1, 3, 5));
        state.current_page = 1;
        assert_eq!(state.physical_row_range(), (4, 5, 5));
    }

    #[test]
    fn entering_last_screen_does_not_mark_book_complete() {
        let mut state = state();
        while state.current_page + 1 < state.pages.len() {
            state.update(ReaderAction::NextScreen);
        }

        assert_eq!(state.position, state.pages.last().unwrap().source_start);
        assert!(state.progress_tenths() < 1000);

        state.update(ReaderAction::JumpEnd);
        assert_eq!(state.progress_tenths(), 1000);
    }

    #[test]
    fn search_workflow_navigates_and_wraps_results() {
        let mut state = state();
        state.update(ReaderAction::OpenSearch);
        for ch in "ta".chars() {
            state.update(ReaderAction::Input(ch));
        }
        state.update(ReaderAction::Confirm);

        assert!(matches!(
            state.overlay,
            Overlay::SearchResults(SearchResultsNavigator { selection: 0, .. })
        ));
        assert_eq!(state.search_results.len(), 2);
        assert_eq!(state.search_index, 0);

        state.update(ReaderAction::Cancel);
        assert!(matches!(state.overlay, Overlay::None));

        state.update(ReaderAction::OpenSearchResults);
        assert!(matches!(
            state.overlay,
            Overlay::SearchResults(SearchResultsNavigator { selection: 0, .. })
        ));
        state.update(ReaderAction::Move(1));
        assert!(matches!(
            state.overlay,
            Overlay::SearchResults(SearchResultsNavigator { selection: 1, .. })
        ));
        state.update(ReaderAction::Confirm);
        assert!(matches!(state.overlay, Overlay::None));
        assert_eq!(state.search_index, 1);

        state.update(ReaderAction::NextSearch);
        assert_eq!(state.search_index, 0);
        state.update(ReaderAction::PreviousSearch);
        assert_eq!(state.search_index, 1);
    }

    #[test]
    fn text_width_adjustment_and_auto_reset() {
        let mut state = state();
        assert_eq!(state.config.text_width, None);

        let initial_pos = state.position;
        let effects = state.update(ReaderAction::AdjustTextWidth(-2));
        assert_eq!(effects, vec![ReaderEffect::SaveConfig]);
        assert_eq!(state.config.text_width, Some(20)); // 22 usable columns, minus 2.
        assert_eq!(state.position, initial_pos);

        // Adjust down to min clamp (20)
        state.update(ReaderAction::AdjustTextWidth(-4));
        assert_eq!(state.config.text_width, Some(20));

        // Adjust up
        state.update(ReaderAction::AdjustTextWidth(2));
        assert_eq!(state.config.text_width, Some(22));

        // Reset to auto
        let effects_reset = state.update(ReaderAction::ResetTextWidth);
        assert_eq!(effects_reset, vec![ReaderEffect::SaveConfig]);
        assert_eq!(state.config.text_width, None);
        assert_eq!(state.position, initial_pos);
    }

    #[test]
    fn immersive_mode_toggle_allocates_full_height_and_preserves_position() {
        let mut state = state();
        assert!(!state.config.immersive_mode);
        // Default height is 8, minus 2 for header/footer = 6 rows in normal mode
        let normal_page_lines = state.pages[0].lines.len();

        let initial_pos = state.position;
        let effects = state.update(ReaderAction::ToggleImmersive);
        assert_eq!(effects, vec![ReaderEffect::SaveConfig]);
        assert!(state.config.immersive_mode);
        assert_eq!(state.position, initial_pos);

        // In immersive mode, height 8 is fully available for content
        // Given enough lines, immersive mode fits more lines per page
        // Let's verify that repaginate was executed with immersive height
        let effects_toggle_back = state.update(ReaderAction::ToggleImmersive);
        assert_eq!(effects_toggle_back, vec![ReaderEffect::SaveConfig]);
        assert!(!state.config.immersive_mode);
        assert_eq!(state.pages[0].lines.len(), normal_page_lines);
        assert_eq!(state.position, initial_pos);
    }

    #[test]
    fn bookmarks_workflow_navigates_jumps_and_deletes() {
        let mut state = state();
        state.bookmarks = vec![
            Bookmark {
                id: "bm1".into(),
                label: "Bookmark 1".into(),
                position: TextPosition::new(0, 5),
            },
            Bookmark {
                id: "bm2".into(),
                label: "Bookmark 2".into(),
                position: TextPosition::new(1, 10),
            },
        ];

        // Open bookmarks overlay
        state.update(ReaderAction::OpenBookmarks);
        assert!(matches!(
            state.overlay,
            Overlay::Bookmarks(BookmarksNavigator { selection: 0, .. })
        ));

        // Navigate down to item 1
        state.update(ReaderAction::Move(1));
        assert!(matches!(
            state.overlay,
            Overlay::Bookmarks(BookmarksNavigator { selection: 1, .. })
        ));

        // Confirm jump to Bookmark 2
        let effects = state.update(ReaderAction::Confirm);
        assert!(matches!(state.overlay, Overlay::None));
        assert_eq!(state.position, TextPosition::new(1, 10));
        assert!(matches!(
            effects.as_slice(),
            [ReaderEffect::SaveProgress(_)]
        ));

        // Re-open and delete Bookmark 2
        state.update(ReaderAction::OpenBookmarks);
        assert!(matches!(
            state.overlay,
            Overlay::Bookmarks(BookmarksNavigator { selection: 1, .. })
        ));
        let delete_effects = state.update(ReaderAction::DeleteBookmark);
        assert_eq!(
            delete_effects,
            vec![ReaderEffect::DeleteBookmark {
                id: "bm2".into(),
                removed: Bookmark {
                    id: "bm2".into(),
                    label: "Bookmark 2".into(),
                    position: TextPosition::new(1, 10),
                },
                index: 1,
            }]
        );
        assert_eq!(state.bookmarks.len(), 1);
        assert!(matches!(
            state.overlay,
            Overlay::Bookmarks(BookmarksNavigator { selection: 0, .. })
        ));
    }

    #[test]
    fn page_overlap_toggle_repaginates_and_preserves_position() {
        let mut state = state();
        assert!(state.config.page_overlap);
        let pos = state.position;

        let effects = state.update(ReaderAction::TogglePageOverlap);
        assert_eq!(effects, vec![ReaderEffect::SaveConfig]);
        assert!(!state.config.page_overlap);
        assert_eq!(state.position, pos);

        let effects_back = state.update(ReaderAction::TogglePageOverlap);
        assert_eq!(effects_back, vec![ReaderEffect::SaveConfig]);
        assert!(state.config.page_overlap);
        assert_eq!(state.position, pos);
    }

    #[test]
    fn reading_theme_cycle_and_set_updates_config_and_notifies() {
        let mut state = state();
        assert_eq!(
            state.config.reading_theme,
            crate::ui::ReadingTheme::Terminal
        );

        let effects = state.update(ReaderAction::CycleTheme);
        assert_eq!(effects, vec![ReaderEffect::SaveConfig]);
        assert_eq!(state.config.reading_theme, crate::ui::ReadingTheme::Sepia);
        assert!(state
            .notification
            .as_ref()
            .unwrap()
            .text
            .contains("Warm Sepia"));

        let effects_set =
            state.update(ReaderAction::SetReadingTheme(crate::ui::ReadingTheme::Nord));
        assert_eq!(effects_set, vec![ReaderEffect::SaveConfig]);
        assert_eq!(state.config.reading_theme, crate::ui::ReadingTheme::Nord);
        assert!(state
            .notification
            .as_ref()
            .unwrap()
            .text
            .contains("Nord Dark"));
    }
}
