//! Personal fork: the `consensus` quorum tool.
//!
//! The tool fans one question out to read-only member sub-agents (one per configured model, each
//! with a distinct stance), then a synthesizer merges the answers into a verdict returned to the
//! calling agent.

use anyhow::Result;
use codex_features::Feature;
use codex_models_manager::model_info::model_info_from_slug;
use codex_protocol::openai_models::ModelInfo;
use codex_protocol::openai_models::ModelVisibility;
use codex_protocol::openai_models::ModelsResponse;
use core_test_support::responses::ev_assistant_message;
use core_test_support::responses::ev_completed;
use core_test_support::responses::ev_function_call;
use core_test_support::responses::ev_response_created;
use core_test_support::responses::mount_sse_once_match;
use core_test_support::responses::sse;
use core_test_support::responses::start_mock_server;
use core_test_support::skip_if_no_network;
use core_test_support::test_codex::test_codex;
use pretty_assertions::assert_eq;
use serde_json::json;
use std::time::Duration;

const ROOT_PROMPT: &str = "please decide via quorum";
const QUESTION: &str = "Should we split the oversized crate?";
const MEMBER_A_MODEL: &str = "quorum-a";
const MEMBER_B_MODEL: &str = "quorum-b";

fn quorum_model(slug: &str) -> ModelInfo {
    let mut model = model_info_from_slug(slug);
    model.used_fallback_model_metadata = false;
    model.visibility = ModelVisibility::List;
    model
}

fn body_text(request: &wiremock::Request) -> String {
    serde_json::from_slice::<serde_json::Value>(&request.body)
        .map(|body| body.to_string())
        .unwrap_or_default()
}

fn is_member_request(request: &wiremock::Request, model: &str, stance_key: &str) -> bool {
    let body = body_text(request);
    body.contains(&format!("\"model\":\"{model}\"")) && body.contains(stance_key)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn consensus_tool_returns_synthesized_verdict() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;

    let consensus_args = serde_json::to_string(&json!({
        "question": QUESTION,
        "context": "The crate is 12k LoC.",
    }))?;
    mount_sse_once_match(
        &server,
        |request: &wiremock::Request| body_text(request).contains(ROOT_PROMPT),
        sse(vec![
            ev_response_created("root-response"),
            ev_function_call("consensus-call", "consensus", &consensus_args),
            ev_completed("root-response"),
        ]),
    )
    .await;

    mount_sse_once_match(
        &server,
        |request: &wiremock::Request| {
            is_member_request(request, MEMBER_A_MODEL, "architecture-first")
        },
        sse(vec![
            ev_response_created("member-a-response"),
            ev_assistant_message("member-a-message", "POSITION: split the crate"),
            ev_completed("member-a-response"),
        ]),
    )
    .await;
    mount_sse_once_match(
        &server,
        |request: &wiremock::Request| {
            is_member_request(request, MEMBER_B_MODEL, "standards-and-safety-first")
        },
        sse(vec![
            ev_response_created("member-b-response"),
            ev_assistant_message("member-b-message", "POSITION: keep the crate"),
            ev_completed("member-b-response"),
        ]),
    )
    .await;
    mount_sse_once_match(
        &server,
        |request: &wiremock::Request| body_text(request).contains("INDEPENDENT ANSWERS"),
        sse(vec![
            ev_response_created("synth-response"),
            ev_assistant_message("synth-message", "VERDICT: split the crate\nCONFIDENCE: 0.9"),
            ev_completed("synth-response"),
        ]),
    )
    .await;
    let root_followup = mount_sse_once_match(
        &server,
        |request: &wiremock::Request| body_text(request).contains("function_call_output"),
        sse(vec![
            ev_response_created("root-followup-response"),
            ev_assistant_message("root-followup-message", "quorum settled"),
            ev_completed("root-followup-response"),
        ]),
    )
    .await;

    let mut builder = test_codex().with_config(|config| {
        config
            .features
            .enable(Feature::Collab)
            .expect("test config should allow feature update");
        config.model_catalog_extra = Some(ModelsResponse {
            models: vec![quorum_model(MEMBER_A_MODEL), quorum_model(MEMBER_B_MODEL)],
        });
        config.consensus.enabled = true;
        config.consensus.models = vec![MEMBER_A_MODEL.to_string(), MEMBER_B_MODEL.to_string()];
    });
    let test = builder.build(&server).await?;
    test.submit_turn(ROOT_PROMPT).await?;

    let output = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(output) = root_followup.function_call_output_text("consensus-call") {
                return output;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;

    let output_json: serde_json::Value = serde_json::from_str(&output)?;
    assert_eq!(
        output_json,
        json!({
            "verdict": "VERDICT: split the crate\nCONFIDENCE: 0.9",
            "confidence": 0.9,
            "members": [
                {
                    "model": MEMBER_A_MODEL,
                    "stance": "architecture-first",
                    "outcome": "answered",
                },
                {
                    "model": MEMBER_B_MODEL,
                    "stance": "standards-and-safety-first",
                    "outcome": "answered",
                },
            ],
        })
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn consensus_tolerates_partial_member_failure() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;

    let consensus_args = serde_json::to_string(&json!({ "question": QUESTION }))?;
    mount_sse_once_match(
        &server,
        |request: &wiremock::Request| body_text(request).contains(ROOT_PROMPT),
        sse(vec![
            ev_response_created("root-response"),
            ev_function_call("consensus-call", "consensus", &consensus_args),
            ev_completed("root-response"),
        ]),
    )
    .await;

    // Member A answers; member B completes without a final message.
    mount_sse_once_match(
        &server,
        |request: &wiremock::Request| {
            is_member_request(request, MEMBER_A_MODEL, "architecture-first")
        },
        sse(vec![
            ev_response_created("member-a-response"),
            ev_assistant_message("member-a-message", "POSITION: split the crate"),
            ev_completed("member-a-response"),
        ]),
    )
    .await;
    mount_sse_once_match(
        &server,
        |request: &wiremock::Request| {
            is_member_request(request, MEMBER_B_MODEL, "standards-and-safety-first")
        },
        sse(vec![
            ev_response_created("member-b-response"),
            ev_completed("member-b-response"),
        ]),
    )
    .await;
    mount_sse_once_match(
        &server,
        |request: &wiremock::Request| body_text(request).contains("INDEPENDENT ANSWERS"),
        sse(vec![
            ev_response_created("synth-response"),
            ev_assistant_message("synth-message", "VERDICT: split the crate\nCONFIDENCE: 0.6"),
            ev_completed("synth-response"),
        ]),
    )
    .await;
    let root_followup = mount_sse_once_match(
        &server,
        |request: &wiremock::Request| body_text(request).contains("function_call_output"),
        sse(vec![
            ev_response_created("root-followup-response"),
            ev_assistant_message("root-followup-message", "quorum settled"),
            ev_completed("root-followup-response"),
        ]),
    )
    .await;

    let mut builder = test_codex().with_config(|config| {
        config
            .features
            .enable(Feature::Collab)
            .expect("test config should allow feature update");
        config.model_catalog_extra = Some(ModelsResponse {
            models: vec![quorum_model(MEMBER_A_MODEL), quorum_model(MEMBER_B_MODEL)],
        });
        config.consensus.enabled = true;
        config.consensus.models = vec![MEMBER_A_MODEL.to_string(), MEMBER_B_MODEL.to_string()];
    });
    let test = builder.build(&server).await?;
    test.submit_turn(ROOT_PROMPT).await?;

    let output = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(output) = root_followup.function_call_output_text("consensus-call") {
                return output;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;

    let output_json: serde_json::Value = serde_json::from_str(&output)?;
    assert_eq!(
        output_json,
        json!({
            "verdict": "VERDICT: split the crate\nCONFIDENCE: 0.6",
            "confidence": 0.6,
            "members": [
                {
                    "model": MEMBER_A_MODEL,
                    "stance": "architecture-first",
                    "outcome": "answered",
                },
                {
                    "model": MEMBER_B_MODEL,
                    "stance": "standards-and-safety-first",
                    "outcome": "completed without an answer",
                },
            ],
        })
    );

    Ok(())
}
