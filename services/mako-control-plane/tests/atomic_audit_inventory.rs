//! The service and domain live in separate crates. A new standalone event in
//! either is worth reviewing even when no route fixture yet exercises it.
use std::{collections::BTreeMap, fs, path::Path};

// Module, functions that attach an event to a mutation, standalone calls.
// The last column is restricted to reads, refusals, unchanged state and
// effects owned elsewhere (notably identity_admin_http and function tests).
// Repeated names count distinct call sites in one function or separate impls.
const INVENTORY: &[(&str, &str, &str)] = &[
    ("allowed_origins", "replace", "get authorize"),
    ("application_user", "", "request_context"),
    ("audited", "compare_and_write", ""),
    (
        "collection",
        "create_collection activate_collection publish_schema create_migration transition_migration complete_migration create_index delete_index forget_index",
        "get_collection list_collections get_migration list_indexes get_index authorize authorize",
    ),
    (
        "credentials",
        "create_public_key create_service_credential rotate_credential retire_credential initialize_signing_key rotate_signing_key create_function_secret_value rotate_function_secret_value retire_function_secret",
        "credential_metadata signing_keys function_secret_metadata authorize_role",
    ),
    ("custom_domain", "create delete verify", "authorize verify"),
    (
        "data_job",
        "create upload_import dry_run_import confirm cancel",
        "artifact_grant download_export",
    ),
    (
        "deletion",
        "request_deletion complete_revocation restore complete_restoration finalize continue_destruction continue_destruction continue_destruction",
        "",
    ),
    (
        "email_template",
        "update reset apply",
        "list get reset preview authorize",
    ),
    ("explorer", "issue revoke", "denied revoke"),
    (
        "function",
        "create_function configure deploy_version check_version_health switch_version delete_version delete_function store_bundle",
        "get_function list_functions upload_bundle list_versions get_version test_invoke logs store_bundle store_bundle authorize",
    ),
    (
        "function_schedule",
        "create update delete run_now",
        "update authorize",
    ),
    (
        "observability",
        "",
        "query_team_activity query_team_activity query_signal authorize",
    ),
    (
        "operator",
        "repair_provisioning_guarded create_quota_override change_organization_plan set_plan_exceptions grant_credit respond_to_abuse create_support_session revoke_support_session replace_quota_override revoke_quota_override restore_abuse_response create replace apply",
        "repair_provisioning_guarded inspect_project verify_support_access verify_support_access list_active_support_sessions_for_operator require_read require denied",
    ),
    (
        "operator_authentication",
        "apply_planned_change apply apply sign_in sign_out verify_current_password revoke_identity_sessions commit_recovery",
        "sign_in sign_out verify_current_password require_attempt_available revoke_identity_sessions",
    ),
    (
        "operator_control_center",
        "create_incident update_incident create_recovery_job advance_recovery_job create_activity_export create_record replace_record apply_with_activity",
        "require_global require_project denied_project allowed_project",
    ),
    (
        "organization",
        "create_organization ensure_personal_organization rename_organization invite accept_invitation mutate_member request_organization_deletion restore_organization",
        "list_organizations get_organization rename_organization invite accept_invitation list_memberships mutate_member request_organization_deletion restore_organization require_membership",
    ),
    (
        "policy",
        "create_draft validate activate_or_rollback",
        "get_policy active_policy test_examples authorize activate_or_rollback",
    ),
    (
        "project",
        "create_project commit_transfer create_environment mutate_project mutate_environment",
        "list_projects get_project get_environment authorize_mutation authorize_administration require_member",
    ),
    (
        "webhook",
        "create update delete rotate_secret resume redeliver",
        "authorize resume",
    ),
    (
        "automation_http",
        "handle_create handle_revoke handle_rotate",
        "handle_revoke",
    ),
    ("developer_auth_http", "handle_recovery_completion", ""),
    ("identity_admin_http", "", "audit_command"),
];

fn sites(source: &str, module: &str) -> (Vec<String>, Vec<String>) {
    let mut attached = Vec::new();
    let mut separate = Vec::new();
    let production = source.split("#[cfg(test)]\nmod tests").next().unwrap();
    for definition in production.split("fn ").skip(1) {
        let name = definition.split(['(', '<']).next().unwrap();
        let mut body = definition[name.len()..]
            .split_whitespace()
            .collect::<String>();
        if module == "management_http" && name == "billing_usage" {
            body = body.replace(".or_default().record(quantity)", "");
        }
        // The only qualified record calls in the test observer are test-only.
        for _ in body
            .matches(".record(")
            .chain(body.matches("AuditSink::record("))
        {
            separate.push(name.to_owned());
        }
        if name == "audited" {
            assert!(
                body.contains(".on("),
                "{module} must use the audited adapter"
            );
            continue;
        }
        let calls = [
            ".audited(",
            ".apply(event,",
            ".create(event,",
            ".replace(event,",
            ".activity_record(",
            ".apply_with_activity(",
            ".commit(self.adapter.as_ref(),write)",
            ".operator_password_authentication().complete_password_recovery(",
            "activity.stage(self.adapter.as_ref(),&mutwrite)",
        ];
        for call in calls {
            for _ in body.matches(call) {
                attached.push(name.to_owned());
            }
        }
        if module == "operator"
            && body.contains("Audit::Operator(")
            && body.contains(".on(&self.adapter)")
        {
            attached.push(name.to_owned());
        }
        if matches!(module, "allowed_origins" | "explorer") {
            for _ in body.matches("Audit::control(") {
                attached.push(name.to_owned());
            }
        }
    }
    attached.sort();
    separate.sort();
    (attached, separate)
}

#[test]
fn all_required_mutation_sites_use_the_commit_path_and_no_new_standalone_sink_calls_exist() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut expected = BTreeMap::new();
    for &(module, attached, separate) in INVENTORY {
        let sorted = |names: &str| {
            let mut names: Vec<_> = names.split_whitespace().map(str::to_owned).collect();
            names.sort();
            names
        };
        expected.insert(module.to_owned(), (sorted(attached), sorted(separate)));
    }
    for directory in [
        root.join("src"),
        root.join("../../crates/mako-control-plane/src"),
    ] {
        let mut directories = vec![directory];
        while let Some(directory) = directories.pop() {
            for entry in fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    directories.push(path);
                    continue;
                }
                if path.extension().is_none_or(|extension| extension != "rs") {
                    continue;
                }
                let module = path.file_stem().unwrap().to_str().unwrap();
                if module == "tests" || module.ends_with("_tests") {
                    continue;
                }
                let actual = sites(&fs::read_to_string(&path).unwrap(), module);
                if actual.0.is_empty() && actual.1.is_empty() {
                    continue;
                }
                assert_eq!(
                    Some(actual),
                    expected.remove(module),
                    "audit sites changed in {module}"
                );
            }
        }
    }
    assert!(expected.is_empty(), "missing audit modules {expected:?}");
}
