use super::*;
use crate::history_cell::HistoryCell;
use insta::assert_snapshot;
use pretty_assertions::assert_eq;

fn member(model: &str, stance: &str, outcome: &str) -> ConsensusMember {
    ConsensusMember {
        model: model.to_string(),
        stance: stance.to_string(),
        outcome: outcome.to_string(),
    }
}

fn consensus_item(
    status: ConsensusToolCallStatus,
    members: Vec<ConsensusMember>,
    verdict: Option<&str>,
    confidence: Option<f32>,
) -> ThreadItem {
    ThreadItem::ConsensusToolCall {
        id: "call-consensus".to_string(),
        status,
        sender_thread_id: "00000000-0000-0000-0000-000000000001".to_string(),
        question: "Should we split the oversized crate?".to_string(),
        members,
        verdict: verdict.map(str::to_string),
        confidence,
    }
}

fn cell_to_text(cell: &PlainHistoryCell) -> String {
    cell.display_lines(/*width*/ 200)
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<Vec<_>>()
                .join("")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn consensus_transcript_snapshot() {
    let racing = consensus_tool_call_cell(&consensus_item(
        ConsensusToolCallStatus::InProgress,
        vec![
            member("gpt-5.5", "architecture-first", "racing"),
            member("kimi-latest", "standards-and-safety-first", "racing"),
            member("gemma-4-31b", "delivery-first", "racing"),
        ],
        /*verdict*/ None,
        /*confidence*/ None,
    ))
    .expect("in-progress consensus renders");

    let settled = consensus_tool_call_cell(&consensus_item(
        ConsensusToolCallStatus::Completed,
        vec![
            member("gpt-5.5", "architecture-first", "answered"),
            member("kimi-latest", "standards-and-safety-first", "answered"),
            member("gemma-4-31b", "delivery-first", "timed out"),
        ],
        Some("VERDICT: split the crate\nRATIONALE: the seams are clean\nCONFIDENCE: 0.9"),
        Some(0.9),
    ))
    .expect("completed consensus renders");

    let failed = consensus_tool_call_cell(&consensus_item(
        ConsensusToolCallStatus::Failed,
        vec![
            member("gpt-5.5", "architecture-first", "failed: stream error"),
            member("kimi-latest", "standards-and-safety-first", "timed out"),
        ],
        /*verdict*/ None,
        /*confidence*/ None,
    ))
    .expect("failed consensus renders");

    let snapshot = [racing, settled, failed]
        .iter()
        .map(cell_to_text)
        .collect::<Vec<_>>()
        .join("\n\n");
    assert_snapshot!("consensus_transcript", snapshot);
}

#[test]
fn consensus_summary_covers_all_statuses() {
    assert_eq!(
        consensus_tool_call_summary(&consensus_item(
            ConsensusToolCallStatus::InProgress,
            vec![member("gpt-5.5", "architecture-first", "racing")],
            /*verdict*/ None,
            /*confidence*/ None,
        )),
        Some("Consensus quorum racing (1 members)".to_string())
    );
    assert_eq!(
        consensus_tool_call_summary(&consensus_item(
            ConsensusToolCallStatus::Completed,
            Vec::new(),
            Some("VERDICT: yes"),
            Some(0.75),
        )),
        Some("Consensus verdict (confidence 0.75)".to_string())
    );
    assert_eq!(
        consensus_tool_call_summary(&consensus_item(
            ConsensusToolCallStatus::Failed,
            Vec::new(),
            /*verdict*/ None,
            /*confidence*/ None,
        )),
        Some("Consensus failed".to_string())
    );
}
