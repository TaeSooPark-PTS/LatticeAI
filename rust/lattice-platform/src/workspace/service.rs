use std::sync::Arc;

use lattice_auth::WorkspaceResolver;
use serde_json::{json, Value};

use super::constants::SHARED_GLOBAL_AREAS;
use super::memories;
use super::orgs;
use super::store::{StoreError, WorkspaceOsStore};

pub type IdentityFn = Arc<dyn Fn(Option<&str>) -> Option<String> + Send + Sync>;

#[derive(Clone)]
pub struct WorkspaceService {
    store: Arc<WorkspaceOsStore>,
    resolve_user: IdentityFn,
}

impl WorkspaceService {
    pub fn new(store: Arc<WorkspaceOsStore>, resolve_user: IdentityFn) -> Self {
        Self {
            store,
            resolve_user,
        }
    }

    pub fn store(&self) -> &WorkspaceOsStore {
        &self.store
    }

    pub fn identity(&self, user_id: Option<&str>) -> Option<String> {
        let user_id = user_id.filter(|value| !value.is_empty())?;
        if user_id.starts_with("user:") {
            return Some(user_id.to_string());
        }
        (self.resolve_user)(Some(user_id))
    }

    fn ensure_permission(
        &self,
        workspace_id: &str,
        user_id: Option<&str>,
        permission: &str,
    ) -> Result<(), StoreError> {
        let resolved = self.identity(user_id);
        if orgs::has_permission(&self.store, workspace_id, resolved.as_deref(), permission) {
            return Ok(());
        }
        Err(StoreError::Permission(format!(
            "'{}' lacks '{permission}' on workspace '{workspace_id}'",
            user_id
                .filter(|value| !value.is_empty())
                .unwrap_or("anonymous"),
        )))
    }

    pub fn resolve_read(
        &self,
        requested: Option<&str>,
        user_id: Option<&str>,
    ) -> Result<String, StoreError> {
        let workspace_id = requested
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| WorkspaceOsStore::active_workspace_id(&self.store.load_state()));
        self.ensure_permission(&workspace_id, user_id, "read")?;
        Ok(workspace_id)
    }

    pub fn resolve_write(
        &self,
        requested: Option<&str>,
        user_id: Option<&str>,
    ) -> Result<String, StoreError> {
        let workspace_id = requested
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| WorkspaceOsStore::active_workspace_id(&self.store.load_state()));
        self.ensure_permission(&workspace_id, user_id, "write")?;
        Ok(workspace_id)
    }

    pub fn authorize_record_read(
        &self,
        record: &Value,
        user_id: Option<&str>,
    ) -> Result<(), StoreError> {
        let workspace_id = record
            .get("workspace_id")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty());
        if let Some(workspace_id) = workspace_id {
            self.ensure_permission(workspace_id, user_id, "read")?;
        }
        Self::ensure_visible(record, user_id)
    }

    pub fn authorize_record_write(
        &self,
        record: &Value,
        user_id: Option<&str>,
    ) -> Result<(), StoreError> {
        self.ensure_permission(
            &WorkspaceOsStore::record_workspace(record),
            user_id,
            "write",
        )?;
        Self::ensure_visible(record, user_id)
    }

    fn ensure_visible(record: &Value, user_id: Option<&str>) -> Result<(), StoreError> {
        if WorkspaceOsStore::visible_to(record, user_id) {
            return Ok(());
        }
        let id = record.get("id").and_then(Value::as_str).unwrap_or_default();
        Err(StoreError::NotFound(id.to_string()))
    }

    pub fn authorize_memory_delete(
        &self,
        record: &Value,
        user_id: Option<&str>,
    ) -> Result<(), StoreError> {
        let resolved = self.identity(user_id);
        memories::authorize_delete(&self.store, record, user_id, resolved.as_deref())
    }

    pub fn summary(&self, user_id: Option<&str>) -> Value {
        let mut data = self.store.summary();
        data["workspace_registry"] =
            orgs::list_workspaces(&self.store, self.identity(user_id).as_deref());
        data["shared_global_areas"] = json!(SHARED_GLOBAL_AREAS);
        data
    }

    pub fn list_workspaces(&self, user_id: Option<&str>) -> Value {
        orgs::list_workspaces(&self.store, self.identity(user_id).as_deref())
    }

    pub fn get_workspace(
        &self,
        workspace_id: &str,
        user_id: Option<&str>,
    ) -> Result<Value, StoreError> {
        self.ensure_permission(workspace_id, user_id, "read")?;
        orgs::get_workspace(&self.store, workspace_id, self.identity(user_id).as_deref())
    }

    pub fn workspace_summary(
        &self,
        workspace_id: &str,
        user_id: Option<&str>,
    ) -> Result<Value, StoreError> {
        self.ensure_permission(workspace_id, user_id, "read")?;
        orgs::workspace_summary(&self.store, workspace_id, self.identity(user_id).as_deref())
    }

    pub fn create_organization_workspace(
        &self,
        name: &str,
        owner_user_id: Option<&str>,
        settings: Option<Value>,
    ) -> Result<Value, StoreError> {
        orgs::create_organization_workspace(
            &self.store,
            name,
            self.identity(owner_user_id).as_deref(),
            settings,
        )
    }

    pub fn update_workspace(
        &self,
        workspace_id: &str,
        name: Option<&str>,
        settings: Option<&Value>,
        actor: Option<&str>,
    ) -> Result<Value, StoreError> {
        orgs::update_workspace(
            &self.store,
            workspace_id,
            name,
            settings,
            self.identity(actor).as_deref(),
        )
    }

    pub fn archive_workspace(
        &self,
        workspace_id: &str,
        actor: Option<&str>,
    ) -> Result<Value, StoreError> {
        orgs::archive_workspace(&self.store, workspace_id, self.identity(actor).as_deref())
    }

    pub fn add_member(
        &self,
        workspace_id: &str,
        user_id: &str,
        role: &str,
        actor: Option<&str>,
    ) -> Result<Value, StoreError> {
        let member = self
            .identity(Some(user_id))
            .unwrap_or_else(|| user_id.to_string());
        orgs::add_member(
            &self.store,
            workspace_id,
            &member,
            role,
            self.identity(actor).as_deref(),
        )
    }

    pub fn update_member_role(
        &self,
        workspace_id: &str,
        user_id: &str,
        role: &str,
        actor: Option<&str>,
    ) -> Result<Value, StoreError> {
        let member = self
            .identity(Some(user_id))
            .unwrap_or_else(|| user_id.to_string());
        orgs::update_member_role(
            &self.store,
            workspace_id,
            &member,
            role,
            self.identity(actor).as_deref(),
        )
    }

    pub fn remove_member(
        &self,
        workspace_id: &str,
        user_id: &str,
        actor: Option<&str>,
    ) -> Result<Value, StoreError> {
        let member = self
            .identity(Some(user_id))
            .unwrap_or_else(|| user_id.to_string());
        orgs::remove_member(
            &self.store,
            workspace_id,
            &member,
            self.identity(actor).as_deref(),
        )
    }

    pub fn set_active_workspace(
        &self,
        workspace_id: &str,
        user_id: Option<&str>,
    ) -> Result<Value, StoreError> {
        orgs::set_active_workspace(&self.store, workspace_id, self.identity(user_id).as_deref())
    }
}

impl WorkspaceResolver for WorkspaceService {
    fn resolve_read_scope(
        &self,
        requested: Option<&str>,
        user: Option<&str>,
    ) -> Result<Option<String>, String> {
        self.resolve_read(requested, user)
            .map(Some)
            .map_err(|error| error.to_string())
    }

    fn resolve_write_scope(
        &self,
        requested: Option<&str>,
        user: Option<&str>,
    ) -> Result<Option<String>, String> {
        self.resolve_write(requested, user)
            .map(Some)
            .map_err(|error| error.to_string())
    }
}
