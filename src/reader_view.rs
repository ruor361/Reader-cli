use std::time::Instant;

use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Padding, Paragraph, Wrap};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::book::{ContentsSource, TextBlock};
use crate::discreet::{AgentLayout, AgentViewMode};
use crate::pagination::{resolved_content_width, wrap_text, AnchoredLine};
use crate::reader_input::{DISCREET_BINDINGS, LOCAL_COMMANDS, READING_BINDINGS};
use crate::reader_state::{
    format_tenths, ContentsNavigator, NotificationKind, Overlay, ReaderState,
};
use crate::ui::{centered_rect, fill_background, help_lines, hud_chunks, Palette};

pub(crate) fn draw(frame: &mut ratatui::Frame<'_>, state: &ReaderState) {
    let countdown = state.auto_read_countdown(Instant::now());
    let palette = if state.config.discreet_mode {
        Palette::terminal().discreet_mode()
    } else {
        Palette::for_reading_theme(state.config.reading_theme)
    };
    fill_background(frame, palette);
    if state.config.discreet_mode || state.hidden {
        draw_agent_terminal(frame, state, countdown, palette);
        return;
    }

    let body_area = if state.config.immersive_mode {
        frame.area()
    } else {
        let [status_area, body_area, action_area] = hud_chunks(frame.area());
        frame.render_widget(
            Paragraph::new(status_line(state, palette))
                .style(palette.base())
                .alignment(Alignment::Center),
            status_area,
        );
        frame.render_widget(
            Paragraph::new(context_action_line(state, countdown, palette)).style(palette.base()),
            action_area,
        );
        body_area
    };

    let text_area = reading_text_area(body_area, state.config.text_width);
    frame.render_widget(
        Paragraph::new(render_reading_lines(state, palette)).style(palette.body()),
        text_area,
    );

    if let Some(notification) = state.notification.as_ref() {
        draw_notification(
            frame,
            body_area,
            notification.text.as_str(),
            notification.kind,
            palette,
        );
    } else if let Some(seconds) = countdown.filter(|_| state.config.immersive_mode) {
        draw_notification(
            frame,
            body_area,
            &format!("{seconds}s"),
            NotificationKind::Info,
            palette,
        );
    }

    match &state.overlay {
        Overlay::None => {}
        Overlay::Percent(navigator) => draw_percent(frame, navigator, palette),
        Overlay::Contents(navigator) => draw_contents(frame, state, navigator, palette),
        Overlay::Search(input) => draw_search(frame, input, palette),
        Overlay::SearchResults(navigator) => draw_search_results(frame, state, navigator, palette),
        Overlay::Bookmarks(navigator) => draw_bookmarks(frame, state, navigator, palette),
        Overlay::Metadata => draw_metadata(frame, state, palette),
        Overlay::Help => draw_help(frame, palette),
    }
}

fn status_line(state: &ReaderState, palette: Palette) -> Line<'static> {
    let section_index = state.current_section();
    let section_count = state.document.sections.len();
    let section_label = state.document.format.section_label();
    let section_title = state
        .document
        .sections
        .get(section_index)
        .map(|section| section.title.as_str())
        .unwrap_or("Untitled");

    let width = state.viewport.width;
    if width < 52 {
        return Line::from(vec![
            Span::styled(truncate_width(&state.document.title, 18), palette.accent()),
            Span::styled(
                format!("  {}/{}", section_index + 1, section_count.max(1)),
                palette.muted(),
            ),
        ]);
    }

    let spans = vec![
        Span::styled(
            format!("《{}》", truncate_width(&state.document.title, 26)),
            palette.accent(),
        ),
        Span::styled("   ·   ", palette.muted()),
        Span::styled(
            format!(
                "{section_label} {}/{}: {}",
                section_index + 1,
                section_count.max(1),
                truncate_width(section_title, 34)
            ),
            palette.body(),
        ),
    ];
    Line::from(spans)
}

fn auto_read_status(state: &ReaderState, countdown: Option<u64>) -> Option<String> {
    state.auto_reading().then(|| match countdown {
        Some(seconds) => format!("Next in {seconds}s · a pause"),
        None => format!("{}s · a pause", state.config.auto_read_seconds()),
    })
}

fn reading_footer_line(
    state: &ReaderState,
    countdown: Option<u64>,
    palette: Palette,
) -> Line<'static> {
    let width = usize::from(state.viewport.width);
    let tenths = state.progress_tenths();
    let percent_str = format_tenths(tenths);
    let section_idx = state.current_section();
    let section_count = state.document.sections.len();
    let section_info = format!("{}/{}", section_idx + 1, section_count.max(1));

    let mut left_spans = vec![Span::styled(format!(" {percent_str} "), palette.accent())];
    if let Some(status) = auto_read_status(state, countdown) {
        left_spans.push(Span::styled(format!("[{status}] "), palette.accent()));
    }
    if width < 54 {
        left_spans.extend([
            Span::styled("· ", palette.muted()),
            Span::styled(format!("Sec {section_info}"), palette.body()),
            Span::styled("  [?]", palette.muted()),
        ]);
        return Line::from(left_spans);
    }

    let right_spans = vec![
        Span::styled(format!("Section {section_info}   "), palette.body()),
        Span::styled("[? help] ", palette.muted()),
    ];

    let left_width = left_spans.iter().map(Span::width).sum::<usize>();
    let right_width = section_info.width() + 19;
    let available_bar = width.saturating_sub(left_width + right_width + 4);

    if available_bar >= 8 {
        let ratio = (tenths as f32 / 1000.0).clamp(0.0, 1.0);
        let filled_chars = (ratio * available_bar as f32).round() as usize;
        let filled_chars = filled_chars.min(available_bar);
        let empty_chars = available_bar.saturating_sub(filled_chars);

        let mut spans = left_spans;
        spans.push(Span::styled("  ", palette.muted()));
        if filled_chars > 0 {
            let solid = filled_chars.saturating_sub(1);
            if solid > 0 {
                spans.push(Span::styled("━".repeat(solid), palette.accent()));
            }
            spans.push(Span::styled("╸", palette.accent()));
        }
        if empty_chars > 0 {
            spans.push(Span::styled("━".repeat(empty_chars), palette.muted()));
        }
        spans.push(Span::styled("   ", palette.muted()));
        spans.extend(right_spans);
        Line::from(spans)
    } else {
        split_row_line(left_spans, right_spans, state.viewport.width)
    }
}

fn context_action_line(
    state: &ReaderState,
    countdown: Option<u64>,
    palette: Palette,
) -> Line<'static> {
    match &state.overlay {
        Overlay::None => reading_footer_line(state, countdown, palette),
        Overlay::Percent(_) => prompt_actions(
            &[("Enter", "Jump"), ("Backspace", "Edit"), ("Esc", "Cancel")],
            palette,
        ),
        Overlay::Contents(navigator) if navigator.filter_active => prompt_actions(
            &[
                ("Type", "Filter"),
                ("Up/Down", "Select"),
                ("Enter", "Jump"),
                ("Esc", "Clear"),
            ],
            palette,
        ),
        Overlay::Contents(_) => prompt_actions(
            &[
                ("j/k", "Select"),
                ("0-9", "Number"),
                ("/", "Filter"),
                ("Enter", "Jump"),
                ("Esc", "Cancel"),
            ],
            palette,
        ),
        Overlay::Search(_) => prompt_actions(
            &[
                ("Enter", "Search"),
                ("Backspace", "Edit"),
                ("Esc", "Cancel"),
            ],
            palette,
        ),
        Overlay::SearchResults(_) => prompt_actions(
            &[
                ("j/k", "Select"),
                ("Enter", "Jump"),
                ("n/N", "Next/Prev"),
                ("Esc", "Close"),
            ],
            palette,
        ),
        Overlay::Bookmarks(_) => prompt_actions(
            &[
                ("j/k", "Select"),
                ("Enter", "Jump"),
                ("d", "Delete"),
                ("Esc", "Close"),
            ],
            palette,
        ),
        Overlay::Metadata | Overlay::Help => prompt_actions(&[("Esc/Enter", "Close")], palette),
    }
}

fn prompt_actions(actions: &[(&str, &str)], palette: Palette) -> Line<'static> {
    let mut spans = Vec::new();
    for (index, (keys, label)) in actions.iter().enumerate() {
        if index > 0 {
            spans.push(Span::styled("  ", palette.muted()));
        }
        spans.push(Span::styled(format!("[{keys}]"), palette.accent()));
        spans.push(Span::styled(format!(" {label}"), palette.muted()));
    }
    Line::from(spans)
}

fn reading_text_area(area: Rect, text_width: Option<u16>) -> Rect {
    let width = (resolved_content_width(area.width, text_width) as u16).min(area.width);
    Rect::new(
        area.x + (area.width.saturating_sub(width)) / 2,
        area.y,
        width,
        area.height,
    )
}

fn draw_notification(
    frame: &mut ratatui::Frame<'_>,
    body_area: Rect,
    text: &str,
    kind: NotificationKind,
    palette: Palette,
) {
    if body_area.height == 0 {
        return;
    }
    let width = (text.width() as u16 + 4).min(body_area.width.max(1));
    let area = Rect::new(
        body_area.right().saturating_sub(width),
        body_area.bottom().saturating_sub(1),
        width,
        1,
    );
    frame.render_widget(Clear, area);
    let style = match kind {
        NotificationKind::Info | NotificationKind::AutoReadInterval => palette.accent(),
        NotificationKind::Success => palette.success(),
        NotificationKind::Error => palette.error(),
    };
    frame.render_widget(
        Paragraph::new(format!("  {text}  ")).style(style.bg(palette.background)),
        area,
    );
}

fn popup_block<'a>(title: &'a str, palette: Palette) -> Block<'a> {
    Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(palette.border())
        .style(palette.popup())
        .padding(Padding::horizontal(1))
}

fn draw_percent(
    frame: &mut ratatui::Frame<'_>,
    navigator: &crate::reader_state::PercentNavigator,
    palette: Palette,
) {
    let area = centered_rect(56, 34, frame.area());
    frame.render_widget(Clear, area);
    let mut lines = vec![
        Line::from(Span::styled(
            "Jump to a stable position in the book.",
            palette.muted(),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled("Percentage: ", palette.body()),
            Span::styled(format!("{}%", navigator.input), palette.accent()),
        ]),
    ];
    if let Some(error) = navigator.error.as_deref() {
        lines.push(Line::from(Span::styled(error.to_string(), palette.error())));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "Enter confirms · Esc cancels · Range 0–100, one decimal",
        palette.muted(),
    )));
    frame.render_widget(
        Paragraph::new(lines)
            .block(popup_block(" Go to percentage ", palette))
            .style(palette.popup())
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn draw_contents(
    frame: &mut ratatui::Frame<'_>,
    state: &ReaderState,
    navigator: &ContentsNavigator,
    palette: Palette,
) {
    let area = centered_rect(78, 78, frame.area());
    frame.render_widget(Clear, area);
    let title = if state.document.contents_source == ContentsSource::Generated {
        " Contents (generated) "
    } else {
        " Contents "
    };
    frame.render_widget(popup_block(title, palette), area);
    let inner = area.inner(ratatui::layout::Margin {
        horizontal: 2,
        vertical: 1,
    });
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(inner);

    let prompt = if navigator.filter_active {
        Line::from(vec![
            Span::styled("Filter: /", palette.body()),
            Span::styled(navigator.filter_query.clone(), palette.accent()),
        ])
    } else {
        Line::from(vec![
            Span::styled("Entry number: ", palette.body()),
            Span::styled(navigator.number_input.clone(), palette.accent()),
        ])
    };
    let count = state.visible_contents(navigator).len();
    frame.render_widget(
        Paragraph::new(vec![
            prompt,
            Line::from(Span::styled(
                format!("{count} matching entries"),
                palette.muted(),
            )),
        ])
        .style(palette.popup()),
        chunks[0],
    );

    let visible = state.visible_contents(navigator);
    let max_items = chunks[1].height as usize;
    let selected_row = visible
        .iter()
        .position(|index| *index == navigator.selection)
        .unwrap_or(0);
    let start = selected_row.saturating_sub(max_items.saturating_sub(1) / 2);
    let lines = visible
        .iter()
        .skip(start)
        .take(max_items)
        .map(|&entry_index| {
            let entry = &state.document.contents[entry_index];
            let indentation = "  ".repeat(entry.depth.min(12));
            let text = format!(" {:>4}  {indentation}{} ", entry_index + 1, entry.title);
            if entry_index == navigator.selection {
                Line::from(Span::styled(text, palette.selected()))
            } else {
                Line::from(Span::styled(text, palette.body()))
            }
        })
        .collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(lines).style(palette.popup()), chunks[1]);

    let footer = navigator
        .error
        .as_deref()
        .map(|error| Line::from(Span::styled(error.to_string(), palette.error())))
        .unwrap_or_else(|| {
            Line::from(Span::styled(
                if navigator.filter_active {
                    "Esc clears filter · Enter jumps"
                } else {
                    "/ filters titles · Enter jumps · Esc closes"
                },
                palette.muted(),
            ))
        });
    frame.render_widget(Paragraph::new(footer).style(palette.popup()), chunks[2]);
}

fn draw_search(
    frame: &mut ratatui::Frame<'_>,
    input: &crate::reader_state::SearchInput,
    palette: Palette,
) {
    let area = centered_rect(62, 32, frame.area());
    frame.render_widget(Clear, area);
    let mut lines = vec![Line::from(vec![
        Span::styled("/", palette.accent()),
        Span::styled(input.query.clone(), palette.body()),
    ])];
    if let Some(error) = input.error.as_deref() {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(error.to_string(), palette.error())));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "Enter searches · Esc cancels · n/N moves through results",
        palette.muted(),
    )));
    frame.render_widget(
        Paragraph::new(lines)
            .block(popup_block(" Search ", palette))
            .style(palette.popup()),
        area,
    );
}

fn render_reading_lines(state: &ReaderState, palette: Palette) -> Vec<Line<'static>> {
    let page = &state.pages[state.current_page];
    let matches: Vec<_> = state
        .search_results
        .iter()
        .enumerate()
        .filter(|(_, result)| result.position.section_index == page.section_index)
        .map(|(index, result)| {
            (
                index,
                result.position.char_offset,
                result.end_position.char_offset,
            )
        })
        .collect();
    let mut output = Vec::new();
    for (index, line) in page.anchored_lines.iter().enumerate() {
        if index > 0 {
            output.extend((0..line.gap_before).map(|_| Line::default()));
        }
        output.push(render_source_line(
            state,
            palette,
            page.section_index,
            line,
            index < page.overlap_lines,
            &matches,
        ));
    }
    output
}

fn render_source_line(
    state: &ReaderState,
    palette: Palette,
    section: usize,
    line: &AnchoredLine,
    is_overlap: bool,
    matches: &[(usize, usize, usize)],
) -> Line<'static> {
    let mut base = if is_overlap {
        palette.muted()
    } else {
        palette.body()
    };
    if line.block == TextBlock::Heading {
        base = base.add_modifier(Modifier::BOLD);
    }
    let emphasis = state
        .document
        .text_layout
        .get(section)
        .map(|layout| layout.emphasis.as_slice())
        .unwrap_or_default();
    let emphasis: Vec<_> = emphasis
        .iter()
        .filter(|(range, _)| range.start < line.end_char && range.end > line.start_char)
        .collect();
    let mut spans = Vec::new();
    if line.indent > 0 {
        spans.push(Span::raw(" ".repeat(line.indent)));
    }
    if line.char_offsets.is_empty()
        || (emphasis.is_empty()
            && !matches
                .iter()
                .any(|&(_, start, end)| start < line.end_char && end > line.start_char))
    {
        spans.push(Span::styled(line.text.clone(), base));
        return Line::from(spans);
    }
    let mut offset_index = 0;
    let mut run_style = base;
    let mut run = String::new();
    for grapheme in line.text.graphemes(true) {
        let end_index = offset_index + grapheme.chars().count();
        let source = &line.char_offsets[offset_index..end_index];
        offset_index = end_index;
        let mut style = base;
        for (range, bold) in &emphasis {
            if source.iter().any(|offset| range.contains(offset)) {
                style = style.add_modifier(if *bold {
                    Modifier::BOLD
                } else {
                    Modifier::ITALIC
                });
            }
        }
        for &(index, start, end) in matches {
            if source.iter().any(|&offset| start <= offset && offset < end) {
                if index == state.search_index {
                    style = palette.search_match_current();
                    break;
                }
                style = palette.search_match_secondary();
            }
        }
        if style != run_style && !run.is_empty() {
            spans.push(Span::styled(std::mem::take(&mut run), run_style));
        }
        run_style = style;
        run.push_str(grapheme);
    }
    if !run.is_empty() {
        spans.push(Span::styled(run, run_style));
    }
    Line::from(spans)
}

fn draw_search_results(
    frame: &mut ratatui::Frame<'_>,
    state: &ReaderState,
    navigator: &crate::reader_state::SearchResultsNavigator,
    palette: Palette,
) {
    let area = centered_rect(78, 68, frame.area());
    frame.render_widget(Clear, area);
    frame.render_widget(popup_block(" Search Results ", palette), area);
    let inner = area.inner(ratatui::layout::Margin {
        horizontal: 2,
        vertical: 1,
    });
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(inner);

    let query_label = state.search_query.as_deref().unwrap_or("");
    let count = state.search_results.len();
    let prompt = Line::from(vec![
        Span::styled("Query: /", palette.body()),
        Span::styled(query_label, palette.accent()),
    ]);
    frame.render_widget(
        Paragraph::new(vec![
            prompt,
            Line::from(Span::styled(
                format!(
                    "{count} matching results (Selected {}/{count})",
                    navigator.selection + 1
                ),
                palette.muted(),
            )),
        ])
        .style(palette.popup()),
        chunks[0],
    );

    let visible_items = chunks[1].height as usize;
    let selected_row = navigator.selection.min(count.saturating_sub(1));
    let start = selected_row.saturating_sub(visible_items.saturating_sub(1) / 2);
    let lines = state
        .search_results
        .iter()
        .enumerate()
        .skip(start)
        .take(visible_items)
        .map(|(idx, result)| {
            let section_idx = result.position.section_index;
            let section_title = state
                .document
                .sections
                .get(section_idx)
                .map(|s| s.title.as_str())
                .unwrap_or("Section");
            let text = format!(
                " {:>3}/{}  [{}]  {} ",
                idx + 1,
                count,
                section_title,
                result.preview
            );
            if idx == navigator.selection {
                Line::from(Span::styled(text, palette.selected()))
            } else {
                Line::from(Span::styled(text, palette.body()))
            }
        })
        .collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(lines).style(palette.popup()), chunks[1]);

    let footer = navigator
        .error
        .as_deref()
        .map(|err| Line::from(Span::styled(err.to_string(), palette.error())))
        .unwrap_or_else(|| {
            Line::from(Span::styled(
                "Enter jumps · j/k moves · Esc closes · n/N moves through results",
                palette.muted(),
            ))
        });
    frame.render_widget(Paragraph::new(footer).style(palette.popup()), chunks[2]);
}

fn bookmark_preview(
    document: &crate::book::BookDocument,
    position: crate::book::TextPosition,
) -> String {
    let Some(section) = document.sections.get(position.section_index) else {
        return String::new();
    };
    let chars: Vec<char> = section.text.chars().collect();
    let start = position.char_offset;
    let end = (start + 35).min(chars.len());
    if start >= chars.len() {
        return String::new();
    }
    let snippet: String = chars[start..end].iter().collect();
    snippet.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn draw_bookmarks(
    frame: &mut ratatui::Frame<'_>,
    state: &ReaderState,
    navigator: &crate::reader_state::BookmarksNavigator,
    palette: Palette,
) {
    let area = centered_rect(78, 68, frame.area());
    frame.render_widget(Clear, area);
    frame.render_widget(popup_block(" Bookmarks ", palette), area);
    let inner = area.inner(ratatui::layout::Margin {
        horizontal: 2,
        vertical: 1,
    });
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(inner);

    let count = state.bookmarks.len();
    let header = if count == 0 {
        Line::from(Span::styled("No saved bookmarks", palette.muted()))
    } else {
        Line::from(vec![Span::styled(
            format!(
                "{count} saved bookmark{} (Selected {}/{count})",
                if count == 1 { "" } else { "s" },
                navigator.selection + 1
            ),
            palette.muted(),
        )])
    };
    frame.render_widget(Paragraph::new(header).style(palette.popup()), chunks[0]);

    if count == 0 {
        let empty_msg = Paragraph::new(vec![
            Line::from(Span::styled("No bookmarks found.", palette.body())),
            Line::from(Span::styled(
                "Press 'b' during reading to bookmark the current position.",
                palette.muted(),
            )),
        ])
        .style(palette.popup());
        frame.render_widget(empty_msg, chunks[1]);
    } else {
        let visible_items = chunks[1].height as usize;
        let selected_row = navigator.selection.min(count.saturating_sub(1));
        let start = selected_row.saturating_sub(visible_items.saturating_sub(1) / 2);
        let lines = state
            .bookmarks
            .iter()
            .enumerate()
            .skip(start)
            .take(visible_items)
            .map(|(idx, bookmark)| {
                let section_idx = bookmark.position.section_index;
                let section_title = state
                    .document
                    .sections
                    .get(section_idx)
                    .map(|s| s.title.as_str())
                    .unwrap_or("Section");
                let pct = format_tenths(state.metrics.progress_tenths(bookmark.position));
                let preview = bookmark_preview(&state.document, bookmark.position);
                let preview_part = if preview.is_empty() {
                    String::new()
                } else {
                    format!(" · \"{preview}\"")
                };
                let text = format!(
                    " {:>2}. [{}] {} ({}){} ",
                    idx + 1,
                    section_title,
                    bookmark.label,
                    pct,
                    preview_part,
                );
                if idx == navigator.selection {
                    Line::from(Span::styled(text, palette.selected()))
                } else {
                    Line::from(Span::styled(text, palette.body()))
                }
            })
            .collect::<Vec<_>>();
        frame.render_widget(Paragraph::new(lines).style(palette.popup()), chunks[1]);
    }

    let footer = navigator
        .error
        .as_deref()
        .map(|err| Line::from(Span::styled(err.to_string(), palette.error())))
        .unwrap_or_else(|| {
            Line::from(Span::styled(
                "Enter jumps · j/k moves · d deletes · Esc closes",
                palette.muted(),
            ))
        });
    frame.render_widget(Paragraph::new(footer).style(palette.popup()), chunks[2]);
}

fn draw_metadata(frame: &mut ratatui::Frame<'_>, state: &ReaderState, palette: Palette) {
    let area = centered_rect(72, 62, frame.area());
    frame.render_widget(Clear, area);
    let metadata = &state.document.metadata;
    let mut lines = vec![
        metadata_line("Title", &metadata.title, palette),
        metadata_line("Format", metadata.format.label(), palette),
        metadata_line("Path", &metadata.path.display().to_string(), palette),
        metadata_line(
            metadata.format.section_label_plural(),
            &metadata.section_count.to_string(),
            palette,
        ),
    ];
    if let Some(author) = metadata.author.as_deref() {
        lines.push(metadata_line("Author", author, palette));
    }
    if let Some(language) = metadata.language.as_deref() {
        lines.push(metadata_line("Language", language, palette));
    }
    if let Some(publisher) = metadata.publisher.as_deref() {
        lines.push(metadata_line("Publisher", publisher, palette));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "Esc or Enter closes",
        palette.muted(),
    )));
    frame.render_widget(
        Paragraph::new(lines)
            .block(popup_block(" Book information ", palette))
            .style(palette.popup())
            .alignment(Alignment::Left)
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn metadata_line(label: &str, value: &str, palette: Palette) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{label}: "), palette.muted()),
        Span::styled(value.to_string(), palette.body()),
    ])
}

fn draw_help(frame: &mut ratatui::Frame<'_>, palette: Palette) {
    let area = centered_rect(92, 90, frame.area());
    frame.render_widget(Clear, area);
    frame.render_widget(popup_block(" Reader help ", palette), area);
    let inner = area.inner(ratatui::layout::Margin {
        horizontal: 2,
        vertical: 1,
    });
    let midpoint = READING_BINDINGS.len().div_ceil(2);
    let columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(inner);

    let mut left = help_lines("Reading", &READING_BINDINGS[..midpoint], palette);
    left.push(Line::from(""));
    left.push(Line::from(Span::styled(
        "Esc does nothing at the reading root.",
        palette.muted(),
    )));
    let mut right = help_lines(
        "More reading commands",
        &READING_BINDINGS[midpoint..],
        palette,
    );
    right.extend([
        Line::from(""),
        Line::from(Span::styled("Contents navigator", palette.accent())),
        Line::from(Span::styled(
            "  arrows/j/k browse · digits select · / filters",
            palette.body(),
        )),
        Line::from(Span::styled(
            "  first Esc clears a filter; second Esc closes",
            palette.body(),
        )),
        Line::from(""),
        Line::from(Span::styled("Esc or Enter closes help", palette.muted())),
    ]);
    frame.render_widget(Paragraph::new(left).style(palette.popup()), columns[0]);
    frame.render_widget(Paragraph::new(right).style(palette.popup()), columns[1]);
}

fn agent_symbol(symbol: &'static str, fallback: &'static str) -> &'static str {
    if std::env::var("TERM").is_ok_and(|term| term == "dumb") {
        fallback
    } else {
        symbol
    }
}

fn split_row_line(
    left_spans: Vec<Span<'static>>,
    right_spans: Vec<Span<'static>>,
    width: u16,
) -> Line<'static> {
    let left_len: usize = left_spans.iter().map(|s| s.content.width()).sum();
    let right_len: usize = right_spans.iter().map(|s| s.content.width()).sum();
    let pad = usize::from(width).saturating_sub(left_len + right_len);
    let mut spans = left_spans;
    if pad > 0 {
        spans.push(Span::raw(" ".repeat(pad)));
    }
    spans.extend(right_spans);
    Line::from(spans)
}

const AGENT_WORKSPACE: &str = "work-proj";

// This transcript depicts a sample workspace. The renderer only displays strings.
const AGENT_ACTIVITY: &[(&str, &str)] = &[
    (
        r#"list_files path="src""#,
        "Found separate modules for argument parsing, workspace discovery, and configuration loading.",
    ),
    (
        r#"read_file path="src/cli.rs""#,
        "The parser preserves flags explicitly supplied by the caller so they can override workspace defaults.",
    ),
    (
        r#"run_command command="cargo test --lib""#,
        "The baseline tests cover default values, explicit command flags, and malformed configuration.",
    ),
    (
        r#"search query="resolve_config""#,
        "The command entry point resolves settings once and passes the result to validation and execution.",
    ),
    (
        r#"read_file path="src/config.rs""#,
        "The loader applies the built-in defaults first, then merges workspace and local configuration.",
    ),
    (
        r#"read_file path="Cargo.toml""#,
        "The manifest keeps the CLI and reusable configuration code in the same workspace and test suite.",
    ),
    (
        r#"search query="WORK_PROJ_CONFIG""#,
        "The environment override selects the config file before any values are merged with command flags.",
    ),
    (
        r#"read_file path="src/workspace.rs""#,
        "Workspace discovery walks toward the nearest manifest and uses that directory to resolve config paths.",
    ),
    (
        r#"read_file path="src/paths.rs""#,
        "Paths are normalized when they enter the loader, so later steps can use the resolved paths directly.",
    ),
    (
        r#"search query="merge_overrides""#,
        "Both commands use the same merge function. Its tests cover omitted flags and explicitly empty values.",
    ),
    (
        r#"read_file path="src/args.rs""#,
        "Omitted optional arguments are left unset during parsing, which preserves any value loaded from config.",
    ),
    (
        r#"read_file path="src/error.rs""#,
        "Configuration errors keep the failing field and its source so the caller can correct the right file.",
    ),
    (
        r#"list_files path="tests""#,
        "Found CLI and workspace integration tests",
    ),
    (
        r#"read_file path="tests/config.rs""#,
        "The precedence fixtures set the same option at each layer and assert that the explicit flag wins.",
    ),
    (
        r#"read_file path="tests/cli.rs""#,
        "Checked the invalid-argument case",
    ),
    (
        r#"run_command command="cargo test --test cli""#,
        "The CLI tests cover missing values, unsupported options, and a successful report command.",
    ),
    (
        r#"read_file path="tests/workspace.rs""#,
        "Reviewed relative and absolute paths",
    ),
    (
        r#"search query="current_dir""#,
        "Found a single working-directory lookup",
    ),
    (
        r#"read_file path="src/command.rs""#,
        "Traced decisions after config is merged",
    ),
    (
        r#"read_file path="src/report.rs""#,
        "Output comes from the resolved settings",
    ),
    (
        r#"search query="default_profile""#,
        "Confirmed the fallback profile",
    ),
    (
        r#"read_file path="src/profile.rs""#,
        "Reviewed profile name normalization",
    ),
    (
        r#"read_file path="tests/profiles.rs""#,
        "Profile overrides have dedicated cases",
    ),
    (
        r#"run_command command="cargo check --tests""#,
        "Test targets compiled",
    ),
    (
        r#"read_file path="src/output.rs""#,
        "Checked quiet and verbose output",
    ),
    (
        r#"search query="write_report""#,
        "Report writes share the same entry point",
    ),
    (
        r#"read_file path="tests/output.rs""#,
        "Checked the empty-report fixture",
    ),
    (
        r#"read_file path="src/input.rs""#,
        "Located validation before execution",
    ),
    (
        r#"search query="validate_profile""#,
        "Checked missing-profile handling",
    ),
    (
        r#"read_file path="tests/fixtures/base.toml""#,
        "Compared fixture and CLI defaults",
    ),
    (
        r#"read_file path="tests/fixtures/local.toml""#,
        "Verified project-level overrides",
    ),
    (
        r#"run_command command="cargo fmt -- --check""#,
        "Formatting check passed",
    ),
    (
        r#"search query="ConfigError""#,
        "Compared the config error call sites",
    ),
    (
        r#"read_file path="src/main.rs""#,
        "Confirmed exit status propagation",
    ),
    (
        r#"read_file path="tests/errors.rs""#,
        "Checked malformed input cases",
    ),
    (
        r#"run_command command="cargo clippy --all-targets""#,
        "Lint check completed",
    ),
    (
        r#"read_file path="src/metadata.rs""#,
        "Checked workspace metadata defaults",
    ),
    (
        r#"search query="load_workspace""#,
        "Traced nested workspace discovery",
    ),
    (
        r#"read_file path="tests/discovery.rs""#,
        "Verified the nested workspace fixtures",
    ),
    (
        r#"read_file path="src/cache.rs""#,
        "Checked what the loader caches",
    ),
    (
        r#"search query="invalidate_config""#,
        "Cache keys account for active overrides",
    ),
    (
        r#"run_command command="cargo test --workspace""#,
        "Workspace checks passed",
    ),
    (
        r#"read_file path="README.md""#,
        "Compared documented options with the CLI",
    ),
    (
        r#"read_file path="docs/configuration.md""#,
        "Checked the configuration examples",
    ),
    (
        r#"run_command command="git status --short""#,
        "Source review complete",
    ),
];

const FOLDED_TASK_OUTPUT: &[&str] = &[
    "❯ cargo test --lib",
    "● run_command(cargo test --lib)",
    "  ⎿ Running library tests for config precedence, workspace paths, and report output",
    "   Compiling work-proj v0.1.0",
    "   Finished `test` profile [unoptimized + debuginfo]",
    "   Running tests from src/lib.rs",
    "   test config::defaults ... ok",
    "   test config::overrides ... ok",
    "   test cli::args ... ok",
    "   test workspace::paths ... ok",
    "   test output::summary ... ok",
    "   test result: ok. 5 passed",
    "  ✓ Test runner finished. The explicit flags override config defaults and validation errors keep their context.",
];

fn wrap_agent_text(
    text: &str,
    width: u16,
    prefix: &'static str,
    continuation: &'static str,
    palette: Palette,
) -> impl Iterator<Item = Line<'static>> {
    let indent = prefix.width().max(continuation.width());
    wrap_text(text, usize::from(width).saturating_sub(indent))
        .into_iter()
        .enumerate()
        .map(move |(index, line)| {
            let prefix = if index == 0 { prefix } else { continuation };
            Line::styled(format!("{prefix}{line}"), palette.muted())
        })
}

fn append_agent_activity(
    lines: &mut Vec<Line<'static>>,
    count: usize,
    skip: usize,
    width: u16,
    palette: Palette,
) -> usize {
    let limit = lines.len() + count;
    let mut shown = 0;
    for (tool, result) in AGENT_ACTIVITY
        .iter()
        .cycle()
        .skip(skip % AGENT_ACTIVITY.len())
    {
        if lines.len() == limit {
            break;
        }
        lines.push(Line::from(vec![
            Span::styled(format!("  {} ", agent_symbol("●", "*")), palette.accent()),
            Span::styled(
                truncate_width(tool, usize::from(width.saturating_sub(4))),
                palette.body(),
            ),
        ]));
        lines.extend(
            wrap_agent_text(
                result,
                width,
                agent_symbol("    ⎿ ", "    \\ "),
                "      ",
                palette,
            )
            .take(limit - lines.len()),
        );
        shown += 1;
    }
    shown
}

fn draw_agent_terminal(
    frame: &mut ratatui::Frame<'_>,
    state: &ReaderState,
    countdown: Option<u64>,
    palette: Palette,
) {
    let in_agent_mode = state.config.discreet_mode;
    let layout = if in_agent_mode {
        AgentLayout::with_options(
            frame.area(),
            state.config.text_width,
            state.config.agent_lines,
        )
    } else {
        AgentLayout::new(frame.area(), None)
    };
    if frame.area().height < 6 || layout.body.width == 0 {
        frame.render_widget(
            Paragraph::new("Resize terminal").style(palette.muted()),
            frame.area(),
        );
        return;
    }

    let target_selection = match &state.overlay {
        Overlay::Contents(navigator) if in_agent_mode && !state.hidden => Some(navigator),
        _ => None,
    };
    let view_height = layout.net_text_height();
    let mut output_area = layout.body;
    let (start, end, total) = state.physical_row_range();
    let width = frame.area().width;

    // 1. Top Session Context Banner (Full mode only)
    if layout.mode == AgentViewMode::Full && layout.banner.height >= 3 {
        let banner_lines = vec![
            split_row_line(
                vec![
                    Span::styled("workspace: ", palette.muted()),
                    Span::styled(AGENT_WORKSPACE, palette.body()),
                ],
                vec![
                    Span::styled("session: ", palette.muted()),
                    Span::styled("local", palette.body()),
                ],
                width,
            ),
            split_row_line(
                vec![
                    Span::styled("mode: ", palette.muted()),
                    Span::styled("review", palette.body()),
                ],
                vec![
                    Span::styled("file: ", palette.muted()),
                    Span::styled("context.txt", palette.body()),
                ],
                width,
            ),
            Line::styled(
                agent_symbol("─", "-").repeat(usize::from(width)),
                palette.muted(),
            ),
        ];
        frame.render_widget(Paragraph::new(banner_lines), layout.banner);
    }

    // Both states share the same transcript up to the current local read.
    let spinner = ["⠋", "⠙", "⠹", "⠸"][state.agent.reads % 4];
    let mut activity = vec![
        Line::from(vec![
            Span::styled(format!("{} ", agent_symbol("❯", ">")), palette.accent()),
            Span::styled("inspect context", palette.body()),
        ]),
        Line::from(vec![
            Span::styled(format!("{} ", agent_symbol(spinner, "*")), palette.accent()),
            Span::styled(
                truncate_width(
                    "Thinking · trace config precedence from workspace defaults to CLI flags",
                    usize::from(width.saturating_sub(2)),
                ),
                palette.muted(),
            ),
        ]),
        Line::from(vec![
            Span::styled(format!("{} ", agent_symbol("●", "*")), palette.accent()),
            Span::styled("Context initialized", palette.body()),
        ]),
    ];
    if layout.mode == AgentViewMode::Compact {
        activity.push(Line::styled(
            format!("  workspace: {AGENT_WORKSPACE} · session: local"),
            palette.muted(),
        ));
    }
    let transcript_rows = usize::from(layout.header.height).saturating_sub(activity.len() + 2);
    let tools_shown = append_agent_activity(&mut activity, transcript_rows, 0, width, palette);
    activity.extend([
        Line::from(vec![
            Span::styled(format!("{} ", agent_symbol("●", "*")), palette.accent()),
            Span::styled("Read(local chunk)", palette.body()),
        ]),
        Line::styled(
            format!(
                "  {} Loaded source range {start}–{end}",
                agent_symbol("⎿", "\\")
            ),
            palette.muted(),
        ),
    ]);

    let activity_height = (activity.len() as u16).min(layout.header.height);
    let activity_area = Rect::new(
        layout.header.x,
        layout.header.bottom() - activity_height,
        layout.header.width,
        activity_height,
    );
    let first_activity = activity.len() - usize::from(activity_height);
    activity.drain(..first_activity);
    frame.render_widget(Paragraph::new(activity), activity_area);

    let mut body_lines = Vec::new();
    if state.hidden || !state.agent.help {
        let heading = Line::from(vec![
            Span::styled(format!("{} ", agent_symbol("●", "*")), palette.accent()),
            Span::styled("Assistant", palette.body()),
        ]);
        if state.hidden {
            body_lines.push(heading);
        } else {
            let heading_area = Rect {
                height: 1,
                ..layout.body
            };
            frame.render_widget(Paragraph::new(heading), heading_area);
        }
    }
    if state.hidden {
        let output_rows = usize::from(layout.body.height.saturating_sub(2));
        let output_end = body_lines.len() + output_rows;
        body_lines.extend(
            FOLDED_TASK_OUTPUT
                .iter()
                .copied()
                .flat_map(|line| {
                    let text = line.trim_start();
                    let indent = &line[..line.len() - text.len()];
                    wrap_agent_text(text, layout.body.width, indent, indent, palette)
                })
                .take(output_rows),
        );
        let extra_rows = output_end - body_lines.len();
        append_agent_activity(
            &mut body_lines,
            extra_rows,
            tools_shown,
            layout.body.width,
            palette,
        );
        body_lines.push(Line::styled(
            "[Output folded · F12 restore]",
            palette.muted(),
        ));
    } else if state.agent.help {
        let mut help_entries = vec![
            Line::from("Local commands · j/k scroll · Esc close"),
            Line::from(""),
        ];
        help_entries.extend(
            DISCREET_BINDINGS
                .iter()
                .map(|b| Line::from(format!("  {:<12} {}", b.keys, b.label))),
        );
        help_entries.push(Line::from(""));
        help_entries.push(Line::from("Executable local commands:"));
        help_entries.extend(LOCAL_COMMANDS.iter().map(|(name, _)| {
            if *name == "layout" {
                Line::from("  :layout <margin> <paragraph gap> | :layout auto")
            } else {
                Line::from(format!("  :{:<11} execute command", name))
            }
        }));
        let visible_help = help_entries
            .into_iter()
            .skip(state.agent.help_offset)
            .take(usize::from(view_height));
        for line in visible_help {
            body_lines.push(Line::from(vec![
                Span::styled("  ", palette.muted()),
                Span::styled(line.to_string(), palette.body()),
            ]));
        }
    } else if let Some(navigator) = target_selection {
        output_area.y += 1;
        output_area.height = output_area.height.saturating_sub(1);
        let count = state.document.contents.len();
        if count == 0 {
            body_lines.push(Line::styled("No targets available", palette.muted()));
        } else {
            let target = if navigator.number_input.is_empty() {
                (navigator.selection + 1).to_string()
            } else {
                navigator.number_input.clone()
            };
            body_lines.push(Line::from(vec![
                Span::styled("Target ", palette.body()),
                Span::styled(target, palette.accent()),
                Span::styled(format!("/{count}"), palette.muted()),
            ]));
            body_lines.push(match &navigator.error {
                Some(error) => Line::styled(error.clone(), palette.error()),
                None => Line::styled("j/k or type a number", palette.muted()),
            });
        }
    } else {
        output_area = layout.reading_body(state.agent.density, &state.config);
        output_area.y += 1;
        output_area.height = output_area.height.saturating_sub(1);
        let visible_lines = state.agent.view.visible(usize::from(view_height));
        for (i, vline) in visible_lines.iter().enumerate() {
            if i > 0 {
                body_lines.extend((0..vline.line.gap_before).map(|_| Line::default()));
            }
            let line_num = start + i;
            let mut line = render_source_line(
                state,
                palette,
                vline.section,
                &vline.line,
                i < state.agent.view.context_rows,
                &[],
            );
            if state.agent.density.reserved_columns(width) != 0 {
                let number = if line_num > 9999 {
                    "…".to_owned()
                } else {
                    line_num.to_string()
                };
                line.spans
                    .insert(0, Span::styled(format!("{number:>4} │ "), palette.muted()));
            }
            body_lines.push(line);
        }

        if layout.body.height > view_height + 1 {
            body_lines.push(Line::from(vec![Span::styled(
                "  [Output complete]",
                palette.muted(),
            )]));
        }
    }
    frame.render_widget(Paragraph::new(body_lines), output_area);

    // 4. Activity & Actions (footer)
    let chunk_label = if in_agent_mode {
        let rows = usize::from(view_height);
        let current_chunk = (start / rows).saturating_add(1);
        let total_chunks = (total / rows).max(1);
        format!("chunk {current_chunk}/{total_chunks}")
    } else {
        String::new()
    };

    let command = state.agent.command.as_ref().filter(|_| !state.hidden);
    let receipt = state.agent.receipt.filter(|_| !state.hidden);
    let mut status_hint = match receipt {
        Some(receipt) => format!("✓ {receipt}"),
        None if command.is_some() => "Enter execute · Esc cancel · Tab complete".to_string(),
        None if target_selection.is_some() => "Enter apply · Esc cancel".to_string(),
        None if !state.hidden && state.agent.help => "j/k scroll · Esc close".to_string(),
        None => "j/k scroll · : cmd · F12 toggle output".to_string(),
    };
    if state.reading_screen_visible() {
        if let Some(status) = auto_read_status(state, countdown) {
            status_hint.insert_str(0, &format!("{status} · "));
        } else if let Some(notice) = state
            .notification
            .as_ref()
            .filter(|notice| notice.kind == NotificationKind::AutoReadInterval)
        {
            status_hint.insert_str(0, &format!("{} · ", notice.text));
        }
    }

    let prompt_spans = match command {
        Some(text) => vec![
            Span::styled(format!("{} :", agent_symbol("❯", ">")), palette.accent()),
            Span::styled(text.clone(), palette.body()),
            Span::styled("█", palette.accent()),
        ],
        None => vec![
            Span::styled(format!("{} ", agent_symbol("❯", ">")), palette.muted()),
            Span::styled("continue_", palette.muted()),
        ],
    };

    let footer_lines = if layout.mode == AgentViewMode::Full && layout.footer.height >= 3 {
        vec![
            Line::styled(
                agent_symbol("─", "-").repeat(usize::from(width)),
                palette.muted(),
            ),
            split_row_line(
                vec![
                    Span::styled("activity: ", palette.muted()),
                    Span::styled(
                        if in_agent_mode {
                            "init ✓   read ✓   render ✓"
                        } else {
                            "context ready"
                        },
                        palette.accent(),
                    ),
                ],
                vec![Span::styled(chunk_label, palette.muted())],
                width,
            ),
            split_row_line(
                prompt_spans,
                vec![Span::styled(status_hint, palette.muted())],
                width,
            ),
        ]
    } else {
        match layout.footer.height {
            0 => Vec::new(),
            1 if target_selection.is_some() => vec![Line::styled(status_hint, palette.muted())],
            1 => vec![Line::from(prompt_spans)],
            _ => vec![
                Line::from(prompt_spans),
                Line::styled(format!("  {status_hint}"), palette.muted()),
            ],
        }
    };
    frame.render_widget(Paragraph::new(footer_lines), layout.footer);

    if let Some(text) = command {
        let prompt_row_offset = if layout.mode == AgentViewMode::Full && layout.footer.height >= 3 {
            2
        } else {
            0
        };
        let row = layout.footer.y + prompt_row_offset;
        let col = (3 + text.width() as u16).min(layout.footer.width.saturating_sub(1));
        frame.set_cursor_position((layout.footer.x + col, row));
    }
}

fn truncate_width(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_string();
    }
    if width <= 1 {
        return "…".to_string();
    }
    let mut out = String::new();
    for ch in text.chars() {
        let candidate = format!("{out}{ch}…");
        if candidate.width() > width {
            break;
        }
        out.push(ch);
    }
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{
        BookDocument, BookFormat, BookMetadata, ContentsEntry, ContentsSource, Section,
        TextPosition,
    };
    use crate::config::ReaderConfig;
    use crate::storage::Progress;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn state() -> ReaderState {
        let path = std::path::PathBuf::from("book.txt");
        let sections = vec![Section {
            title: "Opening".into(),
            text: "bright readable text".into(),
        }];
        ReaderState::new(
            BookDocument {
                id: "book".into(),
                title: "Book".into(),
                path: path.clone(),
                format: BookFormat::Txt,
                metadata: BookMetadata {
                    title: "Book".into(),
                    author: None,
                    language: None,
                    publisher: None,
                    format: BookFormat::Txt,
                    path,
                    section_count: 1,
                },
                sections,
                contents: vec![ContentsEntry {
                    title: "Opening".into(),
                    depth: 0,
                    target: crate::book::TextPosition::new(0, 0),
                }],
                text_layout: Vec::new(),
                contents_source: ContentsSource::Generated,
            },
            "book".into(),
            Rect::new(0, 0, 80, 12),
            ReaderConfig::default(),
            Progress::default(),
            Vec::new(),
        )
    }

    fn pdf_state() -> ReaderState {
        let path = std::path::PathBuf::from("manual.pdf");
        let sections = vec![
            Section {
                title: "Page 1".into(),
                text: "first PDF page".into(),
            },
            Section {
                title: "Page 2".into(),
                text: "second PDF page".into(),
            },
        ];
        ReaderState::new(
            BookDocument {
                id: "pdf".into(),
                title: "Manual".into(),
                path: path.clone(),
                format: BookFormat::Pdf,
                metadata: BookMetadata {
                    title: "Manual".into(),
                    author: Some("Writer".into()),
                    language: None,
                    publisher: None,
                    format: BookFormat::Pdf,
                    path,
                    section_count: sections.len(),
                },
                sections,
                contents: vec![
                    ContentsEntry {
                        title: "Introduction".into(),
                        depth: 0,
                        target: crate::book::TextPosition::new(0, 0),
                    },
                    ContentsEntry {
                        title: "Nested topic".into(),
                        depth: 1,
                        target: crate::book::TextPosition::new(1, 0),
                    },
                ],
                text_layout: Vec::new(),
                contents_source: ContentsSource::Document,
            },
            "pdf".into(),
            Rect::new(0, 0, 80, 20),
            ReaderConfig::default(),
            Progress::default(),
            Vec::new(),
        )
    }

    #[test]
    fn reading_view_inherits_terminal_foreground_and_background() {
        let state = state();
        let backend = TestBackend::new(80, 12);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, &state)).unwrap();
        let cell = terminal.backend().buffer().cell((0, 1)).unwrap();
        assert_eq!(cell.fg, ratatui::style::Color::Reset);
        assert_eq!(cell.bg, ratatui::style::Color::Reset);
    }

    #[test]
    fn narrow_hud_keeps_core_keys() {
        let line = crate::ui::action_line(READING_BINDINGS, 20, Palette::terminal());
        let text = line
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<String>();
        for key in ["k", "j", "g", "t", "?", "q"] {
            assert!(text.contains(key));
        }
        assert!(text.width() <= 20);
    }

    #[test]
    fn every_reader_overlay_renders_with_its_context() {
        let cases = [
            (Overlay::Percent(Default::default()), "Go to percentage"),
            (Overlay::Contents(Default::default()), "Contents"),
            (Overlay::Search(Default::default()), "Search"),
            (Overlay::Metadata, "Book information"),
            (Overlay::Help, "Reader help"),
        ];

        for (overlay, expected) in cases {
            let mut state = state();
            state.overlay = overlay;
            let backend = TestBackend::new(80, 20);
            let mut terminal = Terminal::new(backend).unwrap();
            terminal.draw(|frame| draw(frame, &state)).unwrap();
            assert!(format!("{}", terminal.backend()).contains(expected));
        }
    }

    #[test]
    fn generated_contents_are_explicitly_labeled() {
        let mut state = state();
        state.overlay = Overlay::Contents(Default::default());
        let backend = TestBackend::new(80, 20);
        let mut terminal = Terminal::new(backend).unwrap();

        terminal.draw(|frame| draw(frame, &state)).unwrap();

        let screen = format!("{}", terminal.backend());
        assert!(screen.contains("Contents (generated)"));
    }

    #[test]
    fn pdf_reader_uses_page_and_contents_labels() {
        let mut state = pdf_state();
        let backend = TestBackend::new(80, 20);
        let mut terminal = Terminal::new(backend).unwrap();

        terminal.draw(|frame| draw(frame, &state)).unwrap();
        let screen = format!("{}", terminal.backend());
        assert!(screen.contains("Page 1/2: Page 1"));

        state.overlay = Overlay::Contents(Default::default());
        terminal.draw(|frame| draw(frame, &state)).unwrap();
        let screen = format!("{}", terminal.backend());
        assert!(screen.contains("Contents"));
        assert!(screen.contains("Entry number:"));
        assert!(screen.contains("2 matching entries"));
        assert!(screen.contains("Nested topic"));
        assert!(screen.contains("    2    Nested topic"));

        state.overlay = Overlay::Metadata;
        terminal.draw(|frame| draw(frame, &state)).unwrap();
        let screen = format!("{}", terminal.backend());
        assert!(screen.contains("Format: PDF"));
        assert!(screen.contains("Pages: 2"));
    }

    #[test]
    fn agent_terminal_renders_real_content_without_metadata_or_logs() {
        let mut s = state();
        s.resize(80, 24);
        s.update(crate::reader_state::ReaderAction::ToggleDiscreet);
        s.notify("SECRET notification", NotificationKind::Error);
        s.overlay = Overlay::Metadata;
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|f| draw(f, &s)).unwrap();
        let screen = format!("{}", terminal.backend());
        for expected in [
            "Read(local chunk)",
            "Assistant",
            "Loaded source range",
            "bright readable text",
            "continue_",
        ] {
            assert!(screen.contains(expected), "{screen}");
        }
        for secret in [
            "SECRET",
            "TypeError",
            "INFO",
            "WARN",
            "Book information",
            "book.txt",
        ] {
            assert!(!screen.contains(secret), "Leaked secret: {secret}");
        }
        let first = terminal.backend().buffer().clone();
        terminal.draw(|f| draw(f, &s)).unwrap();
        assert_eq!(&first, terminal.backend().buffer());
    }

    #[test]
    fn agent_numbered_jump_preserves_exact_anchor_and_hides_metadata() {
        use crate::book::TextPosition;
        use crate::reader_input::action_for_key;
        use crate::reader_state::{ReaderAction, ReaderEffect};
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        for (width, height) in [(80, 24), (42, 10)] {
            let mut state = pdf_state();
            let target = TextPosition::new(1, 7);
            state.document.contents[1].target = target;
            state.resize(width, height);
            state.update(ReaderAction::ToggleDiscreet);
            let press = |state: &mut ReaderState, code| {
                state.update(action_for_key(
                    KeyEvent::new(code, KeyModifiers::NONE),
                    state,
                ))
            };
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            let start = state.position;
            state.update(ReaderAction::ToggleAutoRead);
            press(&mut state, KeyCode::Char('t'));
            assert!(!state.reading_screen_visible());
            assert_eq!(
                state.auto_read_action(Instant::now() + std::time::Duration::from_secs(300)),
                None
            );

            press(&mut state, KeyCode::Char('/'));
            press(&mut state, KeyCode::Char('9'));
            assert!(press(&mut state, KeyCode::Enter).is_empty());
            assert_eq!(state.position, start);
            assert!(matches!(state.overlay, Overlay::Contents(_)));
            press(&mut state, KeyCode::Backspace);
            press(&mut state, KeyCode::Down);
            terminal.draw(|f| draw(f, &state)).unwrap();
            let screen = format!("{}", terminal.backend());
            assert!(screen.contains("Target 2/2"), "{screen}");
            assert!(screen.contains("Enter apply"), "{screen}");
            for secret in [
                "Nested topic",
                "Introduction",
                "Manual",
                "manual.pdf",
                "first PDF page",
            ] {
                assert!(!screen.contains(secret), "{screen}");
            }

            press(&mut state, KeyCode::F(12));
            terminal.draw(|f| draw(f, &state)).unwrap();
            assert!(!format!("{}", terminal.backend()).contains("Target 2/2"));
            press(&mut state, KeyCode::F(12));
            assert_eq!(state.position, start);
            assert!(matches!(state.overlay, Overlay::None));

            press(&mut state, KeyCode::Char(':'));
            for ch in "jump".chars() {
                press(&mut state, KeyCode::Char(ch));
            }
            press(&mut state, KeyCode::Enter);
            press(&mut state, KeyCode::Char('2'));
            let effects = press(&mut state, KeyCode::Enter);
            assert!(matches!(
                effects.as_slice(),
                [ReaderEffect::SaveProgress(progress)] if progress.position == target
            ));
            assert_eq!(state.position, target);
            assert!(state.reading_screen_visible());
            state.resize(width + 5, height + 2);
            assert_eq!(state.position, target);
        }
    }

    #[test]
    fn agent_terminal_four_semantic_regions_and_comfortable_rows() {
        for (w, h, expected_net_rows, is_full) in
            [(80, 24, 7, true), (60, 18, 5, false), (120, 30, 9, true)]
        {
            let mut s = state();
            s.resize(w, h);
            s.update(crate::reader_state::ReaderAction::ToggleDiscreet);
            let layout = AgentLayout::new(s.viewport, s.config.text_width);
            assert_eq!(layout.net_text_height(), expected_net_rows);
            // 60:40 verification: prose <= 40% of height, Agent >= 50%
            assert!(f64::from(layout.net_text_height()) / f64::from(h) <= 0.40);
            assert!(
                f64::from(layout.banner.height + layout.header.height + layout.footer.height)
                    / f64::from(h)
                    >= 0.50
            );

            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal.draw(|f| draw(f, &s)).unwrap();
            let screen = format!("{}", terminal.backend());

            if is_full {
                // Top Banner & Scheme A context
                assert!(screen.contains("workspace: work-proj"));
                assert!(screen.contains("session: local"));
                assert!(screen.contains("mode: review"));
                assert!(screen.contains("file: context.txt"));
                assert!(screen.contains("Context initialized"));
                assert!(screen.contains("activity: init ✓   read ✓   render ✓"));
                assert!(screen.contains("chunk "));
            }

            // Region 1 & 2: Session Context and Tool Activity
            assert!(screen.contains("Read(local chunk)"));
            assert!(screen.contains("Loaded source range"));

            // Region 3: Assistant Response with verbatim prose
            assert!(screen.contains("Assistant"));
            assert!(screen.contains("bright readable text"));
            assert!(screen.contains("[Output complete]"));

            // Region 4: Input / Action
            assert!(screen.contains("continue_"));
        }
    }

    #[test]
    fn agent_fold_changes_only_the_response_in_tall_terminals() {
        use crate::reader_state::ReaderAction;

        for (width, height, text_width, agent_lines) in [
            (84, 110, None, None),
            (44, 96, None, None),
            (44, 96, Some(32), Some(18)),
        ] {
            let mut s = state();
            s.document.sections[0].text = "测试正文 SECRET_BODY\n".repeat(150);
            s.document.title = "SECRET_TITLE".into();
            s.document.path = "C:/SECRET_PATH/Reader-cli/book.txt".into();
            s.resize(width, height);
            s.update(ReaderAction::ToggleDiscreet);
            s.update(ReaderAction::SetAgentLines(agent_lines));
            s.config.text_width = text_width;
            s.resize(width, height);
            s.update(ReaderAction::NextScreen);
            let position = s.position;
            let layout = AgentLayout::with_options(s.viewport, text_width, agent_lines);
            let reading_area = layout.reading_body(s.agent.density, &s.config);
            if agent_lines.is_none() {
                assert_eq!(layout.net_text_height(), 12);
            }
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            let before = terminal.draw(|f| draw(f, &s)).unwrap().buffer.clone();
            let screen = format!("{}", terminal.backend());
            assert!(screen.contains("workspace: work-proj"));
            assert!(screen.contains("Thinking"));
            assert!(screen.contains("read_file path="));
            assert!(screen.contains("run_command"));
            assert!(screen.contains("configuration loading."));
            assert!(screen.contains("SECRET_BODY"));
            assert!(!screen.to_lowercase().contains("reader-cli"));
            for y in layout.header.y..layout.header.bottom() {
                assert!(
                    (layout.header.x..layout.header.right()).any(|x| before
                        .cell((x, y))
                        .unwrap()
                        .symbol()
                        != " "),
                    "empty activity row {y}"
                );
            }
            s.update(ReaderAction::ToggleHidden);
            terminal.draw(|f| draw(f, &s)).unwrap();
            let folded = terminal.backend().buffer();
            for y in layout.body.y..layout.body.bottom() {
                assert!(
                    (layout.body.x..layout.body.right()).any(|x| folded
                        .cell((x, y))
                        .unwrap()
                        .symbol()
                        != " "),
                    "empty folded response row {y}"
                );
            }
            for y in 0..height {
                for x in 0..width {
                    let cell = (x, y).into();
                    if !layout.body.contains(cell) && !reading_area.contains(cell) {
                        assert_eq!(before.cell((x, y)), folded.cell((x, y)), "{x}, {y}");
                    }
                }
            }
            let screen = format!("{}", terminal.backend());
            assert!(screen.contains("Output folded"));
            assert!(screen.contains("Compiling work-proj"));
            assert!(screen.contains("test config::defaults ... ok"));
            assert!(!screen.contains("SECRET"));
            assert!(!screen.to_lowercase().contains("reader-cli"));

            s.update(ReaderAction::ToggleHidden);
            let restored = terminal.draw(|f| draw(f, &s)).unwrap();
            assert_eq!(s.position, position);
            assert_eq!(&before, restored.buffer);
        }
    }

    #[test]
    fn agent_result_preserves_blank_rows_indent_and_terminal_colors() {
        let mut s = state();
        s.document.sections[0].text = "  indented line\n\n  next paragraph".into();
        s.resize(80, 24);
        s.update(crate::reader_state::ReaderAction::ToggleDiscreet);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|f| draw(f, &s)).unwrap();
        let layout = AgentLayout::new(s.viewport, s.config.text_width);
        let area = layout.reading_body(s.agent.density, &s.config);
        let buffer = terminal.backend().buffer();
        // Comfortable mode (default): Assistant banner on row 0, content starts row 1
        // Row 1: 2-space original indent puts 'i' at area.x + 2
        assert_eq!(buffer.cell((area.x + 2, area.y + 1)).unwrap().symbol(), "i");
        // Row 2 is blank line; Row 3 is next paragraph
        assert_eq!(buffer.cell((area.x + 2, area.y + 3)).unwrap().symbol(), "n");
        let body = buffer.cell((area.x + 2, area.y + 1)).unwrap();
        assert_eq!(body.fg, ratatui::style::Color::Reset);
        assert_eq!(body.bg, ratatui::style::Color::Reset);
        assert!(!body.modifier.contains(ratatui::style::Modifier::DIM));

        // Inspect mode: toggle density to show line numbers
        s.update(crate::reader_state::ReaderAction::ToggleDensity);
        terminal.draw(|f| draw(f, &s)).unwrap();
        let inspect_buf = terminal.backend().buffer();
        let area = layout.reading_body(s.agent.density, &s.config);
        // Line number 1 is "    1 │ " (7 columns) followed by 2 spaces indent, 'i' is at area.x + 7 + 2 = 9
        assert_eq!(
            inspect_buf.cell((area.x + 9, area.y + 1)).unwrap().symbol(),
            "i"
        );
    }

    #[test]
    fn both_views_align_prose_and_limit_bold_to_source_emphasis() {
        use crate::book::SectionTextLayout;
        use crate::reader_state::ReaderAction;

        for width in [48, 80, 120] {
            for agent in [false, true] {
                let mut s = state();
                s.document.sections[0].text = "标题\n自由重在选择。".into();
                s.document.text_layout = vec![SectionTextLayout {
                    blocks: vec![(0..2, TextBlock::Heading), (3..10, TextBlock::Prose)],
                    emphasis: vec![(7..9, true)],
                    ..Default::default()
                }];
                s.resize(width, 24);
                if agent {
                    s.update(ReaderAction::ToggleDiscreet);
                }
                let mut terminal = Terminal::new(TestBackend::new(width, 24)).unwrap();
                let frame = terminal.draw(|f| draw(f, &s)).unwrap();
                let x = if agent {
                    3
                } else {
                    (width - (width - 2).min(60)) / 2
                };
                let y = if agent {
                    AgentLayout::new(s.viewport, None).body.y + 1
                } else {
                    1
                };
                let heading = frame.buffer.cell((x, y)).unwrap();
                assert_eq!(heading.symbol(), "标");
                assert!(heading.modifier.contains(Modifier::BOLD));
                assert_eq!(frame.buffer.cell((x, y + 1)).unwrap().symbol(), " ");
                let prose = frame.buffer.cell((x, y + 2)).unwrap();
                assert_eq!(prose.symbol(), "自");
                assert!(!prose.modifier.contains(Modifier::BOLD));
                let emphasis = frame.buffer.cell((x + 8, y + 2)).unwrap();
                assert_eq!(emphasis.symbol(), "选");
                assert!(emphasis.modifier.contains(Modifier::BOLD));
            }
        }
    }

    #[test]
    fn agent_layout_command_sets_padding_and_gaps_without_consuming_source_lines() {
        use crate::reader_state::{ReaderAction, ReaderEffect};

        let mut s = state();
        s.document.sections[0].text = "甲\n乙\n丙\n丁\n戊\n己\n庚\n辛".into();
        s.document.text_layout = vec![crate::book::SectionTextLayout {
            blocks: (0..8)
                .map(|n| (n * 2..n * 2 + 1, TextBlock::Prose))
                .collect(),
            ..Default::default()
        }];
        s.resize(80, 24);
        s.update(ReaderAction::ToggleDiscreet);
        s.update(ReaderAction::SetAgentTypography(
            crate::config::AgentTypography {
                margin: 0,
                paragraph_gap: 0,
            },
        ));
        s.update(ReaderAction::OpenCommand);
        for c in "layout auto".chars() {
            s.update(ReaderAction::Input(c));
        }
        assert_eq!(
            s.update(ReaderAction::Confirm),
            vec![ReaderEffect::SaveConfig]
        );
        assert_eq!(s.position, TextPosition::new(0, 0));
        assert_eq!(s.physical_row_range(), (1, 4, 8));

        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|f| draw(f, &s)).unwrap();
        let area = AgentLayout::new(s.viewport, s.config.text_width)
            .reading_body(s.agent.density, &s.config);
        let buffer = terminal.backend().buffer();
        let x = area.x;
        assert_eq!(buffer.cell((x, area.y + 1)).unwrap().symbol(), "甲");
        assert_eq!(buffer.cell((x, area.y + 2)).unwrap().symbol(), " ");
        assert_eq!(buffer.cell((x, area.y + 3)).unwrap().symbol(), "乙");
        assert_eq!(s.reading_screen().unwrap().text_chars, 4);

        s.update(ReaderAction::NextScreen);
        assert_eq!(s.position, TextPosition::new(0, 8));
        s.resize(24, 18);
        assert_eq!(s.position, TextPosition::new(0, 8));
        assert_eq!(
            AgentLayout::new(s.viewport, None)
                .reading_body(s.agent.density, &s.config)
                .width,
            20
        );
        s.update(ReaderAction::ToggleHidden);
        s.update(ReaderAction::ToggleHidden);
        assert_eq!(s.position, TextPosition::new(0, 8));
    }

    #[test]
    fn f12_clears_old_frames_in_every_approved_size_and_after_resize() {
        let mut s = state();
        s.document.title = "SECRET_TITLE".into();
        s.document.path = "C:/SECRET_PATH/book.txt".into();
        s.document.metadata.author = Some("SECRET_AUTHOR".into());
        s.document.sections[0].text = "SECRET_BODY ".repeat(1000);
        s.search_query = Some("SECRET_QUERY".into());
        s.notify("SECRET_NOTICE", NotificationKind::Error);
        let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
        for (w, h) in [(80, 24), (120, 30), (60, 18), (3, 2)] {
            terminal.backend_mut().resize(w, h);
            terminal.resize(Rect::new(0, 0, w, h)).unwrap();
            s.resize(w, h);
            s.hidden = false;
            terminal.draw(|f| draw(f, &s)).unwrap();
            s.update(crate::reader_state::ReaderAction::ToggleHidden);
            terminal.draw(|f| draw(f, &s)).unwrap();
            let screen = format!("{}", terminal.backend());
            assert!(!screen.contains("SECRET"));
            assert!(!screen.contains("book.txt"));
            assert!(!screen.contains("TypeError"));
            if w > 30 {
                assert!(screen.contains("Output folded"));
            }
        }
    }

    #[test]
    fn agent_checkpoint_receipt_never_moves_the_body() {
        let mut s = state();
        s.resize(80, 24);
        s.update(crate::reader_state::ReaderAction::ToggleDiscreet);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|f| draw(f, &s)).unwrap();
        let before = terminal.backend().buffer().clone();
        s.agent.receipt = Some("Checkpoint saved");
        s.agent.checkpoints = 1;
        terminal.draw(|f| draw(f, &s)).unwrap();
        let area = AgentLayout::new(s.viewport, s.config.text_width).body;
        for y in area.y..area.bottom() {
            for x in area.x..area.right() {
                assert_eq!(
                    before.cell((x, y)),
                    terminal.backend().buffer().cell((x, y))
                );
            }
        }
    }

    #[test]
    fn search_highlighting_distinguishes_current_and_secondary_matches_and_handles_multiline() {
        let mut state = state();
        state.search_query = Some("bright".into());
        // "bright readable text" 中 "bright" 在开头 0..6
        state.search_results = vec![
            crate::book::SearchResult {
                position: TextPosition::new(0, 0),
                end_position: TextPosition::new(0, 6),
                preview: "bright readable text".into(),
            },
            crate::book::SearchResult {
                position: TextPosition::new(0, 7),
                end_position: TextPosition::new(0, 15),
                preview: "readable".into(),
            },
        ];
        state.search_index = 0;

        let palette = Palette::terminal();
        let rendered = render_reading_lines(&state, palette);
        let has_current = rendered.iter().any(|line| {
            line.spans
                .iter()
                .any(|s| s.style == palette.search_match_current() && s.content == "bright")
        });
        assert!(
            has_current,
            "Should highlight current match with current style"
        );

        state.search_index = 1;
        let rendered_next = render_reading_lines(&state, palette);
        let has_current_next = rendered_next.iter().any(|line| {
            line.spans
                .iter()
                .any(|s| s.style == palette.search_match_current() && s.content == "readable")
        });
        assert!(
            has_current_next,
            "Should highlight match 1 as current after switching index"
        );
    }

    #[test]
    fn search_results_overlay_renders_list_with_selected_row() {
        let mut state = state();
        state.search_query = Some("test".into());
        state.search_results = vec![
            crate::book::SearchResult {
                position: TextPosition::new(0, 0),
                end_position: TextPosition::new(0, 4),
                preview: "test match 1".into(),
            },
            crate::book::SearchResult {
                position: TextPosition::new(0, 20),
                end_position: TextPosition::new(0, 24),
                preview: "test match 2".into(),
            },
        ];
        state.overlay = Overlay::SearchResults(crate::reader_state::SearchResultsNavigator {
            selection: 1,
            error: None,
        });

        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, &state)).unwrap();
        let screen = format!("{}", terminal.backend());
        assert!(screen.contains("Search Results"));
        assert!(screen.contains("test match 1"));
        assert!(screen.contains("test match 2"));
        assert!(screen.contains("2 matching results"));
    }

    #[test]
    fn immersive_mode_hides_status_and_action_bars() {
        let mut state = state();
        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).unwrap();

        // Normal mode renders title and footer progress bar
        terminal.draw(|frame| draw(frame, &state)).unwrap();
        let normal_screen = format!("{}", terminal.backend());
        assert!(normal_screen.contains("Book"));
        assert!(normal_screen.contains("Section") || normal_screen.contains("Sec"));

        // Immersive mode hides title and footer
        state.config.immersive_mode = true;
        terminal.draw(|frame| draw(frame, &state)).unwrap();
        let immersive_screen = format!("{}", terminal.backend());
        assert!(!immersive_screen.contains("《Book》"));
        assert!(!immersive_screen.contains("Section"));
    }

    #[test]
    fn bookmarks_overlay_renders_list_and_handles_empty() {
        let mut state = state();
        state.overlay = Overlay::Bookmarks(crate::reader_state::BookmarksNavigator::default());

        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).unwrap();

        // Empty state
        terminal.draw(|frame| draw(frame, &state)).unwrap();
        let empty_screen = format!("{}", terminal.backend());
        assert!(empty_screen.contains("Bookmarks"));
        assert!(empty_screen.contains("No bookmarks found"));

        // With bookmarks
        state.bookmarks = vec![crate::storage::Bookmark {
            id: "bm1".into(),
            label: "Chapter 1 Highlight".into(),
            position: TextPosition::new(0, 0),
        }];
        terminal.draw(|frame| draw(frame, &state)).unwrap();
        let populated_screen = format!("{}", terminal.backend());
        assert!(populated_screen.contains("Chapter 1 Highlight"));
        assert!(populated_screen.contains("1 saved bookmark"));
        assert!(populated_screen.contains("Enter jumps · j/k moves · d deletes · Esc closes"));
    }

    #[test]
    fn overlap_context_line_is_rendered_with_muted_style() {
        let mut state = state();
        state.pages[0].overlap_lines = 1;
        state.pages[0].lines = vec!["Context Line".into(), "New Content".into()];
        state.pages[0].anchored_lines = vec![
            crate::pagination::AnchoredLine::new("Context Line".into(), 0, 12, (0..12).collect()),
            crate::pagination::AnchoredLine::new("New Content".into(), 12, 23, (12..23).collect()),
        ];

        let palette = Palette::terminal();
        let rendered = render_reading_lines(&state, palette);
        assert_eq!(rendered.len(), 2);
        // 第 0 行是重叠行，样式应为 muted
        assert_eq!(rendered[0].spans[0].style, palette.muted());
        // 第 1 行是新内容，样式应为 body
        assert_eq!(rendered[1].spans[0].style, palette.body());
    }
}
