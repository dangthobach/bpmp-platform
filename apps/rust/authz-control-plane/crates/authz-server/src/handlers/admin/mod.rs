pub mod attributes;
pub mod break_glass;
pub mod catalog;
pub mod data_access_policies;
pub mod identity;
pub mod identity_profile;
pub mod identity_resolve;
pub mod policy;
pub mod rbac;
pub mod revoke;
pub mod tenant;
pub mod user_security;

use crate::state::AppState;
use axum::{
    routing::{delete, get, post, put},
    Router,
};

pub fn admin_routes() -> Router<AppState> {
    Router::new()
        // Tenant endpoints
        .route(
            "/tenants",
            post(tenant::create_tenant).get(tenant::list_tenants),
        )
        .route(
            "/tenants/:id",
            get(tenant::get_tenant)
                .put(tenant::update_tenant)
                .delete(tenant::delete_tenant),
        )
        .route("/tenants/:id/status", put(tenant::update_tenant_status))
        // Policy endpoints
        .route("/policies", post(policy::upload_policy))
        .route("/policies/:id/promote", post(policy::promote_policy))
        // Data Access Policy endpoints (P1.5: JSON Policy AST -> Rego v1)
        .route(
            "/data-access-policies",
            get(data_access_policies::list_policies).post(data_access_policies::create_policy),
        )
        .route(
            "/data-access-policies/:id",
            put(data_access_policies::update_policy),
        )
        .route(
            "/data-access-policies/:id/compile",
            post(data_access_policies::compile_policy),
        )
        .route(
            "/data-access-policies/:id/promote",
            post(data_access_policies::promote_policy),
        )
        // Break-Glass Impersonation endpoints (P1.4)
        .route(
            "/break-glass/sessions",
            get(break_glass::list_sessions).post(break_glass::create_session),
        )
        .route(
            "/break-glass/sessions/:session_id/approve",
            post(break_glass::approve_session),
        )
        .route(
            "/break-glass/sessions/:session_id/revoke",
            post(break_glass::revoke_session),
        )
        // Emergency Revoke endpoints
        .route("/revoke", post(revoke::revoke_user))
        .route("/revoke/:user_id", delete(revoke::clear_revoke))
        // RBAC endpoints (roles, permissions, resources, user_roles)
        .route("/roles", post(rbac::create_role).get(catalog::list_roles))
        .route(
            "/permissions",
            post(rbac::create_permission).get(user_security::list_permissions),
        )
        .route("/resources", get(user_security::list_resources))
        .route(
            "/users/:user_id/roles/:role_id",
            post(rbac::assign_role).delete(rbac::revoke_role),
        )
        .route("/users", get(identity::list_users))
        .route(
            "/users/:user_id/effective-permissions",
            get(user_security::get_user_effective_permissions),
        )
        .route(
            "/users/:user_id/reset-password",
            post(user_security::reset_user_password),
        )
        .route(
            "/users/:user_id/sessions",
            get(user_security::list_user_sessions),
        )
        .route(
            "/users/:user_id/sessions/:session_id",
            delete(user_security::revoke_user_session),
        )
        .route(
            "/me/preferences",
            get(user_security::get_my_preferences).put(user_security::put_my_preferences),
        )
        .route(
            "/users/by-attribute",
            get(attributes::find_users_by_attribute),
        )
        .route(
            "/users/:user_id/attributes",
            get(attributes::get_user_attributes).put(attributes::replace_user_attributes),
        )
        .route(
            "/attribute-definitions",
            get(attributes::list_attribute_definitions)
                .post(attributes::upsert_attribute_definition),
        )
        .route(
            "/identity/resolve-subject",
            post(identity_resolve::resolve_subject),
        )
        .route(
            "/identity/profiles",
            post(identity_profile::provision_profile),
        )
        .route(
            "/identity/profiles/:user_id",
            put(identity_profile::update_profile),
        )
        // Versioned authorization catalog control-plane APIs.
        .route(
            "/catalog/versions",
            get(catalog::list_versions).post(catalog::create_draft),
        )
        .route("/catalog/versions/:version_id", put(catalog::update_draft))
        .route("/catalog/entries", get(catalog::list_owner_entries))
        .route("/catalog/roles", get(catalog::list_roles))
        .route("/catalog/audit", get(catalog::list_audit))
        .route(
            "/catalog/acknowledgements",
            get(catalog::list_acknowledgements),
        )
        .route(
            "/catalog/versions/:version_id/validate",
            post(catalog::validate_version),
        )
        .route(
            "/catalog/versions/:version_id/publish",
            post(catalog::publish_version),
        )
        .route(
            "/catalog/versions/:version_id/bundle",
            get(catalog::download_bundle),
        )
        .route(
            "/catalog/owner-manifests",
            post(catalog::register_owner_manifest),
        )
}
