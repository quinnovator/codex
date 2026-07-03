//! Personal fork: the `consensus` quorum tool.
//!
//! Fans one question out to N read-only member sub-agents (one per configured model, each with a
//! distinct stance), waits for the quorum to settle, then runs a synthesizer sub-agent that
//! red-teams every answer and merges them into a single verdict. Members are spawned with a
//! `SubAgentSource::Other("consensus:*")` source so no completion notifications are injected into
//! the parent thread; the tool call itself blocks and aggregates. Partial member failure is
//! tolerated — one blown member becomes data, not a cancellation.

use crate::agent::AgentStatus;
use crate::agent::control::SpawnAgentOptions;
use crate::agent::status::is_final;
use crate::config::Config;
use crate::function_tool::FunctionCallError;
use crate::session::session::Session;
use crate::session::turn_context::TurnContext;
use crate::tools::context::ToolInvocation;
use crate::tools::context::ToolOutput;
use crate::tools::context::ToolPayload;
use crate::tools::context::boxed_tool_output;
use crate::tools::handlers::consensus_spec::create_consensus_tool;
use crate::tools::handlers::multi_agents_common::apply_requested_spawn_agent_model_overrides;
use crate::tools::handlers::multi_agents_common::build_agent_spawn_config;
use crate::tools::handlers::multi_agents_common::function_arguments;
use crate::tools::handlers::multi_agents_common::tool_output_code_mode_result;
use crate::tools::handlers::multi_agents_common::tool_output_json_text;
use crate::tools::handlers::multi_agents_common::tool_output_response_item;
use crate::tools::handlers::parse_arguments;
use crate::tools::registry::CoreToolRuntime;
use crate::tools::registry::ToolExecutor;
use crate::turn_timing::now_unix_timestamp_ms;
use codex_consensus::MemberAnswer;
use codex_consensus::cap_text;
use codex_consensus::member_prompt;
use codex_consensus::parse_verdict;
use codex_consensus::stance_for;
use codex_consensus::synthesizer_prompt;
use codex_protocol::ThreadId;
use codex_protocol::models::BaseInstructions;
use codex_protocol::models::PermissionProfile;
use codex_protocol::models::ResponseInputItem;
use codex_protocol::protocol::AskForApproval;
use codex_protocol::protocol::ConsensusMemberStatus;
use codex_protocol::protocol::ConsensusQuorumBeginEvent;
use codex_protocol::protocol::ConsensusQuorumEndEvent;
use codex_protocol::protocol::SessionSource;
use codex_protocol::protocol::SubAgentSource;
use codex_protocol::user_input::UserInput;
use codex_tools::ToolName;
use codex_tools::ToolSpec;
use futures::future::join_all;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value as JsonValue;
use std::sync::Arc;
use tokio::time::Duration;
use tokio::time::Instant;
use tokio::time::timeout_at;

/// Hard cap applied to each member answer and to the synthesizer verdict before either is
/// injected into a prompt or returned to the calling model (~4k tokens each).
const ANSWER_MAX_CHARS: usize = 16_000;

pub(crate) struct ConsensusHandler {
    models: Vec<String>,
}

impl ConsensusHandler {
    pub(crate) fn new(models: Vec<String>) -> Self {
        Self { models }
    }
}

impl ToolExecutor<ToolInvocation> for ConsensusHandler {
    fn tool_name(&self) -> ToolName {
        ToolName::plain("consensus")
    }

    fn spec(&self) -> ToolSpec {
        create_consensus_tool(&self.models)
    }

    fn handle(&self, invocation: ToolInvocation) -> codex_tools::ToolExecutorFuture<'_> {
        Box::pin(async move { handle_consensus(invocation).await.map(boxed_tool_output) })
    }
}

impl CoreToolRuntime for ConsensusHandler {
    fn matches_kind(&self, payload: &ToolPayload) -> bool {
        matches!(payload, ToolPayload::Function { .. })
    }
}

#[derive(Debug, Deserialize)]
struct ConsensusArgs {
    question: String,
    context: Option<String>,
}

#[derive(Debug, Serialize, PartialEq)]
pub(crate) struct ConsensusMemberReport {
    pub(crate) model: String,
    pub(crate) stance: String,
    pub(crate) outcome: String,
}

#[derive(Debug, Serialize, PartialEq)]
pub(crate) struct ConsensusResult {
    /// The synthesizer's merged verdict; `None` when synthesis failed.
    pub(crate) verdict: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) confidence: Option<f32>,
    pub(crate) members: Vec<ConsensusMemberReport>,
    /// Why synthesis produced no verdict, when it failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) synthesis_error: Option<String>,
    /// Raw member answers, included only when synthesis failed so the caller can merge itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) member_answers: Option<Vec<RawMemberAnswer>>,
}

#[derive(Debug, Serialize, PartialEq)]
pub(crate) struct RawMemberAnswer {
    pub(crate) model: String,
    pub(crate) stance: String,
    pub(crate) answer: String,
}

impl ToolOutput for ConsensusResult {
    fn log_preview(&self) -> String {
        tool_output_json_text(self, "consensus")
    }

    fn success_for_logging(&self) -> bool {
        self.verdict.is_some()
    }

    fn to_response_item(&self, call_id: &str, payload: &ToolPayload) -> ResponseInputItem {
        tool_output_response_item(call_id, payload, self, Some(true), "consensus")
    }

    fn code_mode_result(&self, _payload: &ToolPayload) -> JsonValue {
        tool_output_code_mode_result(self, "consensus")
    }
}

struct MemberRun {
    model: String,
    stance_key: String,
    thread_id: Option<ThreadId>,
    outcome: String,
    answer: Option<String>,
}

async fn handle_consensus(
    invocation: ToolInvocation,
) -> Result<ConsensusResult, FunctionCallError> {
    let ToolInvocation {
        session,
        turn,
        payload,
        call_id,
        ..
    } = invocation;
    let arguments = function_arguments(payload)?;
    let args: ConsensusArgs = parse_arguments(&arguments)?;
    if args.question.trim().is_empty() {
        return Err(FunctionCallError::RespondToModel(
            "question must be non-empty".to_string(),
        ));
    }
    let consensus_config = turn.config.consensus.clone();
    if consensus_config.models.is_empty() {
        return Err(FunctionCallError::RespondToModel(
            "no consensus quorum models are configured; set [consensus] models in config.toml"
                .to_string(),
        ));
    }

    let timeout = Duration::from_millis(consensus_config.timeout_ms);
    let base_instructions = session.get_base_instructions().await;
    let spawn_source =
        SessionSource::SubAgent(SubAgentSource::Other(format!("consensus:{call_id}")));

    let roster = consensus_config
        .models
        .iter()
        .enumerate()
        .map(|(index, model)| ConsensusMemberStatus {
            model: model.clone(),
            stance: stance_for(index).key.to_string(),
            outcome: "racing".to_string(),
        })
        .collect::<Vec<_>>();
    session
        .send_event(
            &turn,
            ConsensusQuorumBeginEvent {
                call_id: call_id.clone(),
                started_at_ms: now_unix_timestamp_ms(),
                sender_thread_id: session.thread_id,
                question: args.question.clone(),
                members: roster,
            }
            .into(),
        )
        .await;

    // Fan out: spawn one read-only member per configured model. A member that fails to spawn
    // becomes a failed quorum entry rather than aborting the call.
    let mut members = Vec::with_capacity(consensus_config.models.len());
    for (index, model) in consensus_config.models.iter().enumerate() {
        let stance = stance_for(index);
        let prompt = member_prompt(&args.question, args.context.as_deref(), stance);
        let mut member = MemberRun {
            model: model.clone(),
            stance_key: stance.key.to_string(),
            thread_id: None,
            outcome: "pending".to_string(),
            answer: None,
        };
        match spawn_quorum_agent(
            &session,
            &turn,
            &base_instructions,
            Some(model.as_str()),
            prompt,
            spawn_source.clone(),
        )
        .await
        {
            Ok(thread_id) => member.thread_id = Some(thread_id),
            Err(err) => member.outcome = format!("spawn failed: {err}"),
        }
        members.push(member);
    }

    // Wait for the whole quorum to settle (or the deadline to pass), then harvest answers.
    let deadline = Instant::now() + timeout;
    let waits = members
        .iter()
        .filter_map(|member| member.thread_id)
        .map(|thread_id| {
            let session = session.clone();
            async move {
                (
                    thread_id,
                    wait_for_final_status(&session, thread_id, deadline).await,
                )
            }
        });
    let statuses = join_all(waits).await;
    for (thread_id, status) in statuses {
        let Some(member) = members
            .iter_mut()
            .find(|member| member.thread_id == Some(thread_id))
        else {
            continue;
        };
        match status {
            AgentStatus::Completed(Some(answer)) if !answer.trim().is_empty() => {
                member.outcome = "answered".to_string();
                member.answer = Some(cap_text(&answer, ANSWER_MAX_CHARS));
            }
            AgentStatus::Completed(_) => {
                member.outcome = "completed without an answer".to_string();
            }
            AgentStatus::Errored(err) => member.outcome = format!("failed: {err}"),
            AgentStatus::PendingInit | AgentStatus::Running | AgentStatus::Interrupted => {
                member.outcome = "timed out".to_string();
            }
            AgentStatus::Shutdown | AgentStatus::NotFound => {
                member.outcome = "closed before answering".to_string();
            }
        }
        let _ = session
            .services
            .agent_control
            .shutdown_live_agent(thread_id)
            .await;
    }

    let answers: Vec<MemberAnswer> = members
        .iter()
        .filter_map(|member| {
            member.answer.as_ref().map(|answer| MemberAnswer {
                model: member.model.clone(),
                stance: member.stance_key.clone(),
                answer: answer.clone(),
            })
        })
        .collect();
    let member_statuses = members
        .iter()
        .map(|member| ConsensusMemberStatus {
            model: member.model.clone(),
            stance: member.stance_key.clone(),
            outcome: member.outcome.clone(),
        })
        .collect::<Vec<_>>();
    let end_event = |verdict: Option<String>, confidence: Option<f32>| ConsensusQuorumEndEvent {
        call_id: call_id.clone(),
        completed_at_ms: now_unix_timestamp_ms(),
        sender_thread_id: session.thread_id,
        question: args.question.clone(),
        members: member_statuses.clone(),
        verdict,
        confidence,
    };

    if answers.is_empty() {
        let outcomes = member_statuses
            .iter()
            .map(|member| format!("{} ({}): {}", member.model, member.stance, member.outcome))
            .collect::<Vec<_>>()
            .join("; ");
        session
            .send_event(&turn, end_event(None, None).into())
            .await;
        return Err(FunctionCallError::RespondToModel(format!(
            "all consensus quorum members failed: {outcomes}"
        )));
    }

    // Synthesis: one strong judge red-teams and merges. On failure, degrade gracefully by
    // returning the raw member answers so the caller can merge itself.
    let synth_prompt = synthesizer_prompt(&args.question, args.context.as_deref(), &answers);
    let synthesis = run_synthesizer(
        &session,
        &turn,
        &base_instructions,
        consensus_config.synthesizer_model.as_deref(),
        synth_prompt,
        spawn_source,
        timeout,
    )
    .await;

    let member_reports = members
        .into_iter()
        .map(|member| ConsensusMemberReport {
            model: member.model,
            stance: member.stance_key,
            outcome: member.outcome,
        })
        .collect();
    match synthesis {
        Ok(verdict_text) => {
            let verdict = parse_verdict(&verdict_text);
            let verdict_text = cap_text(&verdict.text, ANSWER_MAX_CHARS);
            session
                .send_event(
                    &turn,
                    end_event(Some(verdict_text.clone()), verdict.confidence).into(),
                )
                .await;
            Ok(ConsensusResult {
                verdict: Some(verdict_text),
                confidence: verdict.confidence,
                members: member_reports,
                synthesis_error: None,
                member_answers: None,
            })
        }
        Err(err) => {
            session
                .send_event(&turn, end_event(None, None).into())
                .await;
            Ok(ConsensusResult {
                verdict: None,
                confidence: None,
                members: member_reports,
                synthesis_error: Some(err),
                member_answers: Some(
                    answers
                        .into_iter()
                        .map(|answer| RawMemberAnswer {
                            model: answer.model,
                            stance: answer.stance,
                            answer: answer.answer,
                        })
                        .collect(),
                ),
            })
        }
    }
}

async fn run_synthesizer(
    session: &Arc<Session>,
    turn: &Arc<TurnContext>,
    base_instructions: &BaseInstructions,
    synthesizer_model: Option<&str>,
    prompt: String,
    spawn_source: SessionSource,
    timeout: Duration,
) -> Result<String, String> {
    let thread_id = spawn_quorum_agent(
        session,
        turn,
        base_instructions,
        synthesizer_model,
        prompt,
        spawn_source,
    )
    .await
    .map_err(|err| format!("synthesizer spawn failed: {err}"))?;
    let deadline = Instant::now() + timeout;
    let status = wait_for_final_status(session, thread_id, deadline).await;
    let _ = session
        .services
        .agent_control
        .shutdown_live_agent(thread_id)
        .await;
    match status {
        AgentStatus::Completed(Some(verdict)) if !verdict.trim().is_empty() => Ok(verdict),
        AgentStatus::Completed(_) => Err("synthesizer completed without a verdict".to_string()),
        AgentStatus::Errored(err) => Err(format!("synthesizer failed: {err}")),
        AgentStatus::PendingInit | AgentStatus::Running | AgentStatus::Interrupted => {
            Err("synthesizer timed out".to_string())
        }
        AgentStatus::Shutdown | AgentStatus::NotFound => {
            Err("synthesizer closed before answering".to_string())
        }
    }
}

/// Spawns one read-only consensus sub-agent (quorum member or synthesizer) and starts its turn.
async fn spawn_quorum_agent(
    session: &Arc<Session>,
    turn: &Arc<TurnContext>,
    base_instructions: &BaseInstructions,
    model: Option<&str>,
    prompt: String,
    spawn_source: SessionSource,
) -> Result<ThreadId, FunctionCallError> {
    let mut config = build_agent_spawn_config(base_instructions, turn.as_ref())?;
    if model.is_some() {
        apply_requested_spawn_agent_model_overrides(
            session,
            turn.as_ref(),
            &mut config,
            model,
            /*requested_reasoning_effort*/ None,
        )
        .await?;
    }
    constrain_quorum_agent_config(&mut config)?;

    let spawned_agent = session
        .services
        .agent_control
        .spawn_agent_with_metadata(
            config,
            vec![UserInput::Text {
                text: prompt,
                text_elements: Vec::new(),
            }],
            Some(spawn_source),
            SpawnAgentOptions {
                parent_thread_id: Some(session.thread_id),
                environments: Some(turn.environments.to_selections()),
                ..Default::default()
            },
        )
        .await
        .map_err(|err| {
            FunctionCallError::RespondToModel(format!("consensus spawn failed: {err}"))
        })?;
    Ok(spawned_agent.thread_id)
}

/// Forces the runtime constraints every consensus sub-agent runs under: read-only filesystem, no
/// approval prompts, and no recursive consensus.
fn constrain_quorum_agent_config(config: &mut Config) -> Result<(), FunctionCallError> {
    config
        .permissions
        .set_permission_profile(PermissionProfile::read_only())
        .map_err(|err| {
            FunctionCallError::RespondToModel(format!(
                "failed to set read-only sandbox for consensus agent: {err}"
            ))
        })?;
    config
        .permissions
        .approval_policy
        .set(AskForApproval::Never)
        .map_err(|err| {
            FunctionCallError::RespondToModel(format!(
                "failed to disable approvals for consensus agent: {err}"
            ))
        })?;
    config.consensus.enabled = false;
    Ok(())
}

/// Waits until `thread_id` reaches a final status or the deadline passes. A timed-out member is
/// reported as still `Running`; the caller maps non-final statuses to a timeout outcome.
async fn wait_for_final_status(
    session: &Arc<Session>,
    thread_id: ThreadId,
    deadline: Instant,
) -> AgentStatus {
    let Ok(mut status_rx) = session
        .services
        .agent_control
        .subscribe_status(thread_id)
        .await
    else {
        return session.services.agent_control.get_status(thread_id).await;
    };
    loop {
        let status = status_rx.borrow().clone();
        if is_final(&status) {
            return status;
        }
        match timeout_at(deadline, status_rx.changed()).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) => {
                return session.services.agent_control.get_status(thread_id).await;
            }
            Err(_) => return status,
        }
    }
}
