//! Personal fork: transcript rendering for consensus quorum tool calls.
//!
//! A consensus tool call fans one question out to stance-specialized quorum members and then
//! synthesizes a verdict. The in-progress cell shows the question and the racing roster; the
//! completed cell shows the per-member scoreboard plus a verdict preview and confidence.

use crate::history_cell::PlainHistoryCell;
use crate::render::line_utils::prefix_lines;
use crate::text_formatting::truncate_text;
use codex_app_server_protocol::ConsensusMember;
use codex_app_server_protocol::ConsensusToolCallStatus;
use codex_app_server_protocol::ThreadItem;
use ratatui::style::Stylize;
use ratatui::text::Line;
use ratatui::text::Span;

const CONSENSUS_QUESTION_PREVIEW_GRAPHEMES: usize = 160;
const CONSENSUS_VERDICT_PREVIEW_LINES: usize = 12;
const CONSENSUS_VERDICT_LINE_GRAPHEMES: usize = 240;

pub(crate) fn consensus_tool_call_cell(item: &ThreadItem) -> Option<PlainHistoryCell> {
    let ThreadItem::ConsensusToolCall {
        status,
        question,
        members,
        verdict,
        confidence,
        ..
    } = item
    else {
        return None;
    };

    let title = match status {
        ConsensusToolCallStatus::InProgress => title_line(vec![
            Span::from("Consensus quorum").bold(),
            Span::from(format!(" ({} members)", members.len())).dim(),
        ]),
        ConsensusToolCallStatus::Completed => {
            let mut spans = vec![Span::from("Consensus verdict").bold()];
            if let Some(confidence) = confidence {
                spans.push(Span::from(format!(" (confidence {confidence:.2})")).magenta());
            }
            title_line(spans)
        }
        ConsensusToolCallStatus::Failed => title_line(vec![Span::from("Consensus failed").red()]),
    };

    let mut details = Vec::new();
    if let Some(line) = question_line(question) {
        details.push(line);
    }
    details.extend(members.iter().map(member_line));
    if let Some(verdict) = verdict {
        details.extend(verdict_lines(verdict));
    }

    let mut lines: Vec<Line<'static>> = vec![title];
    if !details.is_empty() {
        lines.extend(prefix_lines(details, "  └ ".dim(), "    ".into()));
    }
    Some(PlainHistoryCell::new(lines))
}

/// One-line summary used by the agent status feed and transcript fallbacks.
pub(crate) fn consensus_tool_call_summary(item: &ThreadItem) -> Option<String> {
    let ThreadItem::ConsensusToolCall {
        status,
        members,
        confidence,
        ..
    } = item
    else {
        return None;
    };
    Some(match status {
        ConsensusToolCallStatus::InProgress => {
            format!("Consensus quorum racing ({} members)", members.len())
        }
        ConsensusToolCallStatus::Completed => match confidence {
            Some(confidence) => format!("Consensus verdict (confidence {confidence:.2})"),
            None => "Consensus verdict".to_string(),
        },
        ConsensusToolCallStatus::Failed => "Consensus failed".to_string(),
    })
}

fn title_line(mut spans: Vec<Span<'static>>) -> Line<'static> {
    let mut title = Vec::with_capacity(spans.len() + 1);
    title.push(Span::from("• ").dim());
    title.append(&mut spans);
    title.into()
}

fn question_line(question: &str) -> Option<Line<'static>> {
    let trimmed = question.trim();
    if trimmed.is_empty() {
        return None;
    }
    let preview = truncate_text(
        trimmed.lines().next().unwrap_or_default(),
        CONSENSUS_QUESTION_PREVIEW_GRAPHEMES,
    );
    Some(Line::from(Span::from(preview)))
}

fn member_line(member: &ConsensusMember) -> Line<'static> {
    let mark = match member.outcome.as_str() {
        "racing" => "… ".dim(),
        "answered" => "✓ ".green(),
        _ => "✗ ".red(),
    };
    let mut spans = vec![
        mark,
        Span::from(member.model.clone()).cyan(),
        Span::from(format!(" ({})", member.stance)).dim(),
    ];
    if member.outcome != "racing" && member.outcome != "answered" {
        spans.push(Span::from(format!(" — {}", member.outcome)).dim());
    }
    spans.into()
}

fn verdict_lines(verdict: &str) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = verdict
        .lines()
        .filter(|line| !line.trim().is_empty())
        .take(CONSENSUS_VERDICT_PREVIEW_LINES)
        .map(|line| {
            Line::from(Span::from(truncate_text(
                line,
                CONSENSUS_VERDICT_LINE_GRAPHEMES,
            )))
        })
        .collect();
    let shown = verdict
        .lines()
        .filter(|line| !line.trim().is_empty())
        .count();
    if shown > CONSENSUS_VERDICT_PREVIEW_LINES {
        lines.push(Line::from("… (verdict truncated)".dim()));
    }
    lines
}

#[cfg(test)]
#[path = "consensus_tests.rs"]
mod tests;
