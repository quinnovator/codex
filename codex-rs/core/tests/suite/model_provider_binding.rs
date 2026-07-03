//! Personal fork: per-model provider binding.
//!
//! Models loaded from `model_catalog_extra_json` can bind a `model_provider`;
//! selecting such a model must route requests through the bound provider
//! while other models keep using the session provider.

use anyhow::Result;
use codex_model_provider_info::ModelProviderInfo;
use codex_models_manager::model_info::model_info_from_slug;
use codex_protocol::models::PermissionProfile;
use codex_protocol::openai_models::ModelInfo;
use codex_protocol::openai_models::ModelVisibility;
use codex_protocol::openai_models::ModelsResponse;
use codex_protocol::protocol::AskForApproval;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::Op;
use codex_protocol::user_input::UserInput;
use core_test_support::responses::mount_sse_sequence;
use core_test_support::responses::sse_completed;
use core_test_support::responses::start_mock_server;
use core_test_support::skip_if_no_network;
use core_test_support::test_codex::TestCodex;
use core_test_support::test_codex::local_selections;
use core_test_support::test_codex::test_codex;
use core_test_support::test_codex::turn_permission_fields;
use core_test_support::wait_for_event;
use pretty_assertions::assert_eq;

const BOUND_MODEL_SLUG: &str = "glm-test";
const BOUND_PROVIDER_ID: &str = "bifrost-test";

fn bound_model_info() -> ModelInfo {
    let mut model = model_info_from_slug(BOUND_MODEL_SLUG);
    model.used_fallback_model_metadata = false;
    model.visibility = ModelVisibility::List;
    model.model_provider = Some(BOUND_PROVIDER_ID.to_string());
    model
}

fn user_turn(test: &TestCodex, text: &str, model: String) -> Op {
    let (sandbox_policy, permission_profile) =
        turn_permission_fields(PermissionProfile::read_only(), test.cwd_path());
    Op::UserInput {
        items: vec![UserInput::Text {
            text: text.to_string(),
            text_elements: Vec::new(),
        }],
        final_output_json_schema: None,
        responsesapi_client_metadata: None,
        additional_context: Default::default(),
        thread_settings: codex_protocol::protocol::ThreadSettingsOverrides {
            environments: Some(local_selections(test.config.cwd.clone())),
            approval_policy: Some(AskForApproval::Never),
            sandbox_policy: Some(sandbox_policy),
            permission_profile,
            collaboration_mode: Some(codex_protocol::config_types::CollaborationMode {
                mode: codex_protocol::config_types::ModeKind::Default,
                settings: codex_protocol::config_types::Settings {
                    model,
                    reasoning_effort: test.config.model_reasoning_effort.clone(),
                    developer_instructions: None,
                },
            }),
            ..Default::default()
        },
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bound_model_routes_requests_through_bound_provider() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let default_server = start_mock_server().await;
    let bound_server = start_mock_server().await;

    let default_mock =
        mount_sse_sequence(&default_server, vec![sse_completed("resp-default")]).await;
    let bound_mock = mount_sse_sequence(&bound_server, vec![sse_completed("resp-bound")]).await;

    let bound_base_url = format!("{}/v1", bound_server.uri());
    let mut builder = test_codex()
        .with_model("gpt-5.3-codex")
        .with_config(move |config| {
            config.model_providers.insert(
                BOUND_PROVIDER_ID.to_string(),
                ModelProviderInfo {
                    name: "Bifrost Test".to_string(),
                    base_url: Some(bound_base_url),
                    ..Default::default()
                },
            );
            config.model_catalog_extra = Some(ModelsResponse {
                models: vec![bound_model_info()],
            });
        });
    let test = builder.build(&default_server).await?;

    test.codex
        .submit(user_turn(
            &test,
            "hello",
            test.session_configured.model.clone(),
        ))
        .await?;
    wait_for_event(&test.codex, |ev| matches!(ev, EventMsg::TurnComplete(_))).await;

    core_test_support::submit_thread_settings(
        &test.codex,
        codex_protocol::protocol::ThreadSettingsOverrides {
            model: Some(BOUND_MODEL_SLUG.to_string()),
            ..Default::default()
        },
    )
    .await?;

    test.codex
        .submit(user_turn(
            &test,
            "switch to the bound model",
            BOUND_MODEL_SLUG.to_string(),
        ))
        .await?;
    wait_for_event(&test.codex, |ev| matches!(ev, EventMsg::TurnComplete(_))).await;

    let default_requests = default_mock.requests();
    assert_eq!(
        default_requests
            .iter()
            .map(|request| request.body_json()["model"].as_str().unwrap().to_string())
            .collect::<Vec<_>>(),
        vec!["gpt-5.3-codex".to_string()],
        "session provider should only serve the default model"
    );

    let bound_requests = bound_mock.requests();
    assert_eq!(
        bound_requests
            .iter()
            .map(|request| request.body_json()["model"].as_str().unwrap().to_string())
            .collect::<Vec<_>>(),
        vec![BOUND_MODEL_SLUG.to_string()],
        "bound provider should serve exactly the bound model's turn"
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_configured_reports_bound_provider_id() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let default_server = start_mock_server().await;
    let bound_server = start_mock_server().await;
    let bound_mock = mount_sse_sequence(&bound_server, vec![sse_completed("resp-bound")]).await;

    let bound_base_url = format!("{}/v1", bound_server.uri());
    let mut builder = test_codex()
        .with_model(BOUND_MODEL_SLUG)
        .with_config(move |config| {
            config.model_providers.insert(
                BOUND_PROVIDER_ID.to_string(),
                ModelProviderInfo {
                    name: "Bifrost Test".to_string(),
                    base_url: Some(bound_base_url),
                    ..Default::default()
                },
            );
            config.model_catalog_extra = Some(ModelsResponse {
                models: vec![bound_model_info()],
            });
        });
    let test = builder.build(&default_server).await?;

    assert_eq!(
        (
            test.session_configured.model.as_str(),
            test.session_configured.model_provider_id.as_str(),
        ),
        (BOUND_MODEL_SLUG, BOUND_PROVIDER_ID),
        "session configured event should report the model-bound provider id"
    );

    test.codex
        .submit(user_turn(&test, "hello", BOUND_MODEL_SLUG.to_string()))
        .await?;
    wait_for_event(&test.codex, |ev| matches!(ev, EventMsg::TurnComplete(_))).await;

    assert_eq!(
        bound_mock.requests().len(),
        1,
        "default-model turn should hit the bound provider"
    );

    Ok(())
}
