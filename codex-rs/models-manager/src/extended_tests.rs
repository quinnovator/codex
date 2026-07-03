use std::sync::Arc;

use codex_login::AuthManager;
use codex_protocol::config_types::CollaborationModeMask;
use codex_protocol::openai_models::ModelInfo;
use codex_protocol::openai_models::ModelsResponse;
use pretty_assertions::assert_eq;
use tokio::sync::TryLockError;

use crate::extended::ExtendedModelsManager;
use crate::extended::merge_extra_models;
use crate::manager::ModelsManager;
use crate::manager::ModelsManagerFuture;
use crate::manager::RefreshStrategy;
use crate::model_info::model_info_from_slug;

#[derive(Debug)]
struct FixedModelsManager {
    models: Vec<ModelInfo>,
}

impl ModelsManager for FixedModelsManager {
    fn raw_model_catalog(
        &self,
        _refresh_strategy: RefreshStrategy,
    ) -> ModelsManagerFuture<'_, ModelsResponse> {
        Box::pin(async move {
            ModelsResponse {
                models: self.models.clone(),
            }
        })
    }

    fn get_remote_models(&self) -> ModelsManagerFuture<'_, Vec<ModelInfo>> {
        Box::pin(async move { self.models.clone() })
    }

    fn try_get_remote_models(&self) -> Result<Vec<ModelInfo>, TryLockError> {
        Ok(self.models.clone())
    }

    fn auth_manager(&self) -> Option<&AuthManager> {
        None
    }

    fn list_collaboration_modes(&self) -> Vec<CollaborationModeMask> {
        Vec::new()
    }

    fn refresh_if_new_etag(&self, _etag: String) -> ModelsManagerFuture<'_, ()> {
        Box::pin(async {})
    }
}

fn model(slug: &str) -> ModelInfo {
    let mut model = model_info_from_slug(slug);
    model.used_fallback_model_metadata = false;
    model
}

#[tokio::test]
async fn appends_extra_models_to_inner_catalog() {
    let inner = Arc::new(FixedModelsManager {
        models: vec![model("gpt-5.5")],
    });
    let extra = model("glm-latest");
    let manager = ExtendedModelsManager::new(inner, vec![extra.clone()]);

    let catalog = manager.raw_model_catalog(RefreshStrategy::Offline).await;
    assert_eq!(catalog.models, vec![model("gpt-5.5"), extra.clone()]);
    assert_eq!(
        manager.get_remote_models().await,
        vec![model("gpt-5.5"), extra]
    );
}

#[tokio::test]
async fn extra_models_override_inner_models_by_slug() {
    let inner = Arc::new(FixedModelsManager {
        models: vec![model("gpt-5.5"), model("glm-latest")],
    });
    let mut override_model = model("glm-latest");
    override_model.display_name = "GLM (local override)".to_string();
    override_model.model_provider = Some("bifrost".to_string());
    let manager = ExtendedModelsManager::new(inner, vec![override_model.clone()]);

    let models = manager.get_remote_models().await;
    assert_eq!(models, vec![model("gpt-5.5"), override_model]);
}

#[test]
fn merge_extra_models_preserves_order_and_overrides() {
    let merged = merge_extra_models(vec![model("a"), model("b")], &[model("b"), model("c")]);
    assert_eq!(merged, vec![model("a"), model("b"), model("c")]);
}
