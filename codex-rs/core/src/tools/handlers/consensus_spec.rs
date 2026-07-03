use codex_tools::JsonSchema;
use codex_tools::ResponsesApiTool;
use codex_tools::ToolSpec;
use std::collections::BTreeMap;

pub(crate) fn create_consensus_tool(models: &[String]) -> ToolSpec {
    let models_list = models.join(", ");
    let properties = BTreeMap::from([
        (
            "question".to_string(),
            JsonSchema::string(Some(
                "The load-bearing question or decision to put to the quorum. Make it self-contained: members only see this question, your context, and the repository."
                    .to_string(),
            )),
        ),
        (
            "context".to_string(),
            JsonSchema::string(Some(
                "Optional context for the quorum: constraints, prior findings, file paths worth inspecting, or options already under consideration."
                    .to_string(),
            )),
        ),
    ]);

    ToolSpec::Function(ResponsesApiTool {
        name: "consensus".to_string(),
        description: format!(
            "Put one question to an independent consensus quorum and get back a synthesized verdict. Each quorum member ({models_list}) answers the same question in parallel from a distinct assigned stance, grounded by read-only repository access; a synthesizer then red-teams every answer and merges them into a single verdict with disagreements and a confidence rating. Use it for load-bearing, disputable decisions (architecture choices, migration strategies, tricky trade-offs) — not for questions with one discoverable answer. This call blocks until the quorum settles."
        ),
        strict: false,
        defer_loading: None,
        parameters: JsonSchema::object(
            properties,
            Some(vec!["question".to_string()]),
            Some(false.into()),
        ),
        output_schema: None,
    })
}
