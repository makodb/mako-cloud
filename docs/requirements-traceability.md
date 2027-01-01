# Requirements-to-test traceability

This matrix is the release-facing index from every scenario in the capability specs named in `scripts/validate-requirements-traceability.js` to its primary evidence. The remaining capability specs under `openspec/specs/` are not indexed here. `Automated` means the cited test executes in the repository test suites. Supporting tests may exercise more behavior than the scenario named here.

Evidence marked `(mocked backend)` runs against intercepted HTTP responses rather than a running service, so it proves client behavior and not that the server implements the scenario. Evidence marked `(end-to-end)` drives the real service binaries. A scenario whose only evidence is mocked has no automated proof that the server side works.

Run `npm run validate:traceability` whenever a scenario or row changes. The validator requires a one-to-one match with the scenario headings in those specs and verifies every cited file exists. Row IDs are positional — `CP-07` is the seventh scenario in the control-plane spec — so inserting a scenario mid-spec renumbers every row after it.

## Cloud / control plane

| ID | Scenario | Primary automated evidence | Status |
| --- | --- | --- | --- |
| CP-01 | Owner invites a developer | `crates/mako-control-plane/src/organization.rs::owner_invites_developer_and_viewer_mutation_is_denied_and_audited` | Automated |
| CP-02 | Viewer attempts mutation | `crates/mako-control-plane/src/organization.rs::owner_invites_developer_and_viewer_mutation_is_denied_and_audited` | Automated |
| CP-03 | A developer creates an individual project | `crates/mako-smoke/tests/personal_space.rs::a_developer_creates_individual_projects_in_a_personal_space` (end-to-end) | Automated |
| CP-04 | A personal space refuses members and deletion | `crates/mako-control-plane/src/organization.rs::a_personal_space_is_created_once_and_refuses_members_and_deletion` and `crates/mako-smoke/tests/personal_space.rs::a_developer_creates_individual_projects_in_a_personal_space` (end-to-end) | Automated |
| CP-05 | Project provisioning succeeds | `crates/mako-provisioning/src/bootstrap.rs::activates_only_after_every_resource_is_ready_and_hides_suspended_endpoints` | Automated |
| CP-06 | Provisioning fails | `crates/mako-provisioning/src/workflow.rs::retryable_failure_is_compensated_and_can_resume_idempotently` | Automated |
| CP-07 | Created project converges without caller action | `crates/mako-smoke/tests/sample_app.rs::a_developer_builds_a_sample_app_and_an_application_user_replicates_through_it` (end-to-end) | Automated |
| CP-08 | A project is renamed | `crates/mako-control-plane/src/project.rs::a_project_is_renamed_and_transferred_between_owners_it_administers` and `apps/console/test-e2e/project-home.spec.ts::renaming a project confirms, patches the name, and shows it everywhere` (mocked backend) | Automated |
| CP-09 | A project is transferred between owners | `crates/mako-smoke/tests/project_transfer.rs::a_project_is_transferred_between_a_personal_space_and_a_team` (end-to-end) | Automated |
| CP-10 | A stranded resource is reconciled | `services/mako-control-plane/src/graph.rs::the_worker_gives_stranded_records_a_workflow_and_never_activates_without_limits`, `crates/mako-provisioning/src/workflow.rs::stranded_records_are_enqueued_and_retryable_failures_retried_with_a_ceiling`, `crates/mako-provisioning/src/workflow.rs::listing_pages_through_every_workflow_including_reconciliation_ids`, `crates/mako-control-plane/src/organization.rs::all_organizations_pages_past_the_first_hundred`, and `crates/mako-control-plane/src/project.rs::project_and_environment_listings_page_past_the_first_hundred` | Automated |
| CP-11 | Developer signs in during a tenant database outage | `crates/mako-smoke/tests/control_outage.rs::control_operations_continue_while_the_data_plane_is_unavailable` (end-to-end) | Automated |
| CP-12 | Operator diagnoses a data-plane outage | `services/mako-control-plane/src/graph.rs::operator_authenticates_and_inspects_control_state_while_the_data_plane_is_unavailable` | Automated |
| CP-13 | Control authority is unavailable | `crates/mako-smoke/tests/control_outage.rs::control_plane_refuses_to_serve_when_its_control_authority_is_unavailable` (end-to-end) and `scripts/validate-public-beta-caddy.js` | Automated |
| CP-14 | Resource is changed through API | `crates/mako-control-plane/src/management_access.rs::console_and_automation_paths_share_validation_and_rbac_outcomes` | Automated |
| CP-15 | Compatible schema version is published | `crates/mako-control-plane/src/collection.rs::compatible_publication_succeeds_and_incompatible_change_requires_migration` | Automated |
| CP-16 | Incompatible schema is submitted directly | `crates/mako-control-plane/src/collection.rs::compatible_publication_succeeds_and_incompatible_change_requires_migration` | Automated |
| CP-17 | Created collection accepts document traffic | `crates/mako-documents/src/collection.rs::installed_metadata_becomes_resolvable_and_replays_as_unchanged` and `crates/mako-smoke/tests/happy_path.rs::application_happy_path_succeeds_against_the_real_services` (end-to-end) | Automated |
| CP-18 | Data plane cannot record the collection | `crates/mako-control-plane/src/collection.rs::created_collection_stays_pending_until_activated_and_activation_is_idempotent` | Automated |
| CP-19 | Created index answers document queries | `crates/mako-smoke/tests/database_service.rs::an_application_user_authenticates_reads_writes_and_queries_their_own_data` (end-to-end) | Automated |
| CP-20 | Administrator tests a policy | `crates/mako-control-plane/src/policy.rs::draft_validation_testing_activation_and_rollback_report_epochs` | Automated |
| CP-21 | Activated policy governs document traffic | `crates/mako-smoke/tests/sample_app.rs::a_developer_builds_a_sample_app_and_an_application_user_replicates_through_it` (end-to-end) | Automated |
| CP-22 | Data plane cannot record the policy | `crates/mako-smoke/tests/sample_app.rs::policy_activation_fails_when_the_data_plane_cannot_record_it` (end-to-end) | Automated |
| CP-23 | Service credential is created | `crates/mako-control-plane/src/credentials.rs::credentials_keys_and_function_secrets_rotate_without_persistent_plaintext` | Automated |
| CP-24 | New environment obtains its first signing key | `crates/mako-smoke/tests/sample_app.rs::a_developer_builds_a_sample_app_and_an_application_user_replicates_through_it` (end-to-end) | Automated |
| CP-25 | Support operator inspects a user | `crates/mako-control-plane/src/application_user.rs::organization_roles_become_identity_permissions_and_core_service_audits_denials` | Automated |
| CP-26 | Developer promotes a function version | `crates/mako-control-plane/src/function.rs::deploy_promote_rollback_test_logs_and_delete_follow_safe_lifecycle` | Automated |
| CP-27 | Project reaches a hard quota | `crates/mako-gateway/src/quota.rs::hard_limits_rate_limits_and_retry_advice_are_stable` | Automated |
| CP-28 | A member inspects usage for a period | `crates/mako-smoke/tests/telemetry_pipeline.rs::observed_events_and_usage_reach_the_management_api` (end-to-end) | Automated |
| CP-29 | A function's printed line is retained | `crates/mako-smoke/tests/edge_function.rs::deployed_function_is_served_through_the_edge_gateway` (end-to-end) | Automated |
| CP-30 | A sensitive-looking value is masked before storage | `services/mako-telemetry-query/src/main.rs::a_project_log_is_scrubbed_before_it_is_stored` and `crates/mako-audit/src/redaction.rs::log_scrubbing_masks_emails_and_credentials_but_not_ordinary_text` | Automated |
| CP-31 | Policy version is activated | `crates/mako-control-plane/src/policy.rs::draft_validation_testing_activation_and_rollback_report_epochs` | Automated |
| CP-32 | Operator opens support access | `crates/mako-control-plane/src/operator.rs::operator_permissions_scope_repairs_abuse_and_expiring_support` | Automated |
| CP-33 | Project deletion is requested | `crates/mako-control-plane/src/deletion.rs::deletion_revokes_restores_and_destroys_in_durable_order` | Automated |
| CP-34 | Grace period expires | `crates/mako-control-plane/src/deletion.rs::deletion_revokes_restores_and_destroys_in_durable_order` | Automated |

## Billing / metering

| ID | Scenario | Primary automated evidence | Status |
| --- | --- | --- | --- |
| BM-01 | A batch is delivered twice | `services/mako-telemetry-query/src/main.rs::durable_source_offsets_are_idempotent_and_conflict_on_changed_replay`, `crates/mako-telemetry-client/src/lib.rs::a_failed_batch_retries_under_its_own_offset` | Automated |
| BM-02 | The ledger store is unavailable | `services/mako-data-plane/src/telemetry.rs::stored_size_and_user_count_are_marked_and_sampled_independently` (records against an unreachable endpoint) and `crates/mako-smoke/tests/telemetry_pipeline.rs::observed_events_and_usage_reach_the_management_api` (end-to-end) | Automated |
| BM-03 | Use is lost under pressure | `services/mako-telemetry-query/src/main.rs::a_checkpoint_is_compared_against_the_ledger_and_material_divergence_alerts` | Automated |
| BM-04 | Storage is billed for a period | `crates/mako-billing/src/rating.rs::samples_of_a_level_average_instead_of_multiplying_the_charge` | Automated |
| BM-05 | An idle tenant is not resampled | `services/mako-data-plane/src/telemetry.rs::a_marked_tenant_is_sampled_once_and_not_again_until_the_interval_passes` | Automated |
| BM-06 | A developer reads their usage | `crates/mako-smoke/tests/telemetry_pipeline.rs::observed_events_and_usage_reach_the_management_api` (end-to-end) | Automated |
| BM-07 | The two disagree | `services/mako-telemetry-query/src/main.rs::a_checkpoint_is_compared_against_the_ledger_and_material_divergence_alerts` and `services/mako-telemetry-query/src/main.rs::a_replayed_checkpoint_batch_does_not_alert_twice` | Automated |

## Billing / plans and entitlements

| ID | Scenario | Primary automated evidence | Status |
| --- | --- | --- | --- |
| BP-01 | A plan's terms change | `crates/mako-control-plane/src/organization.rs::an_invoice_closes_exactly_once_and_reads_back_unchanged` | Automated |
| BP-02 | A team changes plan mid-period | `crates/mako-control-plane/src/model.rs::plan_changes_leave_stretches_a_billing_period_can_be_split_by` and `crates/mako-billing/src/rating.rs::an_upgrade_mid_month_prorates_the_base_and_the_flow_allowances` | Automated |
| BP-03 | Two tenants on different plans | `crates/mako-gateway/src/quota.rs::an_installed_policy_applies_to_one_tenant_and_the_default_to_the_rest` | Automated |
| BP-04 | An operator raises a tenant's limit | `crates/mako-control-plane/src/operator.rs::plan_exceptions_replace_as_a_set_and_expired_ones_are_not_in_force` | Automated |
| BP-05 | Plan resolution fails | `crates/mako-gateway/src/quota.rs::an_installed_policy_applies_to_one_tenant_and_the_default_to_the_rest` | Automated |

## Billing / invoicing and balance

| ID | Scenario | Primary automated evidence | Status |
| --- | --- | --- | --- |
| BI-01 | A finalized invoice is recomputed | `crates/mako-billing/src/rating.rs::one_segment_covering_the_period_rates_exactly_like_the_unsegmented_period` and `crates/mako-control-plane/src/organization.rs::an_invoice_closes_exactly_once_and_reads_back_unchanged` | Automated |
| BI-02 | Prices change after a period closes | `crates/mako-control-plane/src/organization.rs::an_invoice_closes_exactly_once_and_reads_back_unchanged` | Automated |
| BI-03 | The plan changed mid-period | `crates/mako-billing/src/rating.rs::an_upgrade_mid_month_prorates_the_base_and_the_flow_allowances` and `crates/mako-billing/src/rating.rs::a_level_prorates_its_charge_by_the_time_it_was_held` | Automated |
| BI-04 | Two projects share a metered resource charge | `crates/mako-billing/src/rating.rs::project_costs_split_usage_without_repeating_the_base_fee` | Automated |
| BI-05 | Allocated costs require rounding | `crates/mako-billing/src/rating.rs::project_allocation_preserves_rounding_and_handles_large_quantities` and `crates/mako-billing/src/rating.rs::free_and_unused_projects_have_no_allocated_costs` | Automated |
| BI-06 | Project billing is read without mutation | `crates/mako-smoke/tests/telemetry_pipeline.rs::observed_events_and_usage_reach_the_management_api` (end-to-end) and `packages/management-sdk/test/client.test.mjs::project billing reads the selected project without reading an owner's bill` (mocked SDK transport; GET-only project request) | Automated |
| BI-07 | Caller lacks developer access | `crates/mako-smoke/tests/telemetry_pipeline.rs::observed_events_and_usage_reach_the_management_api` (end-to-end) -- rejects anonymous and application credentials on the project billing route | Automated |
| BI-08 | Use accrues beyond any credit | `apps/console/test-e2e/management-workflows.spec.ts` (mocked backend) -- asserts the negative balance is shown and marked, never clamped | Automated |
| BI-09 | A balance is explained | `crates/mako-smoke/tests/telemetry_pipeline.rs::observed_events_and_usage_reach_the_management_api` (end-to-end; live bill and period queries) | Automated |
| BI-10 | An operator grants credit | `crates/mako-control-plane/src/operator.rs::a_credit_is_granted_exactly_once_and_totals_are_the_sum_of_grants` | Automated |
| BI-11 | A closed period is read during a month with use | `services/mako-control-plane/src/management_http.rs::a_closed_period_and_the_live_bill_report_the_same_balance` and `services/mako-control-plane/src/management_http.rs::the_balance_is_credits_minus_closed_and_live_charges_unclamped` | Automated |
| BI-12 | A bill is displayed | `crates/mako-smoke/tests/telemetry_pipeline.rs::observed_events_and_usage_reach_the_management_api` (end-to-end) and `apps/console/test-e2e/management-workflows.spec.ts` (mocked backend) | Automated |
| BI-13 | A tenant's balance is deeply negative | `scripts/validate-no-collection.js` (proves no enforcement path reads the balance) | Automated |
| BI-14 | A component attempts collection | `scripts/validate-no-collection.js` | Automated |
| BI-15 | The beta ends | `scripts/validate-no-collection.js` (no conversion mechanism exists to find) | Automated |
| BI-16 | Usage exceeds sixteen thousand records | `crates/mako-smoke/tests/telemetry_pipeline.rs::observed_events_and_usage_reach_the_management_api` (end-to-end) and `services/mako-control-plane/src/management_http.rs::billing_pages_large_histories_with_exact_segment_totals_and_averages` | Automated |
| BI-17 | A later usage page fails | `services/mako-control-plane/src/management_http.rs::billing_never_returns_partial_totals_after_a_late_page_failure` | Automated |
| BI-18 | A billing period has expired from retention | `services/mako-control-plane/src/management_http.rs::billing_reports_partial_retention_and_skips_fully_expired_periods` | Automated |


## Developer registration and wait list

| ID | Scenario | Primary automated evidence | Status |
| --- | --- | --- | --- |
| DR-01 | New visitor registers | `crates/mako-control-plane/src/developer_workflow.rs::hosted_registration_waitlist_approval_and_recovery_are_isolated` | Automated |
| DR-02 | Existing email is submitted again | `crates/mako-control-plane/src/developer_workflow.rs::hosted_registration_waitlist_approval_and_recovery_are_isolated` | Automated |
| DR-03 | Registration is abusive or over limit | `crates/mako-control-plane/src/developer_workflow.rs::registration_is_disabled_without_mail_and_password_work_is_bounded` | Automated |
| DR-04 | Password does not satisfy the policy | `crates/mako-control-plane/src/developer_workflow.rs::a_weak_password_is_refused_alike_for_known_and_unknown_addresses` and `services/mako-control-plane/src/graph.rs::hosted_registration_reaches_the_product_through_the_public_and_operator_routes` | Automated |
| DR-05 | Applicant verifies within the token lifetime | `crates/mako-control-plane/src/developer_workflow.rs::hosted_registration_waitlist_approval_and_recovery_are_isolated` | Automated |
| DR-06 | Verification token is invalid, expired, or replayed | `crates/mako-control-plane/src/developer_workflow.rs::hosted_registration_waitlist_approval_and_recovery_are_isolated` | Automated |
| DR-07 | Applicant requests another verification message | `crates/mako-control-plane/src/developer_registration.rs::cleanup_is_bounded_and_removes_only_expired_records` | Automated |
| DR-08 | Wait-listed applicant signs in | `crates/mako-control-plane/src/developer_workflow.rs::hosted_registration_waitlist_approval_and_recovery_are_isolated` | Automated |
| DR-09 | Wait-listed session calls a product route | `crates/mako-control-plane/src/developer_identity.rs::persistent_authority_rejects_stale_active_claims_and_epochs` and `services/mako-control-plane/src/graph.rs::hosted_registration_reaches_the_product_through_the_public_and_operator_routes` | Automated |
| DR-10 | Applicant inspects wait-list status | `crates/mako-control-plane/src/developer_workflow.rs::hosted_registration_waitlist_approval_and_recovery_are_isolated` | Automated |
| DR-11 | Active developer signs in after approval | `crates/mako-control-plane/src/developer_workflow.rs::hosted_registration_waitlist_approval_and_recovery_are_isolated` | Automated |
| DR-12 | Stale token claims active status | `crates/mako-control-plane/src/developer_identity.rs::persistent_authority_rejects_stale_active_claims_and_epochs` | Automated |
| DR-13 | Password recovery completes | `crates/mako-control-plane/src/developer_workflow.rs::hosted_registration_waitlist_approval_and_recovery_are_isolated` | Automated |
| DR-14 | Recovery password does not satisfy the policy | `crates/mako-control-plane/src/developer_workflow.rs::recovery_refuses_a_weak_password_without_spending_the_token` | Automated |
| DR-15 | Operator reviews pending applicants | `services/mako-control-plane/src/graph.rs::hosted_registration_reaches_the_product_through_the_public_and_operator_routes` and `apps/console/test-e2e/developer-registration-waitlist.spec.ts` (mocked backend) | Automated |
| DR-16 | Operator approves an applicant | `crates/mako-control-plane/src/developer_workflow.rs::hosted_registration_waitlist_approval_and_recovery_are_isolated` and `apps/console/test-e2e/developer-registration-waitlist.spec.ts` (mocked backend) | Automated |
| DR-17 | Operator rejects an applicant | `services/mako-control-plane/src/graph.rs::hosted_registration_reaches_the_product_through_the_public_and_operator_routes` and `apps/console/test-e2e/developer-registration-waitlist.spec.ts` (mocked backend) | Automated |
| DR-18 | Two operators decide concurrently | `crates/mako-control-plane/src/developer_registration.rs::concurrent_decisions_have_one_winner_and_stable_indexes` | Automated |
| DR-19 | Unauthorized actor calls a review route | `services/mako-control-plane/src/graph.rs::local_graph_composes_all_dependencies_and_probes_data_plane` | Automated |
| DR-20 | Approved identity has an old wait-list session | `crates/mako-control-plane/src/developer_workflow.rs::hosted_registration_waitlist_approval_and_recovery_are_isolated` | Automated |
| DR-21 | Active identity is disabled | `crates/mako-control-plane/src/developer_registration.rs::account_lifecycle_is_explicit_and_advances_authority` | Automated |
| DR-22 | Newly active developer enters the product | `services/mako-control-plane/src/graph.rs::hosted_registration_reaches_the_product_through_the_public_and_operator_routes` and `apps/console/test-e2e/developer-registration-waitlist.spec.ts` (mocked backend) | Automated |
| DR-23 | Hosted mail is not configured | `crates/mako-config/src/lib.rs::developer_registration_is_deny_by_default_and_requires_protected_mail` | Automated |
| DR-24 | Approval notice delivery fails temporarily | `crates/mako-control-plane/src/developer_workflow.rs::durable_worker_claims_and_delivers_each_outbox_record_once` | Automated |
| DR-25 | Control plane restarts with pending applicants | `crates/mako-control-plane/src/developer_registration.rs::registration_is_atomic_unique_and_recovers_from_restart` | Automated |
| DR-26 | Existing deployment is migrated | `crates/mako-control-plane/src/developer_registration.rs::legacy_migration_is_resumable_and_refuses_email_collisions` | Automated |
| DR-27 | Tenant RocksDB is unavailable | `crates/mako-smoke/tests/control_outage.rs::control_operations_continue_while_the_data_plane_is_unavailable` (end-to-end) | Automated |
| DR-28 | Visitor opens the hosted sign-in page | `apps/console/test-e2e/developer-registration-waitlist.spec.ts` (mocked backend) | Automated |
| DR-29 | Operator approves from the console | `services/mako-control-plane/src/graph.rs::hosted_registration_reaches_the_product_through_the_public_and_operator_routes` and `apps/console/test-e2e/developer-registration-waitlist.spec.ts` (mocked backend) | Automated |
| DR-30 | Public caller probes a private identity route | `services/mako-control-plane/src/graph.rs::local_graph_composes_all_dependencies_and_probes_data_plane` and `scripts/validate-public-beta-caddy.js` | Automated |
| DR-31 | Operator monitors wait-list health | `services/mako-control-plane/src/developer_metrics.rs::rendered_metrics_have_only_bounded_aggregate_labels` and `scripts/validate-observability-assets.js` | Automated |
| DR-32 | Accepted preview remains open over time | `scripts/test/public-beta-preview-admission-guard.test.js` | Automated |
| DR-33 | Operator manually pauses public preview | `scripts/test/public-beta-preview-admission-guard.test.js` | Automated |
| DR-34 | Persistent preview safety binding drifts | `scripts/test/public-beta-preview-admission-guard.test.js` | Automated |

## Functions / edge runtime

| ID | Scenario | Primary automated evidence | Status |
| --- | --- | --- | --- |
| ER-01 | TypeScript function handles a request | `packages/cli/test/compatibility.integration.mjs::the pinned local runtime supports the qualified edge-function API surface` | Automated |
| ER-02 | Unsupported runtime feature is used | `crates/mako-control-plane/src/function_bundle.rs::unresolved_imports_and_oversized_sources_return_sanitized_diagnostics` | Automated |
| ER-03 | New version passes validation | `crates/mako-control-plane/src/function_bundle.rs::source_archives_are_deterministic_across_input_order` | Automated |
| ER-04 | Rollback is requested | `crates/mako-control-plane/src/function.rs::deploy_promote_rollback_test_logs_and_delete_follow_safe_lifecycle` | Automated |
| ER-05 | Protected function is called without a token | `crates/mako-edge-gateway/src/lib.rs::jwt_and_request_limit_fail_before_user_code` | Automated |
| ER-06 | Public webhook function is called | `crates/mako-edge-gateway/src/lib.rs::explicit_public_route_keeps_admission_and_audit_context` | Automated |
| ER-07 | Function reads application data | `packages/edge-sdk/test/client.test.mjs::auth and document clients automatically propagate the verified caller` | Automated |
| ER-08 | Function performs privileged maintenance | `packages/edge-sdk/test/client.test.mjs::service access is explicit, uses a separate route, and carries mandatory audit context` | Automated |
| ER-09 | Secret is created | `crates/mako-control-plane/src/credentials.rs::credentials_keys_and_function_secrets_rotate_without_persistent_plaintext` | Automated |
| ER-10 | Function logs a known secret | `packages/cli/test/serve.test.mjs::runtime output redaction covers every exact active secret` | Automated |
| ER-11 | Function exceeds CPU limit | `crates/mako-edge-runtime/src/lib.rs::every_resource_limit_returns_a_stable_correlation_aware_code` | Automated |
| ER-12 | Function attempts undeclared secret access | `crates/mako-edge-runtime/src/lib.rs::only_exact_declared_secret_versions_reach_the_worker_factory` | Automated |
| ER-13 | Nearest region is unavailable | `crates/mako-edge-gateway/src/lib.rs::nearest_healthy_selected_region_fails_over_without_using_unauthorized_health` | Automated |
| ER-14 | Invocation fails | `crates/mako-edge-runtime/src/lib.rs::crash_recovery_and_clean_recycling_create_new_generations` | Automated |
| ER-15 | Developer serves a function locally | `packages/cli/test/serve.test.mjs::local serve maps only declared environment and secret values into the pinned runtime` | Automated |
| ER-16 | Function attempts to run past its wall limit | `packages/cli/test/adversarial.integration.mjs::the pinned runtime contains adversarial failures within one project worker` | Automated |
| ER-17 | A declared host is reachable and an undeclared one is not | `crates/mako-smoke/tests/edge_function.rs::deployed_function_is_served_through_the_edge_gateway` | Automated |
| ER-18 | An undeclared deployment stays deny-all | `crates/mako-control-plane/src/runtime_backend.rs::declared_egress_hosts_reach_the_manifest_verbatim_and_absent_stays_deny_all` | Automated |
| ER-19 | An invalid declaration is refused before deployment | `crates/mako-control-plane/src/function.rs::allowed_hosts_accept_public_dns_names_and_refuse_everything_else` | Automated |
| ER-20 | Local serving honours the same declaration | `packages/cli/test/serve.test.mjs::an allowed host must be a DNS name a hosted deployment would accept` | Automated |
| ER-21 | The declaration is reviewable and bodies are not logged | `packages/cli/test/functions.test.mjs::functions deploy --allow-host sends a sorted declaration, and omits the field entirely when absent` | Automated |
| ER-22 | Retrying a browser write | `services/mako-edge-gateway/src/http.rs::public_function_headers_preserve_replay_conditions_without_platform_provenance`, `services/mako-edge-gateway/src/http.rs::forwarding_keeps_duplicate_condition_values_for_function_validation` | Automated |

## Identity / project auth

| ID | Scenario | Primary automated evidence | Status |
| --- | --- | --- | --- |
| PA-01 | Same email is used in two projects | `crates/mako-identity/src/store.rs::normalized_email_is_unique_per_tenant_and_independent_across_projects` | Automated |
| PA-02 | User signs up successfully | `crates/mako-identity/src/signup.rs::signup_is_enumeration_safe_and_verification_is_single_use` | Automated |
| PA-03 | Password recovery is requested | `crates/mako-identity/src/recovery.rs::recovery_is_enumeration_safe_single_use_and_revokes_sessions` | Automated |
| PA-04 | Valid access token is presented | `crates/mako-identity/src/access_token.rs::issued_token_contains_every_required_scoped_claim_and_valid_signature` | Automated |
| PA-05 | Token targets another project | `crates/mako-gateway/src/token_verifier.rs::verifies_every_boundary_and_rejects_cross_project_tokens` | Automated |
| PA-06 | Session refresh succeeds | `crates/mako-identity/src/session_store.rs::refresh_state_persists_rotates_and_revokes_on_replay` | Automated |
| PA-07 | Rotated token is replayed | `crates/mako-identity/src/session_store.rs::a_credential_consumed_two_rotations_ago_revokes_the_family` and `crates/mako-identity/src/session_store.rs::refresh_state_persists_rotates_and_revokes_on_replay` | Automated |
| PA-08 | Refresh races its own rotation | `crates/mako-identity/src/session_store.rs::refresh_state_persists_rotates_and_revokes_on_replay` | Automated |
| PA-09 | An older consumed credential is presented | `crates/mako-identity/src/session_store.rs::an_older_consumed_credential_is_a_replay_even_inside_the_grace_window` and `crates/mako-identity/src/session_store.rs::a_credential_consumed_two_rotations_ago_revokes_the_family` | Automated |
| PA-10 | An unknown credential is presented | `crates/mako-identity/src/session_store.rs::a_credential_no_family_issued_is_invalid_and_revokes_nothing` | Automated |
| PA-11 | Administrator disables a user | `crates/mako-identity/src/lifecycle.rs::lifecycle_changes_revoke_sessions_and_publish_one_ordered_stream` | Automated |
| PA-12 | User edits profile metadata | `crates/mako-identity/src/records.rs::records_retain_project_environment_scope_and_separate_metadata` | Automated |
| PA-13 | A function sets app metadata under a service credential | `services/mako-data-plane/src/service_user_http.rs::a_read_composes_the_next_claim_and_the_epoch_it_read_guards_the_write` and `crates/mako-smoke/tests/rational.rs::rationals_own_model_serves_a_household_over_http` (end-to-end) | Automated |
| PA-14 | Public credential is used without a user session | `crates/mako-gateway/src/replication.rs::authorizes_public_user_context_and_returns_retryable_quota_errors` | Automated |
| PA-15 | Service credential is rotated | `crates/mako-identity/src/project_credentials.rs::credentials_are_one_time_scoped_rotatable_and_public_keys_never_bypass` | Automated |
| PA-16 | Developer without user-admin permission attempts deletion | `crates/mako-identity/src/admin.rs::admin_surface_checks_permissions_audits_and_exposes_no_credentials` | Automated |
| PA-17 | Repeated failed sign-ins occur | `crates/mako-identity/src/rate_limit.rs::limiter_reserves_admission_fails_closed_and_reports_retry_window` | Automated |
| PA-18 | Authentication fails | `crates/mako-identity/src/signin.rs::wrong_absent_and_unverified_accounts_share_one_failure_response` | Automated |
| PA-19 | An application on a listed origin calls its project | `crates/mako-smoke/tests/custom_domains.rs::a_domain_is_served_only_while_its_dns_proof_stands` (end-to-end) | Automated |
| PA-20 | An unlisted origin and a management route | `crates/mako-smoke/tests/custom_domains.rs::a_domain_is_served_only_while_its_dns_proof_stands` (end-to-end) | Automated |
| PA-21 | A pending user proves the address | `crates/mako-identity/src/store.rs::magic_links_are_single_use_and_activate_pending_users` and `crates/mako-identity/src/store.rs::a_verification_link_does_not_reactivate_a_disabled_or_deleted_user` | Automated |
| PA-22 | A provider sign-in matches a pending user | `crates/mako-smoke/tests/auth_providers.rs::applications_sign_users_in_through_providers_and_magic_links` (end-to-end) and `crates/mako-identity/src/store.rs::a_pending_user_reached_through_a_provider_is_activated` | Automated |
| PA-23 | A disabled or deleted user presents a proof | `crates/mako-identity/src/store.rs::a_verification_link_does_not_reactivate_a_disabled_or_deleted_user` and `crates/mako-identity/src/store.rs::a_pending_user_reached_through_a_provider_is_activated` | Automated |

## Security / document policies

| ID | Scenario | Primary automated evidence | Status |
| --- | --- | --- | --- |
| DP-01 | Collection has no active policies | `crates/mako-policy/src/evaluator.rs::absent_policy_and_scope_mismatch_fail_closed` | Automated |
| DP-02 | Update policy checks ownership | `crates/mako-policy/src/document_hook.rs::write_hook_uses_proposed_create_and_both_update_states_without_partial_writes` | Automated |
| DP-03 | Policy references untrusted metadata | `crates/mako-policy/src/compiler.rs::unknown_fields_calls_and_cost_excess_return_source_diagnostics` | Automated |
| DP-04 | A document scoped to a confirmed address | `crates/mako-policy/src/evaluator.rs::an_invitation_is_read_only_by_the_confirmed_holder_of_its_address` | Automated |
| DP-05 | Allow and deny both match | `crates/mako-policy/src/evaluator.rs::matching_allow_is_required_and_matching_deny_overrides` | Automated |
| DP-06 | Ownership is changed by update | `crates/mako-policy/src/document_hook.rs::write_hook_uses_proposed_create_and_both_update_states_without_partial_writes` | Automated |
| DP-07 | Document changes between check and commit | `crates/mako-documents/tests/document_invariants.rs::concurrent_revision_change_and_acknowledgement_invariants_survive_restart` | Automated |
| DP-08 | Conflict exists on unreadable document | `crates/mako-sync/src/push.rs::bounded_push_commits_rows_and_returns_only_readable_conflicts` | Automated |
| DP-09 | Edge function uses caller context | `packages/edge-sdk/test/client.test.mjs::auth and document clients automatically propagate the verified caller` | Automated |
| DP-10 | Team field changes | `crates/mako-policy/src/visibility.rs::classifies_all_visibility_transitions_without_protected_new_content` | Automated |
| DP-11 | Policy becomes more restrictive | `crates/mako-policy/src/authorization_epoch.rs::trusted_claim_changes_advance_only_the_subject_and_publish_in_order` | Automated |
| DP-12 | Invalid policy is submitted | `crates/mako-policy/src/store.rs::validation_activation_failure_and_rollback_preserve_atomic_history` | Automated |
| DP-13 | New policy set activates | `crates/mako-policy/src/store.rs::validation_activation_failure_and_rollback_preserve_atomic_history` | Automated |
| DP-14 | Edge function uses default data client | `packages/edge-sdk/test/client.test.mjs::the runtime request helper consumes only trusted caller and correlation headers` | Automated |
| DP-15 | Service credential performs maintenance | `crates/mako-policy/src/privileged.rs::service_bypass_is_scoped_and_requires_a_successful_audit_append` | Automated |
| DP-16 | Policy evaluator is unavailable | `crates/mako-policy/src/evaluator.rs::timeout_unavailability_invalid_context_and_internal_failure_deny` | Automated |
| DP-17 | Write is denied | `crates/mako-policy/src/document_hook.rs::write_hook_uses_proposed_create_and_both_update_states_without_partial_writes` | Automated |

## Storage / document engine

| ID | Scenario | Primary automated evidence | Status |
| --- | --- | --- | --- |
| DE-01 | Unsupported adapter is rejected | `crates/mako-storage/src/readiness.rs::memory_adapter_cannot_make_the_data_plane_ready` | Automated |
| DE-02 | Production writes use synchronous RocksDB durability | `crates/mako-storage/src/rocks.rs::sync_acknowledged_write_survives_reopen`, `crates/mako-storage/src/rocks.rs::local_writes_use_the_wal_floor_and_respect_requested_barriers` | Automated |
| DE-03 | Production storage is not ready | `crates/mako-storage/tests/production_startup.rs::missing_unprovisioned_wrong_owner_and_wrong_format_fail_closed` | Automated |
| DE-04 | Production restarts on its owned volume | `crates/mako-documents/tests/document_invariants.rs::concurrent_revision_change_and_acknowledgement_invariants_survive_restart`, `crates/mako-storage/tests/production_startup.rs::recovery_aborts_only_abandoned_positions_and_can_resume_between_pages` | Automated |
| DE-05 | Production storage cannot open | `crates/mako-storage/tests/production_startup.rs::lock_contention_and_corrupt_database_fail_closed` | Automated |
| DE-06 | Cross-project identifier is supplied | `crates/mako-documents/src/engine.rs::rejects_cross_project_and_cross_environment_requests` | Automated |
| DE-07 | Valid document is written | `crates/mako-documents/src/mutation.rs::commits_document_change_receipt_and_position_atomically` | Automated |
| DE-08 | Invalid document is rejected | `crates/mako-documents/src/validation.rs::reports_only_schema_paths_not_protected_values` | Automated |
| DE-09 | Concurrent conditional updates | `crates/mako-documents/src/mutation.rs::conditional_create_update_and_delete_return_current_revision_conflicts` | Automated |
| DE-10 | Failed commit leaves no partial state | `crates/mako-storage/tests/fault_injection.rs::every_precommit_io_failure_leaves_no_candidate_state` | Automated |
| DE-11 | Equal-time writes remain deterministic | `crates/mako-storage/tests/key_codec_properties.rs::change_key_order_matches_position_and_document_tuple` | Automated |
| DE-12 | Iteration uses a fixed high water | `crates/mako-documents/src/change_log.rs::captured_high_water_excludes_later_writes_and_pages_in_commit_order` | Automated |
| DE-13 | Document is deleted | `crates/mako-documents/src/mutation.rs::conditional_create_update_and_delete_return_current_revision_conflicts` | Automated |
| DE-14 | Tombstone is compacted safely | `crates/mako-documents/src/retention.rs::expires_checkpoints_before_compacting_history_and_tombstones` | Automated |
| DE-15 | Indexed query is executed | `crates/mako-documents/src/query.rs::primary_key_and_compound_range_queries_page_deterministically` | Automated |
| DE-16 | Query lacks an eligible index | `crates/mako-documents/src/query.rs::unbounded_unsupported_and_cursor_mismatch_queries_fail_closed` | Automated |
| DE-17 | A range with no equality walks the collection | `crates/mako-documents/src/query.rs::a_one_sided_range_over_a_single_field_index_walks_the_collection` | Automated |
| DE-18 | Unique index finds duplicate data | `crates/mako-documents/src/index_build.rs::duplicate_unique_build_fails_with_non_sensitive_diagnostics` | Automated |
| DE-19 | Writes occur during index build | `crates/mako-documents/src/index_build.rs::change_log_catch_up_precedes_atomic_activation` | Automated |
| DE-20 | Process restarts after acknowledgement | `crates/mako-documents/tests/document_invariants.rs::concurrent_revision_change_and_acknowledgement_invariants_survive_restart`, `crates/mako-sync/tests/multi_client/power.rs::saved_clients_resume_after_process_kill_and_power_cuts` | Automated |
| DE-21 | Concurrent write occurs during a page read | `crates/mako-documents/src/read.rs::multi_key_reads_remain_on_one_snapshot_during_concurrent_writes` | Automated |
| DE-22 | A read outlives its snapshot | `crates/mako-storage/src/rocks.rs::expired_snapshot_refuses_get_and_scan_and_a_fresh_view_succeeds`, `services/mako-data-plane/src/replication_http.rs::expired_pull_snapshot_is_distinct_from_an_expired_checkpoint`, `services/mako-data-plane/src/document_http.rs::expired_document_views_advise_a_fresh_read_without_storage_details`, `services/mako-data-plane/src/internal_http.rs::engine_snapshot_expiry_restarts_an_export_before_its_idle_lease_ends`, `crates/mako-control-plane/src/data_job.rs::snapshot_loss_discards_all_old_parts_and_upload_intents`, `packages/rxdb-client/test/pull.test.mjs` | Automated |
| DE-23 | The engine session has expired | `crates/mako-storage/src/rocks.rs::expired_sessions_and_snapshots_are_distinct_retryable_failures`, `crates/mako-storage/src/rocks.rs::uncertain_commit_resolution_never_reexecutes_the_body` | Automated |
| DE-24 | An interrupted point read runs out of time | `crates/mako-storage/src/rocks.rs::interrupted_plain_reads_are_retryable_and_leave_no_decision` | Automated |
| DE-25 | Resolution of a write is interrupted | `crates/mako-storage/src/rocks.rs::uncertain_commit_resolution_never_reexecutes_the_body` | Automated |
| DE-26 | Writers share a reservation boundary | `crates/mako-documents/src/sequencer.rs::local_writers_share_reservations_without_skipping_live_gaps` | Automated |
| DE-27 | An acknowledged marker is missing | `crates/mako-storage/tests/production_startup.rs::recovery_never_repairs_a_corrupt_acknowledged_prefix_or_conflicting_markers` | Automated |
| DE-28 | Local document writes reach the operating system | `crates/mako-sync/tests/multi_client/power.rs::saved_clients_resume_after_process_kill_and_power_cuts` | Automated |

## Sync / RxDB replication

| ID | Scenario | Primary automated evidence | Status |
| --- | --- | --- | --- |
| RR-01 | Application starts replication | `packages/rxdb-client/test/config.test.mjs::normalizes a bounded browser or Node configuration` | Automated |
| RR-02 | Application restarts on durable storage | `packages/rxdb-client/test/replication-state.test.mjs::a restart resumes from the persisted checkpoint and security generation` | Automated |
| RR-03 | Application signs in through a provider with the integration | `packages/rxdb-client/test/provider-sign-in.test.mjs::completes a provider sign-in from the fragment and the session behaves like a password one` | Automated |
| RR-04 | Initial pull | `crates/mako-sync/src/pull.rs::null_checkpoint_pull_captures_high_water_and_returns_commit_order` | Automated |
| RR-05 | Changes are not visible to the caller | `crates/mako-sync/tests/multi_client.rs::clients_handle_hidden_visibility_delete_reconnect_and_expired_checkpoint` | Automated |
| RR-06 | A document leaves the filtered slice | `crates/mako-sync/src/pull.rs::a_filter_narrows_a_scope_tombstones_what_leaves_it_and_binds_the_checkpoint` | Automated |
| RR-07 | Assumed master matches | `crates/mako-sync/src/push.rs::bounded_push_commits_rows_and_returns_only_readable_conflicts` | Automated |
| RR-08 | Assumed master is stale | `crates/mako-sync/tests/multi_client.rs::concurrent_offline_clients_conflict_and_winner_retry_is_idempotent`, `crates/mako-sync/tests/multi_client/power.rs::saved_clients_resume_after_process_kill_and_power_cuts` | Automated |
| RR-09 | Push is not authorized | `packages/rxdb-client/test/push.test.mjs::surfaces denied rows as non-retryable policy errors` | Automated |
| RR-10 | Push response is lost | `crates/mako-sync/tests/multi_client.rs::concurrent_offline_clients_conflict_and_winner_retry_is_idempotent`, `crates/mako-sync/tests/multi_client/power.rs::saved_clients_resume_after_process_kill_and_power_cuts` | Automated |
| RR-11 | Visible document changes | `crates/mako-sync/src/live.rs::live_delivery_filters_frames_heartbeats_and_overflow_resyncs` | Automated |
| RR-12 | Client reconnects | `crates/mako-sync/tests/multi_client.rs::clients_handle_hidden_visibility_delete_reconnect_and_expired_checkpoint` | Automated |
| RR-13 | One connection carries many collections | `packages/rxdb-client/test/live-group.test.mjs::one connection routes each collection's events to its own stream` and `crates/mako-smoke/tests/database_service.rs::an_application_user_authenticates_reads_writes_and_queries_their_own_data` (end-to-end) | Automated |
| RR-14 | Remote document is deleted | `crates/mako-sync/src/pull.rs::pull_delivers_stored_and_visibility_transition_tombstones` | Automated |
| RR-15 | Document update revokes its own visibility | `crates/mako-policy/src/visibility.rs::classifies_all_visibility_transitions_without_protected_new_content` | Automated |
| RR-16 | User membership is revoked | `packages/rxdb-client/test/security-reset.test.mjs::pauses, securely clears, notifies, and restarts under a new identifier` | Automated |
| RR-17 | Client schema is outdated | `packages/rxdb-client/test/recovery.test.mjs::surfaces migration and full-resync states through application hooks` | Automated |
| RR-18 | Access token expires during live sync | `packages/rxdb-client/test/refresh.test.mjs::automatically rotates an expiring access token once for concurrent callers` | Automated |
| RR-19 | Refresh session is revoked | `packages/rxdb-client/test/refresh.test.mjs::clears revoked or unavailable refresh state and requires authentication` and `packages/rxdb-client/test/live.test.mjs::renews once on a refused stream and ends it rather than reconnecting forever` | Automated |
| RR-20 | Renewal cannot reach the service | `packages/rxdb-client/test/refresh.test.mjs::keeps the persisted session when a refresh cannot reach the service` and `packages/rxdb-client/test/pull.test.mjs::retries rather than signing out when the session refresh is unavailable` | Automated |
| RR-21 | Client exceeds a transient rate limit | `crates/mako-gateway/src/replication.rs::authorizes_public_user_context_and_returns_retryable_quota_errors` | Automated |
| RR-22 | An old checkpoint is ahead of surviving data | `crates/mako-sync/tests/multi_client/power.rs::saved_clients_resume_after_process_kill_and_power_cuts`, `packages/rxdb-client/test/replication-state.test.mjs::a restart resumes from the persisted checkpoint and security generation` | Automated |
| RR-23 | The next edit assumes a lost create | `crates/mako-sync/tests/multi_client/power.rs::saved_clients_resume_after_process_kill_and_power_cuts`, `packages/rxdb-client/test/push.test.mjs::uses stable mutation IDs and maps readable conflicts`, `packages/rxdb-client/test/push.test.mjs::a lost create returns a deleted master usable by the next push` | Automated |
| RR-24 | A replacement reuses a lost mutation ID | `crates/mako-sync/tests/multi_client/power.rs::saved_clients_resume_after_process_kill_and_power_cuts` | Automated |
| RR-25 | A client resumes after an exact-lease upgrade | `crates/mako-sync/tests/multi_client/power.rs::upgrade_keeps_exact_leases_and_existing_receipts_revisions_and_checkpoints` | Automated |

## Operations / local bootstrap and smoke verification

| ID | Scenario | Primary automated evidence | Status |
| --- | --- | --- | --- |
| LS-01 | Operator follows the quickstart verbatim | `crates/mako-config/src/lib.rs::local_control_storage_resolves_relative_defaults_and_production_stays_strict` and `crates/mako-smoke/tests/happy_path.rs::application_happy_path_succeeds_against_the_real_services` (end-to-end) | Automated |
| LS-02 | Required configuration is absent | `crates/mako-config/src/lib.rs::control_sqlite_rejects_unsafe_paths_identity_limits_and_secret_fields` | Automated |
| LS-03 | Bootstrap produces a usable tenant | `crates/mako-smoke/tests/happy_path.rs::application_happy_path_succeeds_against_the_real_services` (end-to-end) | Automated |
| LS-04 | Bootstrap runs a second time | `crates/mako-smoke/tests/happy_path.rs::bootstrap_converges_on_rerun_and_refuses_outside_a_local_environment` (end-to-end) | Automated |
| LS-05 | Bootstrap is invoked against a non-local environment | `crates/mako-smoke/tests/happy_path.rs::bootstrap_converges_on_rerun_and_refuses_outside_a_local_environment` (end-to-end) and `crates/mako-local-bootstrap/src/main.rs::bootstrap_is_refused_outside_a_local_environment` | Automated |
| LS-06 | Happy path succeeds | `crates/mako-smoke/tests/happy_path.rs::application_happy_path_succeeds_against_the_real_services` (end-to-end) | Automated |
| LS-07 | A step of the happy path regresses | `crates/mako-smoke/tests/happy_path.rs::application_happy_path_succeeds_against_the_real_services` (end-to-end) | Automated |
| LS-08 | Credentials are required | `crates/mako-smoke/tests/happy_path.rs::application_happy_path_succeeds_against_the_real_services` (end-to-end) | Automated |
| LS-09 | Happy path breaks on a branch | `.github/workflows/ci.yml` and `crates/mako-smoke/tests/happy_path.rs::application_happy_path_succeeds_against_the_real_services` (end-to-end) | Automated |
| LS-10 | Coverage is claimed for a mocked test | `scripts/validate-requirements-traceability.js` | Automated |

## Cloud / developer CLI

| ID | Scenario | Primary automated evidence | Status |
| --- | --- | --- | --- |
| CL-01 | The CLI package is installed | `packages/cli/test/cli-name.test.mjs` "the package installs only the mako-cloud executable" | Automated |
| CL-02 | The CLI tells a developer how to continue | `packages/cli/test/foundation.test.mjs` "usage errors exit 2 and help prints for groups and commands" and `packages/cli/test/cli-name.test.mjs` "current sources and documentation do not use the old developer command" | Automated |
| CL-03 | The API grows an operation the CLI does not expose | `packages/cli/test/parity.test.mjs` (loads the OpenAPI document; fails on any unmapped developer-facing operation) | Automated |
| CL-04 | A developer completes a console workflow from the terminal | `crates/mako-smoke/tests/developer_cli.rs::a_developer_completes_a_console_workflow_from_the_terminal` (end-to-end) | Automated |
| CL-05 | A developer signs in and the session is kept safely | `packages/cli/test/foundation.test.mjs` "login stores the session privately, later commands use it, logout revokes it" and "a credential store other users can read is refused" (mocked backend) | Automated |
| CL-06 | CI runs with a token from the environment | `packages/cli/test/foundation.test.mjs` "MAKO_TOKEN authenticates without touching the store and names the missing permission" (mocked backend) and `crates/mako-smoke/tests/developer_cli.rs` (end-to-end, environment token) | Automated |
| CL-07 | A step-up action without a terminal | `packages/cli/test/foundation.test.mjs` "a step-up action without a terminal fails closed" (mocked backend) | Automated |
| CL-08 | A script reads a list | `packages/cli/test/foundation.test.mjs` "--all follows cursors into one document; without it one page and its cursor" (mocked backend) | Automated |
| CL-09 | An API refusal reaches a script | `packages/cli/test/foundation.test.mjs` "errors map to exit codes and carry the API's retry advice" (mocked backend) | Automated |
| CL-10 | A key is issued from the terminal | `packages/cli/test/users-keys.test.mjs` "public keys print their secret exactly once: block, JSON field, or 0600 file" (mocked backend) and `crates/mako-smoke/tests/developer_cli.rs` (end-to-end) | Automated |
| CL-11 | Deletion without confirmation | `packages/cli/test/foundation.test.mjs` "destructive commands need --yes or the typed resource name" and `packages/cli/test/ownership.test.mjs` "teams delete needs confirmation and sends the confirmation header" (mocked backend) | Automated |
| CL-12 | A function is deployed in one command | `packages/cli/test/functions.test.mjs` "functions deploy uploads, creates the version, checks health, and promotes in order" (mocked backend) | Automated |
| CL-13 | A lifecycle wait times out | `packages/cli/test/ownership.test.mjs` "projects create sends an idempotency key, waits for provisioning, and exits 6 on the deadline" and `packages/cli/test/foundation.test.mjs` "--wait polls to a terminal state and exits 6 on the deadline" (mocked backend) | Automated |

## Storage / application file storage

| ID | Scenario | Primary automated evidence | Status |
| --- | --- | --- | --- |
| AF-01 | A developer creates a bucket | `crates/mako-smoke/tests/file_storage.rs::applications_store_files_under_policy_and_developers_govern_the_buckets` (end-to-end) | Automated |
| AF-02 | An application user uploads under policy | `crates/mako-file-storage/src/service.rs::objects_are_stored_encrypted_served_to_their_owner_and_refused_to_others` and `crates/mako-smoke/tests/file_storage.rs::applications_store_files_under_policy_and_developers_govern_the_buckets` (end-to-end) | Automated |
| AF-03 | A read the policy denies | `crates/mako-file-storage/src/service.rs::listings_show_only_what_a_read_would_allow_and_page_by_path` and `crates/mako-smoke/tests/file_storage.rs::applications_store_files_under_policy_and_developers_govern_the_buckets` (end-to-end) | Automated |
| AF-04 | Stored files appear on the bill | `crates/mako-billing/src/rating.rs::a_pro_plan_bills_object_storage_per_gib_month_and_egress_per_gib` and `crates/mako-billing/src/lib.rs::object_storage_and_egress_caps_reach_the_gateway_as_hard_limits` | Automated |

## Identity / auth providers

| ID | Scenario | Primary automated evidence | Status |
| --- | --- | --- | --- |
| AP-01 | An application user signs in with a provider | `crates/mako-smoke/tests/auth_providers.rs::applications_sign_users_in_through_providers_and_magic_links` (end-to-end) | Automated |
| AP-02 | A disabled provider is used | `crates/mako-smoke/tests/auth_providers.rs::applications_sign_users_in_through_providers_and_magic_links` (end-to-end) | Automated |
| AP-03 | A client secret is saved and never returned | `services/mako-control-plane/src/auth_settings_http.rs::a_supplied_secret_is_sealed_for_the_tenant_and_the_version_follows_the_installed_one` and `services/mako-control-plane/src/auth_settings_http.rs::the_data_plane_view_renders_on_the_management_wire_without_secrets` | Automated |
| AP-04 | A provider is saved without its client secret | `services/mako-control-plane/src/auth_settings_http.rs::an_omitted_secret_keeps_the_installed_one_as_an_empty_seal` and `services/mako-control-plane/src/auth_settings_http.rs::a_provider_without_an_installed_secret_needs_one` | Automated |
| AP-05 | A user signs in by magic link | `crates/mako-smoke/tests/auth_providers.rs::applications_sign_users_in_through_providers_and_magic_links` (end-to-end) | Automated |
| AP-06 | A developer customizes the verification email | `crates/mako-control-plane/src/email_template.rs::rendering_substitutes_only_allowlisted_values_and_sanitizes_them` and `crates/mako-control-plane/src/email_template.rs::preview_renders_placeholder_data_with_the_real_names` | Automated |

## Sync / database webhooks

| ID | Scenario | Primary automated evidence | Status |
| --- | --- | --- | --- |
| DW-01 | A document change is delivered | `crates/mako-smoke/tests/webhooks.rs::document_changes_reach_a_registered_endpoint_signed_and_durably` (end-to-end), `services/mako-data-plane/src/internal_http.rs::the_change_feed_pages_events_in_commit_order_without_document_fields` | Automated |
| DW-02 | The signing secret is rotated | `crates/mako-control-plane/src/webhook.rs::subscriptions_change_cursors_and_rotation_changes_the_signing_key` and `crates/mako-control-plane/src/webhook.rs::secrets_never_appear_in_debug_output_and_ids_follow_the_public_pattern` | Automated |
| DW-03 | An endpoint is temporarily down | `crates/mako-control-plane/src/webhook.rs::an_endpoint_down_for_a_while_receives_every_change_after_recovery_in_order` and `crates/mako-smoke/tests/webhooks.rs::document_changes_reach_a_registered_endpoint_signed_and_durably` (end-to-end), `crates/mako-sync/tests/multi_client/power.rs::saved_clients_resume_after_process_kill_and_power_cuts` | Automated |
| DW-04 | A developer redelivers a failed event | `crates/mako-control-plane/src/webhook.rs::redelivery_logs_a_new_delivery_and_lists_newest_first` and `crates/mako-smoke/tests/webhooks.rs::document_changes_reach_a_registered_endpoint_signed_and_durably` (end-to-end) | Automated |

## Functions / scheduled functions

| ID | Scenario | Primary automated evidence | Status |
| --- | --- | --- | --- |
| SF-01 | A developer schedules a nightly function | `crates/mako-control-plane/src/function_schedule.rs::a_due_schedule_is_invoked_with_its_request_and_the_run_recorded` and `crates/mako-smoke/tests/edge_function.rs::deployed_function_is_served_through_the_edge_gateway` (end-to-end) | Automated |
| SF-02 | A public caller claims to be a schedule | `crates/mako-edge-gateway/src/lib.rs::a_public_caller_cannot_claim_to_be_a_schedule` | Automated |
| SF-03 | A run overlaps the next due time | `crates/mako-control-plane/src/function_schedule.rs::a_held_lease_skips_the_next_due_time_and_the_schedule_continues` | Automated |
| SF-04 | Run history is pruned | `crates/mako-control-plane/src/function_schedule.rs::retention_prunes_old_and_excess_runs_but_never_a_queued_one` | Automated |

## Operations / custom domains

| ID | Scenario | Primary automated evidence | Status |
| --- | --- | --- | --- |
| CD-01 | A developer adds and verifies a domain | `crates/mako-control-plane/src/custom_domain.rs::the_verifier_moves_a_domain_through_its_states_and_publishes_each_change` and `crates/mako-smoke/tests/custom_domains.rs::a_domain_is_served_only_while_its_dns_proof_stands` (end-to-end) | Automated |
| CD-02 | A domain fails re-verification | `crates/mako-smoke/tests/custom_domains.rs::a_domain_is_served_only_while_its_dns_proof_stands` (end-to-end) | Automated |

## Cloud / API documentation

| ID | Scenario | Primary automated evidence | Status |
| --- | --- | --- | --- |
| AD-01 | A developer reads the docs for a collection | `apps/console/test-e2e/api-docs.spec.ts::the reference is generated from the environment's schema, policy, functions, buckets, and key` (mocked backend) | Automated |
| AD-02 | A developer copies a quickstart | `apps/console/test-e2e/api-docs.spec.ts::the reference is generated from the environment's schema, policy, functions, buckets, and key` (mocked backend) | Automated |

## Cloud / developer console

| ID | Scenario | Primary automated evidence | Status |
| --- | --- | --- | --- |
| DC-01 | A developer with projects signs in | `apps/console/test-e2e/home-dashboard.spec.ts::personal projects and team projects appear in separate lists with project summaries` (mocked backend) | Automated |
| DC-02 | A summary source is unavailable | `apps/console/test-e2e/home-dashboard.spec.ts::a usage source that fails marks only its own row` (mocked backend) | Automated |
| DC-03 | A new developer completes onboarding | `apps/console/test-e2e/home-dashboard.spec.ts::a developer creates the first project and continues in its workspace` (mocked backend) | Automated |
| DC-04 | Onboarding is dismissed | `apps/console/test-e2e/home-dashboard.spec.ts::dismissing the guide leaves the ordinary empty state that can reopen it` (mocked backend) | Automated |
| DC-05 | A developer opens a project | `apps/console/test-e2e/project-home.spec.ts::a project with two environments shows both with readiness and the selected environment's keys and quickstart` (mocked backend) | Automated |
| DC-06 | Every destination is one click away | `apps/console/test-e2e/console-shell.spec.ts::a deep link opens inside the shell with its context and every destination` (mocked backend) | Automated |
| DC-07 | A deep link opens inside the shell | `apps/console/test-e2e/console-shell.spec.ts::a deep link opens inside the shell with its context and every destination` (mocked backend) | Automated |
| DC-08 | The console follows the developer's theme | `apps/console/test-e2e/design-system.spec.ts::the console follows the developer's theme and remembers it on the device` (mocked backend) | Automated |
| DC-09 | A developer reads retained logs | `apps/console/test-e2e/surfaced-capabilities.spec.ts::retained logs list newest first, filter by level and source, and page through the window` (mocked backend) | Automated |
| DC-10 | A developer renames a team | `apps/console/test-e2e/surfaced-capabilities.spec.ts::a team administrator renames the team and the name follows everywhere` (mocked backend) | Automated |
| DC-11 | A developer checks a project's usage | `apps/console/test-e2e/usage-activity.spec.ts::project usage lists every environment and links to its own billing` (mocked backend) | Automated |
| DC-12 | Developer opens project billing | `apps/console/test-e2e/usage-activity.spec.ts::project billing excludes shared balances and links to overall usage and plan` (mocked backend) | Automated |
| DC-13 | Developer checks the shared plan | `apps/console/test-e2e/home-dashboard.spec.ts::overall usage keeps personal and team plans separate and links to project billing` (mocked backend) | Automated |
| DC-14 | Project billing is unavailable | `apps/console/test-e2e/usage-activity.spec.ts::project billing failures do not show zero costs or an owner's bill` (mocked backend) | Automated |
| DC-15 | Developer opens data from the project list | `apps/console/test-e2e/home-dashboard.spec.ts::personal projects have one creation action, no search, and direct database entry` (mocked backend) | Automated |
| DC-16 | Personal projects are populated | `apps/console/test-e2e/home-dashboard.spec.ts::personal projects have one creation action, no search, and direct database entry` (mocked backend) | Automated |
| DC-17 | No projects exist | `apps/console/test-e2e/home-dashboard.spec.ts::a developer creates the first project and continues in its workspace` (mocked backend) and `apps/console/test-e2e/home-dashboard.spec.ts::dismissing the guide leaves the ordinary empty state that can reopen it` (mocked backend) | Automated |
| DC-18 | Project listing fails | `apps/console/test-e2e/home-dashboard.spec.ts::an unavailable owner listing does not pretend the developer has no projects` (mocked backend) | Automated |
| DC-19 | A developer reviews recent activity | `apps/console/test-e2e/usage-activity.spec.ts::the activity feed lists newest first, filters by outcome and action, and loads more` (mocked backend) | Automated |
| DC-20 | A developer transfers a project to a team | `apps/console/test-e2e/project-home.spec.ts::transferring a personal project to a team confirms, posts the team, and shows the new owner` (mocked backend) and `crates/mako-smoke/tests/project_transfer.rs::a_project_is_transferred_between_a_personal_space_and_a_team` (end-to-end) | Automated |
| DC-21 | A developer deletes a project | `apps/console/test-e2e/project-home.spec.ts::settings shows identifiers and owner and offers deletion with grace` (mocked backend) | Automated |

## Samples / Rational money app

| ID | Scenario | Primary automated evidence | Status |
| --- | --- | --- | --- |
| RA-01 | A person signs in with a provider | `crates/mako-smoke/tests/rational.rs::rationals_own_model_serves_a_household_over_http` (end-to-end) and `examples/rational/test/sign-in.spec.ts::a provider round trip signs the person in and the session survives a reload` (mocked backend) | Automated |
| RA-02 | A person signs in by magic link | `crates/mako-smoke/tests/rational.rs::rationals_own_model_serves_a_household_over_http` (end-to-end) and `examples/rational/test/sign-in.spec.ts::a magic link signs the person in once and is refused the second time` (mocked backend) | Automated |
| RA-03 | An invited member joins | `examples/rational/test-live/households.spec.ts::an invitation is accepted, replicates, and a removal clears the member's copy` (end-to-end) | Automated |
| RA-04 | A member is removed | `examples/rational/test-live/households.spec.ts::an invitation is accepted, replicates, and a removal clears the member's copy` (end-to-end) | Automated |
| RA-05 | A CSV statement is imported | `crates/mako-smoke/tests/rational.rs::rationals_own_model_serves_a_household_over_http` (end-to-end) and `examples/rational/test-unit/csv.test.mjs::a duplicate is one already stored, and two identical rows in a file are not` | Automated |
| RA-06 | A simulated institution syncs | `examples/rational/test-unit/institution.test.mjs::an overlapping window repeats the entries it shares, with the same ids` | Automated |
| RA-07 | A tracked asset's value is updated | `examples/rational/test/accounts.spec.ts::a real-estate account's value is updated in place: net worth moves, cash flow does not` (mocked backend) | Automated |
| RA-08 | An account is hidden from net worth | `examples/rational/test/accounts.spec.ts::hiding an account takes its balance out of net worth and keeps the account` (mocked backend) and `examples/rational/test-unit/nightly.test.mjs::net worth values holdings and leaves out an account hidden from it` | Automated |
| RA-09 | A receipt is attached | `crates/mako-smoke/tests/rational.rs::rationals_own_model_serves_a_household_over_http` (end-to-end) and `examples/rational/test/receipts.spec.ts::a receipt is attached by one member and opened by another` (mocked backend) | Automated |
| RA-10 | A split does not add up | `examples/rational/test/rational.spec.ts::transactions are created with splits that must add up, edited, and deleted` (mocked backend) | Automated |
| RA-11 | Transactions are found by search and filters | `examples/rational/test/transactions.spec.ts::search and filters narrow the list, the summary describes it, and a reload shows the same list` (mocked backend) and `examples/rational/test-unit/filters.test.mjs::the query codec round-trips every field with short, ordered keys` | Automated |
| RA-12 | Several transactions are edited at once | `examples/rational/test/transactions.spec.ts::several transactions get a category, a tag, and a review in one action` (mocked backend) | Automated |
| RA-13 | A transfer is paired and leaves cash flow | `examples/rational/test/transactions.spec.ts::a transfer is paired from the panel and leaves cash flow` (mocked backend) and `examples/rational/test-unit/transfers.test.mjs::opposite amounts on two accounts within three days are a pair` | Automated |
| RA-14 | A synced transaction needs review until someone looks | `examples/rational/test/transactions.spec.ts::synced transactions wait in the review queue until someone looks; typed ones never do` (mocked backend) | Automated |
| RA-15 | A rule categorizes an import | `examples/rational/test-unit/rules.test.mjs::the first rule by priority wins, and ties are broken the same way everywhere` and `examples/rational/test/import.spec.ts::a bank export is previewed, deduplicated, categorized by a rule, and imported` (mocked backend) | Automated |
| RA-16 | The nightly job categorizes synced transactions | `examples/rational/test-unit/nightly.test.mjs::an uncategorized transaction is filed, and the rule that filed it is recorded` | Automated |
| RA-17 | A rule sets the merchant and marks the transaction reviewed | `examples/rational/test/taxonomy.spec.ts::rules apply in their listed order, and a rule sets the merchant and reviews` (mocked backend) and `examples/rational/test-unit/nightly.test.mjs::a rule that marks reviewed does so overnight too, once` | Automated |
| RA-18 | Rules apply in their listed order | `examples/rational/test/taxonomy.spec.ts::rules apply in their listed order, and a rule sets the merchant and reviews` (mocked backend) and `examples/rational/test-unit/rules.test.mjs::moving a rule swaps it with its neighbour in the sorted order, and reordering rewrites priorities as tens` | Automated |
| RA-19 | Spending is tracked against a budget | `examples/rational/test-unit/budgets.test.mjs::a budget reports allowance, spent, remaining, and percent` | Automated |
| RA-20 | A budget rolls over | `examples/rational/test-unit/budgets.test.mjs::rollover compounds across an unbroken run, and an overspend carries forward` and `examples/rational/test/plan.spec.ts::a budget rolls over, a recurring charge is confirmed, and a goal is saved towards` (mocked backend) | Automated |
| RA-21 | A group budget sums its categories | `examples/rational/test/budget.spec.ts::a group budgeted as a whole sums its categories and hides their own fields` (mocked backend) and `examples/rational/test-unit/budget-month.test.mjs::category mode: groups with their categories, totals, and what is left to budget` | Automated |
| RA-22 | A flex budget is what income leaves | `examples/rational/test/budget.spec.ts::in flex mode the flexible amount is what income leaves` (mocked backend) and `examples/rational/test-unit/budget-month.test.mjs::flex mode: flexible is income less fixed budgets, non-monthly shares, and planned goals` | Automated |
| RA-23 | Last month's budget is copied | `examples/rational/test/budget.spec.ts::copying last month fills an empty month and leaves what it already had` (mocked backend) | Automated |
| RA-24 | A recurrence is detected | `examples/rational/test-unit/recurrences.test.mjs::an interval is the one every gap is close to, or none` | Automated |
| RA-25 | A bill is paid by its matching transaction | `examples/rational/test-unit/recurrences.test.mjs::a bill is paid by a counted charge with its description near its date, on its account, with its sign` and `examples/rational/test-unit/nightly.test.mjs::a paid bill is advanced from its payment; an unpaid or unconfirmed one is left` | Automated |
| RA-26 | A transaction is marked recurring by hand | `examples/rational/test/plan.spec.ts::a dismissed charge stays dismissed when it lands again, and a charge marked by hand says so` (mocked backend) | Automated |
| RA-27 | A contribution advances a goal | `examples/rational/test-unit/goals.test.mjs::progress is the sum of a goal's own contributions, not an account balance` | Automated |
| RA-28 | A goal's progress follows its linked account | `examples/rational/test/goals.spec.ts::a save-up goal follows its linked savings account and judges itself against the plan` (mocked backend) and `examples/rational/test-unit/goal-math.test.mjs::a save goal from balances measures what changed since it began` | Automated |
| RA-29 | A pay-down goal projects its payoff | `examples/rational/test/goals.spec.ts::a pay-down goal shows what is owed, when the planned payment clears it, and what a date needs` (mocked backend) and `examples/rational/test-unit/goal-math.test.mjs::a pay-down goal measures the debt shrinking and projects the payoff` | Automated |
| RA-30 | Net worth history accrues | `examples/rational/test-unit/nightly.test.mjs::net worth counts open accounts of the household's currency, liabilities as owed` and `examples/rational/test/nightly.spec.ts::the morning after: a filed transaction, a noticed bill, and a net-worth history` (mocked backend) | Automated |
| RA-31 | A report is computed offline | `examples/rational/test-unit/reports.test.mjs::a currency is never converted into another` | Automated |
| RA-32 | Cash flow over a range excludes what is not spending | `examples/rational/test/cash-flow.spec.ts::a quarter's tiles count only the ordinary transactions` (mocked backend) and `examples/rational/test-unit/cashflow.test.mjs::cash flow excludes hidden transactions, transfer legs, and balance updates` | Automated |
| RA-33 | Income flows into spending | `examples/rational/test-unit/cashflow.test.mjs::the Sankey conserves: income categories into the hub, the hub into groups and savings` and `examples/rational/test/cash-flow.spec.ts::the flow conserves: groups and categories both total the spending tile` (mocked backend) | Automated |
| RA-34 | An account's balance history is drawn from its snapshots | `examples/rational/test-unit/history.test.mjs::an account's history skips the nights that recorded nothing about it` and `examples/rational/test-unit/nightly.test.mjs::the snapshot carries every open account's balance, hidden ones too, closed ones not` | Automated |
| RA-35 | A large transaction fires an alert | `examples/rational/test-live/alerts.spec.ts::an alert the nightly job decided reaches the app and the household's endpoint, signed` (end-to-end) | Automated |
| RA-36 | A condition still true tomorrow is the same alert | `examples/rational/test-live/alerts.spec.ts::an alert the nightly job decided reaches the app and the household's endpoint, signed` (end-to-end) and `examples/rational/test-unit/alerts.test.mjs::an alert already fired is not fired again` | Automated |
| RA-37 | A bill due soon fires an alert | `examples/rational/test-unit/alerts.test.mjs::a bill due within the threshold's days fires once per occurrence; a late one is not coming due` and `examples/rational/test/settings.spec.ts::a bill's days ahead and a goal reached are saved as notification settings` (mocked backend) | Automated |
| RA-38 | A goal reached fires once | `examples/rational/test-unit/alerts.test.mjs::a goal reached fires with no threshold to choose, once, and never while it is short` | Automated |
| RA-39 | Edits made offline reach the household | `examples/rational/test-live/live.spec.ts::an offline edit is kept locally and pushed after reconnect` (end-to-end) | Automated |
| RA-40 | The app restarts offline | `examples/rational/test-live/live.spec.ts::an offline restart shows the household from local storage` (end-to-end) | Automated |
| RA-41 | A finding becomes a platform fix | `crates/mako-edge-gateway/src/lib.rs::a_public_caller_cannot_claim_to_be_a_schedule` and `crates/mako-documents/src/query.rs::a_one_sided_range_over_a_single_field_index_walks_the_collection` | Automated |
| RA-42 | Rational runs on the beta | `crates/mako-smoke/tests/rational.rs::rationals_own_model_serves_a_household_over_http` (end-to-end), run by `scripts/run-rational-smoke-qualification.sh` | Automated |
| RA-43 | An editor links an account through Plaid Sandbox | `examples/rational/test/plaid.spec.ts::linking through Plaid lands a connection and its first sync, and no token ever shows` (mocked backend) and `examples/rational/test-live/plaid.spec.ts::a sandbox institution links, syncs through the schedule, and does not double` (end-to-end, opt-in with Plaid Sandbox credentials) | Automated |
| RA-44 | A pending charge posts between syncs | `examples/rational/test-unit/plaid.test.mjs::a pending charge that posts is one removal and one addition, not a double` | Automated |
| RA-45 | No application user can reach the Plaid token | `examples/rational/test/plaid.spec.ts::linking through Plaid lands a connection and its first sync, and no token ever shows` (mocked backend) and `examples/rational/test-unit/plaid.test.mjs::the connection a household reads carries no credential; the item record carries exactly one` | Automated |
| RA-46 | Rational without Plaid credentials is whole | `examples/rational/test/plaid.spec.ts::a deployment without Plaid credentials never offers the option, and everything else stands` (mocked backend) | Automated |
| RA-47 | The dashboard summarizes the household | `examples/rational/test/dashboard.spec.ts::the dashboard shows the numbers its screens own and leads to them` (mocked backend) and `examples/rational/test-unit/dashboard.test.mjs` | Automated |
| RA-48 | A new household starts with a default set of categories | `examples/rational/test/taxonomy.spec.ts::a new household starts with the default categories and is not seeded twice` (mocked backend) | Automated |
| RA-49 | A category is deleted and its transactions move | `examples/rational/test/taxonomy.spec.ts::deleting a category moves its transactions and removes its budgets` (mocked backend) | Automated |
| RA-50 | Merchants are renamed and merged | `examples/rational/test/taxonomy.spec.ts::merchants are renamed and merged, and the transactions follow` (mocked backend) | Automated |
| RA-51 | Holdings value an investment account | `examples/rational/test/investments.spec.ts::a holding values its account, and a price update moves it with no transaction` (mocked backend) and `examples/rational/test-unit/holdings.test.mjs::a holding is worth quantity times price, and its gain needs a cost basis` | Automated |
| RA-52 | Allocation is reported by asset class | `examples/rational/test-unit/holdings.test.mjs::the household's holdings are every open account's positions, most valuable first` and `examples/rational/test/investments.spec.ts::a holding values its account, and a price update moves it with no transaction` (mocked backend) | Automated |
| RA-53 | The household's transactions are exported | `examples/rational/test/settings.spec.ts::the household's transactions and accounts are exported as CSV files` (mocked backend) and `examples/rational/test-unit/export.test.mjs` | Automated |
| RA-54 | The household switches budget mode | `examples/rational/test/settings.spec.ts::the household switches budget mode from its settings and back` (mocked backend) | Automated |
| RA-55 | Parity is at least ninety percent | `scripts/test/validate-rational-parity.test.js::the repository's own matrix parses and clears the promised coverage` and `scripts/validate-rational-parity.js` over `examples/rational/MONARCH-PARITY.md` | Automated |
| RA-56 | The theme preference dresses every screen | `examples/rational/test/design-system.spec.ts::the theme preference dresses every screen and is remembered on the device` (mocked backend) | Automated |
| RA-57 | A money table reads at a glance | `examples/rational/test/design-system.spec.ts::a money table reads at a glance: tabular, right-aligned, signed and coloured` (mocked backend) | Automated |
| RA-58 | The parity measure is unchanged by the re-skin | `scripts/test/validate-rational-parity.test.js::the repository's own matrix parses and clears the promised coverage` | Automated |
| DS-01 | Tokens follow the theme | `packages/ui/test/tokens.test.mjs::text stays readable on its surface in both themes (AA, 4.5:1)` | Automated |
| DS-02 | An application adopts the kit with one import | `packages/ui/test/tokens.test.mjs::one import brings the framework, the typeface, the kit's own classes, and the base` | Automated |
| DS-03 | A raw control slips into an application | `scripts/test/validate-ui-kit.test.js::a raw control in an application source is refused by file and line` | Automated |
| DS-04 | A dialog is opened from the keyboard | `examples/rational/test/design-system.spec.ts::a dialog is opened from the keyboard, closes on Escape, and gives focus back` (mocked backend) | Automated |
| DS-05 | A series is shown | `examples/rational/test/design-system.spec.ts::a chart names what it shows and explains the point under the pointer` (mocked backend) | Automated |
| DS-06 | A chart comes to rest | `examples/rational/test/design-system.spec.ts::a chart settles instead of redrawing itself forever` (mocked backend) | Automated |
| DS-07 | Independent application sources are protected from retired exports | `scripts/test/export-rational-app.test.js::local checkout contents remain untouched, including independently maintained files` | Automated |

## Storage / embedded Raft

| ID | Scenario | Primary automated evidence | Status |
| --- | --- | --- | --- |
| BR-01 | Replica configuration is validated | `crates/mako-config/src/replication.rs::replica_configuration_checks_identity_membership_and_endpoint_collisions`, `crates/mako-config/src/lib.rs::invalid_replica_endpoints_are_addressed_in_both_config_files`, `crates/mako-storage/tests/ops_cli.rs::adding_a_peer_requires_a_pair_of_distinct_ipv4_endpoints` | Automated |
| BR-02 | Follower HTTP requests are fenced | `crates/mako-service-runtime/src/lib.rs::follower_stays_live_but_does_not_dispatch_requests` | Automated |
| BR-03 | Data-plane graph starts before quorum | `services/mako-data-plane/src/graph.rs::replicated_graph_opens_before_quorum_and_keeps_admission_closed` | Automated |
| BR-04 | Application replicas grow in place and replace a voter | `crates/mako-storage/tests/embedded_replication.rs::cloud_replicas_grow_in_place_recover_application_state_and_replace_a_voter` | Automated |
| BR-05 | Recovery worker exits unexpectedly | `crates/mako-storage/src/rocks/replication.rs::unwinding_recovery_revokes_admission` | Automated |
| BR-06 | An offline learner cannot be promoted | `crates/mako-storage/tests/embedded_replication.rs::cloud_replicas_grow_in_place_recover_application_state_and_replace_a_voter` | Automated |
| BR-07 | A membership reply cannot confirm the decision | `crates/mako-storage/src/rocks/replica_admin.rs::membership_errors_distinguish_refusal_from_an_unknown_outcome` | Automated |
| BR-08 | A two-voter group removes its leader | `crates/mako-storage/tests/embedded_replication.rs::cloud_replicas_grow_in_place_recover_application_state_and_replace_a_voter` | Automated |

## Storage / production RocksDB

| ID | Scenario | Primary automated evidence | Status |
| --- | --- | --- | --- |
| PR-01 | Production service starts with local storage | `services/mako-data-plane/src/graph.rs::production_opens_only_its_provisioned_owned_volume`, `crates/mako-storage/tests/production_startup.rs::provisioned_volume_requires_wal_and_supports_forced_writes` | Automated |
| PR-02 | Production control plane starts | `crates/mako-config/src/lib.rs::production_control_plane_requires_sqlite_and_rejects_legacy_rocksdb`, `services/mako-control-plane/src/graph.rs::production_opens_only_the_control_plane_owned_volume` | Automated |
| PR-03 | Distributed backend configuration is supplied | `crates/mako-config/src/lib.rs::storage_backend_endpoint_and_credential_fields_are_not_configuration`, `crates/mako-config/src/lib.rs::unsupported_backend_environment_selectors_cannot_change_rocksdb` | Automated |
| PR-04 | A second process opens an owned database | `crates/mako-storage/tests/production_startup.rs::lock_contention_and_corrupt_database_fail_closed` | Automated |
| PR-05 | Acknowledged write survives restart | `crates/mako-documents/tests/document_invariants.rs::concurrent_revision_change_and_acknowledgement_invariants_survive_restart`, `crates/mako-storage/tests/production_startup.rs::same_volume_restart_recovers_sequencers_before_readiness`, `crates/mako-sync/tests/multi_client/power.rs::saved_clients_resume_after_process_kill_and_power_cuts` | Automated |
| PR-06 | Production requests weaker durability | `crates/mako-config/src/lib.rs::production_rejects_unsafe_storage_limits_and_durability_fields`, `crates/mako-storage/tests/production_startup.rs::provisioned_volume_requires_wal_and_supports_forced_writes`, `crates/mako-storage/src/rocks.rs::local_writes_use_the_wal_floor_and_respect_requested_barriers` | Automated |
| PR-07 | Persistent volume is unavailable | `crates/mako-storage/tests/production_startup.rs::missing_unprovisioned_wrong_owner_and_wrong_format_fail_closed`, `crates/mako-storage/tests/production_startup.rs::read_only_provisioned_path_does_not_create_a_database` | Automated |
| PR-08 | Required storage semantic fails | `crates/mako-storage/src/readiness.rs::memory_adapter_cannot_make_the_data_plane_ready`, `crates/mako-storage/tests/adapter_conformance.rs::production_rocksdb_configuration_passes_every_conformance_check`, `crates/mako-storage/tests/production_startup.rs::recovery_never_repairs_a_corrupt_acknowledged_prefix_or_conflicting_markers` | Automated |
| PR-09 | Service is restarted normally | `crates/mako-storage/tests/production_startup.rs::same_volume_restart_recovers_sequencers_before_readiness`, `crates/mako-storage/src/rocks.rs::offline_recovery_preserves_checkpoint_settings_and_retained_versions`, `crates/mako-storage/src/rocks/accounting.rs::clean_fence_is_private_and_never_transfers_between_databases`, `crates/mako-storage/tests/production_startup.rs::recovery_aborts_only_abandoned_positions_and_can_resume_between_pages` | Automated |
| PR-10 | Replacement starts without the prior volume | `crates/mako-storage/tests/production_startup.rs::provisioned_volume_cannot_recreate_missing_or_empty_data`, `crates/mako-storage/tests/production_startup.rs::one_of_three_replicas_cannot_recreate_missing_or_empty_data`, `crates/mako-storage/tests/embedded_replication.rs::cloud_replicas_grow_in_place_recover_application_state_and_replace_a_voter`, `scripts/test/release-storage-formats.test.js` | Automated |
| PR-11 | Earlier storage format is present | `crates/mako-storage/tests/production_startup.rs::earlier_volumes_are_rejected_before_open_or_marker_changes`, `crates/mako-storage/tests/native_migration.rs`, `scripts/test/release-storage-formats.test.js` | Automated |
| PR-12 | Process crashes with an intact volume | `crates/mako-storage/tests/production_crash.rs::acknowledged_sync_write_survives_process_exit_without_destructors`, `crates/mako-storage/tests/production_startup.rs::same_volume_restart_recovers_sequencers_before_readiness`, `crates/mako-sync/tests/multi_client/power.rs::saved_clients_resume_after_process_kill_and_power_cuts` | Automated |
| PR-13 | Storage node is permanently lost | `crates/mako-storage/tests/production_startup.rs::active_volume_requires_data_and_recovery_directories_on_the_same_volume`, `crates/mako-storage/tests/production_startup.rs::missing_unprovisioned_wrong_owner_and_wrong_format_fail_closed`, `crates/mako-storage/tests/native_migration.rs::local_open_rejects_a_journal_from_another_database_before_replay` | Automated |
| PR-14 | Disk approaches the configured safety threshold | `crates/mako-storage/tests/production_startup.rs::configured_disk_exhaustion_fails_before_database_open`, `scripts/validate-observability-assets.js` | Automated |
| PR-15 | RocksDB reports possible corruption | `services/mako-data-plane/src/graph.rs::a_storage_corruption_signal_names_the_runbook_in_the_readiness_detail` | Automated |
| PR-16 | Production release candidate is evaluated | `scripts/run-production-rocksdb-qualification.sh`, `scripts/validate-production-release.js`, `scripts/validate-release-gates.js`, `crates/mako-sync/tests/multi_client/power.rs::saved_clients_resume_after_process_kill_and_power_cuts` | Automated |
| PR-17 | A read meets a damaged block | `crates/mako-storage/src/rocks.rs::a_read_that_meets_a_damaged_block_stops_mutations_and_readiness` | Automated |
| PR-18 | Reads continue after the signal | `crates/mako-storage/src/rocks.rs::a_corruption_signal_refuses_every_mutation_and_keeps_reads` | Automated |
| PR-19 | The state lasts until restart | `crates/mako-storage/src/rocks.rs::a_corruption_signal_fails_health_and_readiness_until_restart` | Automated |
| PR-20 | An I/O error alone | `crates/mako-storage/src/rocks.rs::an_io_signal_alone_neither_fails_readiness_nor_refuses_writes` | Automated |
| PR-21 | Existing settings omit cleanup limits | `crates/mako-config/src/lib.rs::cleanup_defaults_and_overrides_are_reported_by_mako_services`, `crates/mako-config/src/lib.rs::checkpoint_defaults_follow_replication_and_explicit_limits_take_precedence`, `crates/mako-storage/tests/production_startup.rs::local_reopen_applies_the_new_default_over_a_saved_checkpoint_limit`, `crates/mako-storage/tests/embedded_replication.rs::cloud_replicas_grow_in_place_recover_application_state_and_replace_a_voter` | Automated |
| PR-22 | Invalid cleanup limit is supplied | `crates/mako-config/src/lib.rs::invalid_cleanup_values_identify_the_field_without_echoing_input` | Automated |
| PR-23 | Documents are overwritten with a short history window | `services/mako-data-plane/src/graph/storage_growth.rs::overwrites_bound_rows_and_log_on_one_server`, `services/mako-data-plane/src/graph/storage_growth.rs::overwrites_bound_rows_and_log_on_three_servers` | Automated |
| PR-24 | Power fails after a forced decision | `crates/mako-sync/tests/multi_client/power.rs::saved_clients_resume_after_process_kill_and_power_cuts`, `crates/mako-internal-rpc/src/tests.rs::response_journal_atomically_replays_exact_encrypted_results_and_expires`, `crates/mako-internal-rpc/src/tests.rs::durable_guard_rejects_replay_and_preserves_idempotency` | Automated |
| PR-25 | A previously issued position loses its document | `crates/mako-storage/tests/production_startup.rs::recovery_aborts_only_abandoned_positions_and_can_resume_between_pages`, `crates/mako-sync/tests/multi_client/power.rs::saved_clients_resume_after_process_kill_and_power_cuts` | Automated |
