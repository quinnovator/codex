use super::*;
use pretty_assertions::assert_eq;

#[test]
fn stances_are_assigned_round_robin() {
    assert_eq!(stance_for(0), &STANCES[0]);
    assert_eq!(stance_for(3), &STANCES[3]);
    assert_eq!(stance_for(4), &STANCES[0]);
}

#[test]
fn member_prompt_includes_question_stance_and_context() {
    let prompt = member_prompt(
        "Should we split the crate?",
        Some("The crate is 12k LoC."),
        stance_for(0),
    );
    assert!(prompt.contains("Should we split the crate?"));
    assert!(prompt.contains("architecture-first"));
    assert!(prompt.contains("CONTEXT FROM THE ORCHESTRATOR:\nThe crate is 12k LoC."));
}

#[test]
fn member_prompt_omits_empty_context_block() {
    let prompt = member_prompt("Question?", Some("   "), stance_for(1));
    assert!(!prompt.contains("CONTEXT FROM THE ORCHESTRATOR"));
}

#[test]
fn synthesizer_prompt_numbers_answers_with_model_and_stance() {
    let answers = vec![
        MemberAnswer {
            model: "gpt-5.5".to_string(),
            stance: "architecture-first".to_string(),
            answer: "POSITION: split it".to_string(),
        },
        MemberAnswer {
            model: "kimi-latest".to_string(),
            stance: "delivery-first".to_string(),
            answer: "POSITION: keep it".to_string(),
        },
    ];
    let prompt = synthesizer_prompt("Split the crate?", None, &answers);
    assert!(prompt.contains("--- ANSWER 1 (model: gpt-5.5, stance: architecture-first) ---"));
    assert!(prompt.contains("--- ANSWER 2 (model: kimi-latest, stance: delivery-first) ---"));
    assert!(prompt.contains("POSITION: split it"));
}

#[test]
fn parse_verdict_extracts_trailing_confidence() {
    let verdict = parse_verdict("VERDICT: do X\nRATIONALE: because\nCONFIDENCE: 0.85");
    assert_eq!(
        verdict,
        Verdict {
            text: "VERDICT: do X\nRATIONALE: because\nCONFIDENCE: 0.85".to_string(),
            confidence: Some(0.85),
        }
    );
}

#[test]
fn parse_verdict_tolerates_missing_or_invalid_confidence() {
    assert_eq!(parse_verdict("VERDICT: do X").confidence, None);
    assert_eq!(parse_verdict("CONFIDENCE: not-a-number").confidence, None);
    assert_eq!(parse_verdict("CONFIDENCE: 1.5").confidence, None);
}

#[test]
fn cap_text_truncates_long_answers() {
    assert_eq!(cap_text("short", 10), "short");
    assert_eq!(cap_text("abcdef", 3), "abc\n[... truncated ...]");
}
