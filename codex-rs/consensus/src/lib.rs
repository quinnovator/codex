//! Consensus quorum prompt construction and verdict parsing.
//!
//! Personal fork feature ported from the Pi harness's plan-mode quorum: N quorum members answer
//! the same question in parallel, each arguing from a distinct assigned stance so the quorum
//! spans real axes of disagreement rather than re-rolling the same prompt. A single strong
//! synthesizer then red-teams every answer and commits to one merged verdict with a confidence
//! rating.
//!
//! This crate is pure: it owns the stances, the member/synthesizer prompt templates, and the
//! lenient parsing of the synthesizer's confidence line. The orchestration (spawning read-only
//! sub-agents, waiting, collecting answers) lives in `codex-core`'s consensus tool handler.

/// A stance a quorum member argues from. Stances are assigned round-robin by member index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stance {
    pub key: &'static str,
    pub brief: &'static str,
}

/// Stance-specialized quorum members: each argues a distinct axis so the synthesizer can borrow
/// the best of each rather than averaging near-identical answers.
pub const STANCES: [Stance; 4] = [
    Stance {
        key: "architecture-first",
        brief: "Optimize for the cleanest seams, correct layering, and long-term maintainability. Push back on shortcuts that create coupling or violate the dependency graph (lib before consumer, contract before client).",
    },
    Stance {
        key: "standards-and-safety-first",
        brief: "Optimize for honoring house rules and avoiding breakage: boundary validation, codegen discipline, breaking-change checks, and reversibility. Treat correctness as paramount.",
    },
    Stance {
        key: "delivery-first",
        brief: "Optimize for the smallest correct change that ships value fast. Minimize scope to the essential path; cut anything the goal does not require; prefer the obvious implementation.",
    },
    Stance {
        key: "test-and-observability-first",
        brief: "Optimize for verifiability: every recommendation paired with a runnable check (scoped test/lint/typecheck command), so the answer is its own test plan.",
    },
];

/// Returns the stance for the quorum member at `index`, assigned round-robin.
pub fn stance_for(index: usize) -> &'static Stance {
    &STANCES[index % STANCES.len()]
}

/// One settled quorum member answer, as input to the synthesizer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberAnswer {
    pub model: String,
    pub stance: String,
    pub answer: String,
}

/// The synthesizer's merged verdict with its optional self-rated confidence.
#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    pub text: String,
    pub confidence: Option<f32>,
}

/// Builds the prompt for one quorum member.
///
/// Members are read-only sub-agents: they may explore the repository to ground their answer, but
/// the final assistant message is the only thing the synthesizer sees, so the prompt pins a
/// compact, committed output shape.
pub fn member_prompt(question: &str, context: Option<&str>, stance: &Stance) -> String {
    let context_block = context
        .filter(|context| !context.trim().is_empty())
        .map(|context| format!("\n\nCONTEXT FROM THE ORCHESTRATOR:\n{context}"))
        .unwrap_or_default();
    let stance_key = stance.key;
    let stance_brief = stance.brief;
    format!(
        "You are one independent member of a consensus quorum. Several models are answering the same question in parallel; none of you see each other's work. A synthesizer will red-team every answer and merge the best of each, so commit to ONE opinionated answer and do not hedge.

YOUR ASSIGNED STANCE ({stance_key}): {stance_brief}
Argue the question from THIS stance specifically; let it shape your recommendation and risks. Dissent where another stance would be wrong.

You have read-only access to the repository. Ground your answer in the actual code: check the few files that matter before committing. Do not attempt to modify anything.

QUESTION:\n{question}{context_block}

Your FINAL message must be exactly this shape and under 500 words total:
POSITION: <the single approach or answer you commit to, 1-3 sentences>
RATIONALE: <why, grounded in real files/paths you inspected>
RISKS: <the weakest assumptions and likeliest failure modes of your own position>
DISSENT: <what a reasonable opposing stance would argue, and why you still disagree>"
    )
}

/// Builds the prompt for the synthesizer that red-teams and merges the quorum answers.
pub fn synthesizer_prompt(
    question: &str,
    context: Option<&str>,
    answers: &[MemberAnswer],
) -> String {
    let context_block = context
        .filter(|context| !context.trim().is_empty())
        .map(|context| format!("\n\nCONTEXT FROM THE ORCHESTRATOR:\n{context}"))
        .unwrap_or_default();
    let answers_block = answers
        .iter()
        .enumerate()
        .map(|(index, answer)| {
            let ordinal = index + 1;
            let MemberAnswer {
                model,
                stance,
                answer,
            } = answer;
            format!("--- ANSWER {ordinal} (model: {model}, stance: {stance}) ---\n{answer}")
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    format!(
        "You are the single strong synthesizer of a consensus quorum. Independent models answered the same question from distinct stances; their answers are below. First RED-TEAM each answer: name its weakest assumptions, likely failure modes, and anything that contradicts the actual code — you have read-only repository access, so verify load-bearing claims before trusting them. Then commit to ONE merged verdict that survives your own critique (never adopt an idea you just refuted), and record the real disagreements between members.

QUESTION:\n{question}{context_block}

INDEPENDENT ANSWERS:\n{answers_block}

Your FINAL message must be exactly this shape:
VERDICT: <the single merged recommendation, committed and actionable>
RATIONALE: <why this verdict survives your red-team, citing which answers contributed what>
DISAGREEMENTS: <the real, load-bearing disagreements between members and how you resolved each>
CONFIDENCE: <a number between 0 and 1>"
    )
}

/// Leniently extracts the trailing `CONFIDENCE: <0-1>` rating from the synthesizer's final
/// message. The verdict text is returned untouched; a malformed or missing confidence line is
/// simply `None` rather than an error.
pub fn parse_verdict(text: &str) -> Verdict {
    let confidence = text
        .lines()
        .rev()
        .find_map(|line| {
            let value = line.trim().strip_prefix("CONFIDENCE:")?.trim();
            value.parse::<f32>().ok()
        })
        .filter(|confidence| (0.0..=1.0).contains(confidence));
    Verdict {
        text: text.to_string(),
        confidence,
    }
}

/// Caps `text` to at most `max_chars` characters on a char boundary, appending a truncation
/// marker when trimmed. Quorum answers are model-generated and unbounded, so every answer is
/// capped before it is injected into the synthesizer prompt or returned to the calling model.
pub fn cap_text(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let capped: String = text.chars().take(max_chars).collect();
    format!("{capped}\n[... truncated ...]")
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
