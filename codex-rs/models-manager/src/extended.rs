//! Personal fork: models manager wrapper that appends extra catalog models.
//!
//! `ExtendedModelsManager` wraps any inner [`ModelsManager`] and merges an
//! additional set of models (for example a local gateway catalog loaded from
//! `model_catalog_extra_json`) into every catalog snapshot. Unlike
//! `model_catalog_json`, which replaces the catalog with a static one and
//! disables remote refresh, this keeps the inner manager's refresh behavior
//! intact while extending the model list.

use std::sync::Arc;

use codex_login::AuthManager;
use codex_protocol::config_types::CollaborationModeMask;
use codex_protocol::openai_models::ModelInfo;
use codex_protocol::openai_models::ModelsResponse;
use tokio::sync::TryLockError;

use crate::manager::ModelsManager;
use crate::manager::ModelsManagerFuture;
use crate::manager::RefreshStrategy;
use crate::manager::SharedModelsManager;

/// Wraps an inner manager and appends extra models to its catalog.
///
/// Extra models win on slug conflicts so a local catalog entry can override
/// bundled or remote metadata for the same slug.
#[derive(Debug)]
pub struct ExtendedModelsManager {
    inner: SharedModelsManager,
    extra_models: Vec<ModelInfo>,
}

impl ExtendedModelsManager {
    pub fn new(inner: SharedModelsManager, extra_models: Vec<ModelInfo>) -> Arc<Self> {
        Arc::new(Self {
            inner,
            extra_models,
        })
    }

    fn merge(&self, models: Vec<ModelInfo>) -> Vec<ModelInfo> {
        merge_extra_models(models, &self.extra_models)
    }
}

/// Merge `extra` into `models`, replacing entries with matching slugs and
/// appending the rest in order.
pub fn merge_extra_models(mut models: Vec<ModelInfo>, extra: &[ModelInfo]) -> Vec<ModelInfo> {
    for extra_model in extra {
        match models.iter_mut().find(|m| m.slug == extra_model.slug) {
            Some(existing) => *existing = extra_model.clone(),
            None => models.push(extra_model.clone()),
        }
    }
    models
}

impl ModelsManager for ExtendedModelsManager {
    fn raw_model_catalog(
        &self,
        refresh_strategy: RefreshStrategy,
    ) -> ModelsManagerFuture<'_, ModelsResponse> {
        Box::pin(async move {
            let catalog = self.inner.raw_model_catalog(refresh_strategy).await;
            ModelsResponse {
                models: self.merge(catalog.models),
            }
        })
    }

    fn get_remote_models(&self) -> ModelsManagerFuture<'_, Vec<ModelInfo>> {
        Box::pin(async move { self.merge(self.inner.get_remote_models().await) })
    }

    fn try_get_remote_models(&self) -> Result<Vec<ModelInfo>, TryLockError> {
        Ok(self.merge(self.inner.try_get_remote_models()?))
    }

    fn auth_manager(&self) -> Option<&AuthManager> {
        self.inner.auth_manager()
    }

    fn list_collaboration_modes(&self) -> Vec<CollaborationModeMask> {
        self.inner.list_collaboration_modes()
    }

    fn refresh_if_new_etag(&self, etag: String) -> ModelsManagerFuture<'_, ()> {
        self.inner.refresh_if_new_etag(etag)
    }
}

#[cfg(test)]
#[path = "extended_tests.rs"]
mod tests;
