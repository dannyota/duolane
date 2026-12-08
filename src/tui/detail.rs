use super::cells::{
    compact_tokens, display_session_id, format_duration, format_system_time, http_status_color,
    panel, status_color, token_value,
};
use super::{DIM, DIM_WHITE, PANEL_BG, RED, TEAL, WHITE, YELLOW};
use crate::monitor::snapshot::{CompletedSnapshot, MonitorSnapshot, SessionSnapshot};
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

pub(super) fn height(
    app: &super::MonitorApp,
    raw_state: &MonitorSnapshot,
    display_state: &MonitorSnapshot,
) -> u16 {
    match &app.detail {
        Some(super::DetailView::Session(_)) => 15,
        Some(super::DetailView::Request(detail)) => {
            let index = detail.index(
                app.selected_recent_snapshot_index(raw_state),
                raw_state.recent.iter().map(|request| &request.request_id),
            );
            display_state.recent.get(index).map_or(3, |request| {
                19 + u16::from(
                    request
                        .error
                        .as_deref()
                        .is_some_and(|error| !error.is_empty()),
                ) + u16::from(request.traffic_capture_path.is_some())
            })
        }
        None => 0,
    }
}

pub(super) fn session_fields(session: &SessionSnapshot) -> Vec<(&'static str, String, Color)> {
    vec![
        ("session", session.label(), WHITE),
        (
            "project",
            session.project.as_deref().unwrap_or("-").into(),
            TEAL,
        ),
        ("active requests", session.active_count.to_string(), YELLOW),
        (
            "total requests",
            session.request_count.to_string(),
            DIM_WHITE,
        ),
        ("failures", session.failure_count.to_string(), RED),
        (
            "provider",
            session.provider.as_deref().unwrap_or("-").into(),
            TEAL,
        ),
        (
            "model",
            session.model.as_deref().unwrap_or("-").into(),
            DIM_WHITE,
        ),
        (
            "effort",
            session.effort.as_deref().unwrap_or("-").into(),
            YELLOW,
        ),
        (
            "input tokens",
            compact_tokens(session.input_tokens),
            DIM_WHITE,
        ),
        (
            "output tokens",
            compact_tokens(session.output_tokens),
            DIM_WHITE,
        ),
        (
            "total tokens",
            format!(
                "{}/{}",
                compact_tokens(session.input_tokens),
                compact_tokens(session.output_tokens)
            ),
            DIM_WHITE,
        ),
        ("rate", session.rate().label(), TEAL),
        (
            "last status",
            session.last_status.clone(),
            status_color(&session.last_status),
        ),
    ]
}

pub(super) fn request_fields(request: &CompletedSnapshot) -> Vec<(&'static str, String, Color)> {
    let mut fields = vec![
        ("request", request.request_id.clone(), WHITE),
        (
            "session",
            display_session_id(request.session_id.as_deref()).to_owned(),
            TEAL,
        ),
        (
            "session seq",
            request
                .session_seq
                .map(|seq| seq.to_string())
                .unwrap_or_else(|| "-".to_string()),
            DIM_WHITE,
        ),
        ("endpoint", request.endpoint.label().into(), DIM_WHITE),
        ("started", format_system_time(request.started_at), DIM_WHITE),
        (
            "finished",
            format_system_time(request.finished_at),
            DIM_WHITE,
        ),
        (
            "status",
            request.status.label().into(),
            status_color(request.status.label()),
        ),
        (
            "http status",
            request
                .http_status
                .map(|status| status.to_string())
                .unwrap_or_else(|| "-".to_string()),
            http_status_color(request.http_status),
        ),
        (
            "model",
            request.model.as_deref().unwrap_or("-").into(),
            DIM_WHITE,
        ),
        (
            "effort",
            request.effort.as_deref().unwrap_or("-").into(),
            YELLOW,
        ),
        ("latency", format_duration(request.latency), DIM_WHITE),
        ("rate", request.rate().label(), TEAL),
        ("input tokens", token_value(request.input_tokens), DIM_WHITE),
        (
            "output tokens",
            token_value(request.output_tokens),
            DIM_WHITE,
        ),
        (
            "stream bytes",
            request.streamed_bytes.to_string(),
            DIM_WHITE,
        ),
        (
            "stream chunks",
            request.stream_chunks.to_string(),
            DIM_WHITE,
        ),
    ];
    if let Some(error) = request.error.as_deref().filter(|error| !error.is_empty()) {
        let status = fields.remove(7);
        fields.insert(1, status);
        fields.insert(2, ("detail", error.into(), YELLOW));
    }
    let provider = request.provider.as_deref().unwrap_or("-");
    if let Some(source) = &request.codex_source {
        fields.insert(1, ("provider", format!("{provider} [{source}]"), TEAL));
    } else {
        fields.insert(8, ("provider", provider.into(), TEAL));
    }
    if let Some(path) = &request.traffic_capture_path {
        fields.push(("capture", path.to_string_lossy().into_owned(), DIM_WHITE));
    }
    fields
}

pub(super) fn render_session_detail(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    state: &MonitorSnapshot,
    selected: usize,
) {
    let lines = if let Some(session) = state.sessions.get(selected) {
        session_fields(session)
            .into_iter()
            .map(|(label, value, color)| detail_line(label, value, color))
            .collect()
    } else {
        vec![Line::from(Span::styled(
            "No session selected",
            Style::default().fg(DIM),
        ))]
    };
    frame.render_widget(
        Paragraph::new(lines)
            .style(Style::default().bg(PANEL_BG))
            .block(panel("Session detail", true)),
        area,
    );
}

pub(super) fn render_request_detail(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    state: &MonitorSnapshot,
    selected: usize,
) {
    let lines = if let Some(request) = state.recent.get(selected) {
        request_fields(request)
            .into_iter()
            .map(|(label, value, color)| detail_line(label, value, color))
            .collect()
    } else {
        vec![Line::from(Span::styled(
            "No request selected",
            Style::default().fg(DIM),
        ))]
    };
    frame.render_widget(
        Paragraph::new(lines)
            .style(Style::default().bg(PANEL_BG))
            .block(panel("Request detail", true)),
        area,
    );
}

pub(super) fn detail_line<'a>(
    label: &'static str,
    value: impl Into<String>,
    value_color: Color,
) -> Line<'a> {
    Line::from(vec![
        Span::styled(format!("  {label:<16}"), Style::default().fg(DIM)),
        Span::styled(value.into(), Style::default().fg(value_color)),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitor::snapshot::MonitorSnapshot;
    use crate::monitor::{EndpointKind, MonitorHandle, mock_state};
    use crate::tui::tests::{buffer_text, draw};

    #[test]
    fn claude_detail_keeps_started_in_five_line_body() {
        let monitor = MonitorHandle::new(10);
        monitor.request_started("request-1", None, None, EndpointKind::Messages);
        monitor.provider_selected("request-1", "anthropic", "model", None);
        monitor.request_completed("request-1", 200, None, None);
        let state: MonitorSnapshot = monitor.snapshot().into();
        let detail = draw(120, 7, |frame| {
            render_request_detail(frame, frame.area(), &state, 0)
        });
        assert!(buffer_text(&detail).contains("started"));
    }

    #[test]
    fn request_detail_displays_sanitized_codex_source() {
        let monitor = MonitorHandle::new(10);
        monitor.request_started("request-1", None, None, EndpointKind::Messages);
        monitor.codex_source("request-1", "api key (from chatgpt: usage limit)\x1b");
        monitor.request_completed("request-1", 200, None, None);
        let state: MonitorSnapshot = monitor.snapshot().into();
        let state = state.for_terminal();
        let detail = draw(120, 24, |frame| {
            render_request_detail(frame, frame.area(), &state, 0)
        });
        let text = buffer_text(&detail);
        assert!(text.contains("api key (from chatgpt: usage limit)"));
        assert!(!text.contains('\x1b'));
    }

    #[test]
    fn mock_request_detail_exposes_error_and_capture_fields() {
        let state: MonitorSnapshot = mock_state().into();
        let failed = state
            .recent
            .iter()
            .position(|request| request.request_id == "req-failed-claude")
            .unwrap();

        let detail = draw(140, 22, |frame| {
            render_request_detail(frame, frame.area(), &state, failed)
        });
        let text = buffer_text(&detail);

        assert!(text.contains("req-failed-claude"), "{text}");
        assert!(text.contains("upstream connection closed"), "{text}");
        assert!(text.contains("req-failed-claude.json"), "{text}");
    }

    #[test]
    fn request_detail_renders_full_error_text() {
        let monitor = MonitorHandle::new(10);
        monitor.request_started(
            "request-1",
            Some("sess-1".to_string()),
            Some(7),
            EndpointKind::Messages,
        );
        monitor.provider_selected(
            "request-1",
            "codex",
            "gpt-5.6-sol",
            Some("high".to_string()),
        );
        monitor.request_failed("request-1", Some(502), "upstream unavailable");
        let state: MonitorSnapshot = monitor.snapshot().into();

        let detail = draw(120, 20, |frame| {
            render_request_detail(frame, frame.area(), &state, 0)
        });
        let detail_text = buffer_text(&detail);

        assert!(detail_text.contains("Request detail"), "{detail_text}");
        assert!(detail_text.contains("request-1"), "{detail_text}");
        assert!(detail_text.contains("sess-1"), "{detail_text}");
        assert!(
            detail_text.contains("upstream unavailable"),
            "{detail_text}"
        );
    }
}
