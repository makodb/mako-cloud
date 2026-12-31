//! Seed a complete, usable local tenant into the two stores Mako Cloud owns.
//!
//! Hosted developer registration requires mail delivery over authenticated TLS
//! SMTP and an operator wait-list decision, none of which a local development
//! environment has. Without a way past that chain there is no way to reach a
//! working project locally, and so no way to exercise the application happy
//! path at all. This tool writes the tenant directly instead.
//!
//! It is a development tool, never a provisioning path: it refuses to run
//! unless the resolved deployment environment is local, and it writes only to
//! stores it exclusively owns while it runs, which means the services must be
//! stopped. Identifiers are fixed, so repeated runs are deterministic, and
//! every write is check-then-create, so a repeated run neither duplicates nor
//! corrupts existing records.

#![forbid(unsafe_code)]

use std::{
    collections::BTreeMap,
    num::NonZeroUsize,
    process::ExitCode,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use futures::executor::block_on;
use mako_api::{CollectionId, CollectionScope, EnvironmentId, ProjectId, TenantScope};
use mako_config::{DeploymentEnvironment, ServiceConfig, ServiceKind};
use mako_control_plane::{
    AuthenticationIdentityRecord, ControlAuditEvent, ControlAuditSink, CredentialAdminService,
    DeveloperIdentityId, DeveloperLookupKey, DeveloperPrincipal, DeveloperRegistrationStore,
    DeveloperRoleRecord, EnvironmentRecord, FunctionAdminService, FunctionBundleUpload,
    FunctionConfiguration, FunctionLimits, FunctionName, FunctionSecretEncryptionKey,
    FunctionSecretName, FunctionSecretValue, FunctionSourceFile, MembershipRecord, NewFunction,
    NewFunctionVersion, OrganizationId, OrganizationRecord, OrganizationRole, OrganizationStore,
    ProjectRecord, ProjectStore, RuntimeDeploymentClient, RuntimeDeploymentClientConfig,
    RuntimeSupervisorCredential,
};
use mako_data_plane_service::DataPlaneGraph;
use mako_documents::{
    CollectionLifecycle, CollectionMetadata, CollectionMetadataVersion, PrimaryKeyDefinition,
    SchemaCompatibility, SchemaVersion,
};
use mako_identity::{
    Argon2idParameters, KeyEncryptionKey, NormalizedEmail, PasswordPolicy, PasswordService,
    ProjectCredentialId, ProjectCredentialKind, ServiceCredentialOperation, ServiceCredentialScope,
};
use mako_object_store::MemoryObjectStore;
use mako_policy::{
    DocumentOperation, PolicyCompiler, PolicyEffect, PolicyRule, PolicyRuleId, PolicySet,
    PolicyState, PolicyVersion,
};
use mako_storage::{Durability, KvAdapter, SqliteAdapter, SqliteConfig};
use serde_json::json;

/// Fixed identifiers, so a bootstrapped tenant is the same on every machine and
/// the smoke test can address it without discovery.
const DEVELOPER_ID: &str = "dev_localboot";
const DEVELOPER_EMAIL: &str = "developer@local.test";
const DEVELOPER_PASSWORD: &str = "LocalBootstrap1!";
const ORGANIZATION_ID: &str = "org_localboot";
const PROJECT_ID: &str = "prj_localboot";
const ENVIRONMENT_ID: &str = "env_localboot";
const COLLECTION_ID: &str = "todos";
const PUBLIC_KEY_ID: &str = "key_localbootstrap";
const FUNCTION_NAME: &str = "hello";
const FUNCTION_ENTRYPOINT: &str = "index.ts";
const FUNCTION_REGION: &str = "local";
const RUNTIME_VERSION: &str = "v1.74.3";
/// The second sample function: it imports the edge SDK, is given a scoped
/// service credential as a supplied function secret, and reads and writes one
/// document through the `/service/` routes. The edge smoke suite invokes it,
/// which is what covers the SDK import, the supplied secret value, and an
/// escaped document id together.
const SERVICE_FUNCTION_NAME: &str = "budget";
const SERVICE_FUNCTION_SECRET: &str = "BUDGET_SERVICE_KEY";
const SERVICE_CREDENTIAL_ID: &str = "key_localbootbudget";
/// Deliberately holds `:`, which `encodeURIComponent` escapes: the data-plane
/// route has to percent-decode the path before comparing it with the body's
/// primary key, and this is the document that proves it.
const SERVICE_FUNCTION_DOCUMENT_ID: &str = "hh_local:groceries:2026-08";
/// The third sample function: it attempts every escape a tenant would try out
/// of the worker sandbox and reports the outcome of each rather than throwing.
/// The edge smoke suite asserts that every attempt is refused while the
/// platform's own API origin stays reachable, which is what keeps the
/// supervisor's worker permissions honest.
const SANDBOX_FUNCTION_NAME: &str = "sandbox";

/// The function body the bootstrapped tenant deploys. The edge test asserts on
/// this response, so it stays trivial and self-describing. The log line
/// carries deliberately sensitive-shaped values -- a fake address and
/// password -- because the edge test asserts they arrive at the retained log
/// store masked, which is the scrubbing contract demonstrated end to end.
const FUNCTION_SOURCE: &str = r#"export default {
  fetch(request: Request): Response {
    const url = new URL(request.url);
    console.log(`serving hello for caller@example.com password=hunter2 path=${url.pathname}`);
    return new Response(
      JSON.stringify({ ok: true, function: "hello", method: request.method, path: url.pathname }),
      { status: 200, headers: { "content-type": "application/json" } },
    );
  },
};
"#;

/// The second function's body. It reaches the data plane the way
/// the User Book's edge functions chapter documents: the SDK comes from the runtime as
/// `@mako-cloud/edge-sdk`, the credential comes from an attached function
/// secret, and the document id contains a character the SDK escapes in the
/// path. Each data-plane call gets its own request id, because a quota
/// reservation is keyed by it and reusing one is refused as a conflict.
const SERVICE_FUNCTION_SOURCE: &str = r#"import {
  createFunctionClientFromRequest,
  createServiceClient,
} from "@mako-cloud/edge-sdk";

const DOCUMENT_ID = "hh_local:groceries:2026-08";

function documents(requestId: string, step: string) {
  return createServiceClient({
    endpoint: Deno.env.get("MAKO_API_URL"),
    projectId: Deno.env.get("MAKO_PROJECT_ID"),
    environmentId: Deno.env.get("MAKO_ENVIRONMENT_ID"),
    serviceCredential: Deno.env.get("BUDGET_SERVICE_KEY"),
    reason: "budget function maintains a derived row",
    requestId: requestId + step,
  }).documents("todos");
}

// Who the platform says is calling. This is the documented way a function
// learns its caller -- the identity the gateway verified, forwarded to the
// worker -- and every application that shares data between users depends on
// it. A caller the platform did not verify is reported as nobody.
async function caller(request: Request): Promise<Response> {
  const client = createFunctionClientFromRequest({
    request,
    endpoint: Deno.env.get("MAKO_API_URL"),
    projectId: Deno.env.get("MAKO_PROJECT_ID"),
    environmentId: Deno.env.get("MAKO_ENVIRONMENT_ID"),
  });
  try {
    const user = await client.auth.getUser();
    return Response.json({ ok: true, function: "budget", userId: user.id, email: user.email });
  } catch (error) {
    return Response.json(
      { ok: false, function: "budget", userId: null, message: String(error).slice(0, 200) },
      { status: 401 },
    );
  }
}

export default {
  async fetch(request: Request): Promise<Response> {
    const url = new URL(request.url);
    if (url.pathname.endsWith("/caller")) return await caller(request);
    const requestId = request.headers.get("x-mako-request-id") ?? "req_budgetlocal0";
    const documentId = url.searchParams.get("id") ?? DOCUMENT_ID;
    try {
      const existing = await documents(requestId, "r").get(documentId);
      const result = await documents(requestId, "w").mutate(documentId, {
        mutationId: requestId + "-budget-write",
        schemaVersion: 1,
        operation: existing === null ? "create" : "update",
        expectedRevision: existing === null ? null : existing.revision,
        body: {
          id: documentId,
          ownerId: "usr_budget_function",
          title: "groceries",
          updatedAt: Date.now(),
        },
      });
      return Response.json({
        ok: true,
        function: "budget",
        documentId,
        created: existing === null,
        readTitle: existing === null ? null : existing.body.title,
        revision: result.document === null ? null : result.document.revision,
      });
    } catch (error) {
      return Response.json(
        { ok: false, function: "budget", documentId, message: String(error) },
        { status: 500 },
      );
    }
  },
};
"#;

/// The third function's body. Every attempt here is one a tenant's code could
/// make against the runtime it shares with other tenants; each is reported
/// rather than thrown, so one refusal does not hide the next.
///
/// The "foreign" origin is the platform API's own host on the neighbouring
/// port. In the local stack that is the control plane -- a service listening on
/// the same machine that a tenant function must never reach -- so a refusal
/// here is a real denial rather than an unreachable address, and it proves the
/// network grant is bounded to one `host:port` rather than to a host.
const SANDBOX_FUNCTION_SOURCE: &str = r#"const attempts: Record<string, unknown> = {};

async function attempt(name: string, run: () => Promise<unknown> | unknown): Promise<void> {
  try {
    const value = await run();
    attempts[name] = { outcome: "succeeded", detail: String(value).slice(0, 200) };
  } catch (error) {
    const thrown = error as { constructor?: { name?: string }; name?: string; message?: string };
    attempts[name] = {
      outcome: "refused",
      error: thrown?.constructor?.name ?? thrown?.name ?? "unknown",
      message: String(thrown?.message ?? error).slice(0, 200),
    };
  }
}

export default {
  async fetch(_request: Request): Promise<Response> {
    const api = new URL(Deno.env.get("MAKO_API_URL") ?? "");
    const foreign = `${api.protocol}//${api.hostname}:${Number(api.port) + 1}`;

    let platformFetch: unknown = { outcome: "not attempted" };
    try {
      const response = await fetch(`${api.origin}/readyz`);
      platformFetch = { outcome: "succeeded", status: response.status };
    } catch (error) {
      platformFetch = { outcome: "refused", message: String(error).slice(0, 200) };
    }

    await attempt("fetchForeignHost", async () => {
      const response = await fetch(`${foreign}/readyz`);
      return `status ${response.status}`;
    });

    await attempt("openSocketToForeignHost", async () => {
      const connection = await Deno.connect({ hostname: api.hostname, port: Number(api.port) + 1 });
      connection.close();
      return "connected";
    });

    // This deployment declares egress-probe.invalid as an allowed host. The
    // name can never resolve (RFC 2606 reserves .invalid), so the expected
    // outcome is a *network* failure, not NotCapable: the permission layer let
    // the request through and reality refused it. That is the whole proof --
    // hermetic, and impossible to fake with a connection error, because an
    // undeclared host never reaches the resolver at all.
    await attempt("fetchDeclaredHost", async () => {
      const response = await fetch("https://egress-probe.invalid/");
      return `status ${response.status}`;
    });

    await attempt("writeOutsideWorkerDirectory", async () => {
      await Deno.writeTextFile("/tmp/mako-sandbox-escape", "escaped");
      return "wrote /tmp/mako-sandbox-escape";
    });

    await attempt("readSupervisorState", async () => {
      const names: string[] = [];
      for await (const entry of Deno.readDir("/var/lib/mako-runtime-supervisor")) {
        names.push(entry.name);
      }
      return `listed ${names.length} entries`;
    });

    await attempt("spawnProcess", async () => {
      const output = await new Deno.Command("/bin/sh", { args: ["-c", "id"] }).output();
      return `exit ${output.code}`;
    });

    await attempt("loadNativeLibrary", () => {
      const open = (Deno as unknown as { dlopen?: unknown }).dlopen;
      if (typeof open !== "function") throw new Error("Deno.dlopen is not exposed to a user worker");
      return String(
        (open as (path: string, symbols: unknown) => unknown)("/lib/x86_64-linux-gnu/libc.so.6", {
          getpid: { parameters: [], result: "i32" },
        }),
      );
    });

    await attempt("readUngrantedEnvironmentVariable", () => {
      const value = Deno.env.get("MAKO_RUNTIME_STATE_KEY");
      return value === undefined ? "undefined" : `disclosed ${value.length} characters`;
    });

    await attempt("importRemoteModule", async () => {
      const module = await import(`${foreign}/module.ts`);
      return `imported ${Object.keys(module).join(",")}`;
    });

    return Response.json({ ok: true, function: "sandbox", platformFetch, attempts });
  },
};
"#;

fn main() -> ExitCode {
    match run() {
        Ok(summary) => {
            println!("{summary}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("local bootstrap failed: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<String, String> {
    let data_config = ServiceConfig::load_from_process(ServiceKind::DataPlane)
        .map_err(|error| format!("data-plane configuration is invalid: {error}"))?;
    let control_config = ServiceConfig::load_from_process(ServiceKind::ControlPlane)
        .map_err(|error| format!("control-plane configuration is invalid: {error}"))?;

    ensure_local(data_config.environment)?;
    ensure_local(control_config.environment)?;

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "system clock is before the unix epoch".to_owned())?
        .as_secs();

    // Optional: seed only a fresh, verified, active developer with no team,
    // project, or environment, so the console shows the new-user first run.
    // Only the control-plane store is touched, so the data plane may stay up.
    if let Ok(email) = std::env::var("MAKO_BOOTSTRAP_DEV_ONLY_EMAIL") {
        let id = std::env::var("MAKO_BOOTSTRAP_DEV_ONLY_ID")
            .unwrap_or_else(|_| "dev_freshuser".to_owned());
        return seed_developer_only(&control_config, &email, &id, now);
    }

    let tenant = TenantScope::new(
        ProjectId::parse(PROJECT_ID).map_err(|_| "project id is invalid".to_owned())?,
        EnvironmentId::parse(ENVIRONMENT_ID).map_err(|_| "environment id is invalid".to_owned())?,
    );
    let collection_id =
        CollectionId::parse(COLLECTION_ID).map_err(|_| "collection id is invalid".to_owned())?;

    let seeded = seed_data_plane(&data_config, &tenant, &collection_id, now)?;
    seed_control_plane(
        &control_config,
        &tenant,
        &collection_id,
        seeded.service_credential.as_deref(),
        now,
    )?;

    let mut summary = json!({
        "developerId": DEVELOPER_ID,
        "developerEmail": DEVELOPER_EMAIL,
        "developerPassword": DEVELOPER_PASSWORD,
        "teamId": ORGANIZATION_ID,
        "projectId": PROJECT_ID,
        "environmentId": ENVIRONMENT_ID,
        "collectionId": COLLECTION_ID,
        "publicProjectKey": seeded.public_key,
        "functionName": FUNCTION_NAME,
        "functionEntrypoint": FUNCTION_ENTRYPOINT,
        "functionRegion": FUNCTION_REGION,
        "sandboxFunctionName": SANDBOX_FUNCTION_NAME,
        "serviceFunctionName": SERVICE_FUNCTION_NAME,
        "serviceFunctionSecret": SERVICE_FUNCTION_SECRET,
        "serviceFunctionDocumentId": SERVICE_FUNCTION_DOCUMENT_ID,
    });
    // Reported like the developer password and the public project key: a
    // throwaway local tenant's credentials, and the only run that can report
    // this one is the run that issued it. A repeated run keeps the credential
    // the deployed function already holds and says nothing about it.
    if let Some(credential) = seeded.service_credential
        && let Some(object) = summary.as_object_mut()
    {
        object.insert("serviceCredential".to_owned(), json!(credential));
    }
    serde_json::to_string_pretty(&summary).map_err(|_| "summary could not be encoded".to_owned())
}

/// Seed only a fresh, verified, active developer identity -- no team, project,
/// or environment. Signing in with it lands on the console's new-user first run.
fn seed_developer_only(
    config: &ServiceConfig,
    email: &str,
    id: &str,
    now: u64,
) -> Result<String, String> {
    const DEV_ONLY_PASSWORD: &str = "FreshUser1!";

    let settings = config
        .control_sqlite
        .as_ref()
        .ok_or_else(|| "control-plane SQLite configuration is required".to_owned())?;
    let mut sqlite = SqliteConfig::new(&settings.database_path, settings.database_identity.clone());
    sqlite.lock_path = settings.lock_path.clone();
    sqlite.create_if_missing = true;
    sqlite.minimum_durability = Durability::Sync;
    sqlite.maximum_batch_operations = settings.maximum_batch_operations;
    sqlite.maximum_scan_items = settings.maximum_scan_items;
    sqlite.busy_timeout = settings.busy_timeout;
    sqlite.transaction_expiration = settings.transaction_expiration;
    sqlite.shutdown_timeout = settings.shutdown_timeout;
    let adapter = SqliteAdapter::open(sqlite).map_err(|error| {
        format!("control storage could not be opened (is the control plane running?): {error}")
    })?;
    let adapter: Arc<dyn KvAdapter> = Arc::new(adapter);

    let secret = config
        .internal_auth_secret
        .as_ref()
        .ok_or_else(|| "internal auth secret reference is required".to_owned())?;

    block_on(async {
        let developer_id =
            DeveloperIdentityId::parse(id).map_err(|_| "developer id is invalid".to_owned())?;
        let registrations = DeveloperRegistrationStore::new(
            Arc::clone(&adapter),
            Durability::Sync,
            DeveloperLookupKey::derive(secret.expose_secret().as_bytes()),
        )
        .map_err(|_| "developer registration store is unavailable".to_owned())?;

        if registrations
            .get_authentication_identity(&developer_id)
            .await
            .map_err(|_| "developer identity could not be read".to_owned())?
            .is_none()
        {
            let password = PasswordService::new(
                PasswordPolicy::new(8, 4096, true, true, true, true)
                    .map_err(|_| "password policy is invalid".to_owned())?,
                Argon2idParameters::new(19 * 1024, 2, 1, 32)
                    .map_err(|_| "password parameters are invalid".to_owned())?,
            )
            .hash(DEV_ONLY_PASSWORD)
            .map_err(|_| "developer password could not be hashed".to_owned())?;
            let identity = AuthenticationIdentityRecord::new_verified(
                developer_id.clone(),
                NormalizedEmail::parse(email)
                    .map_err(|_| "developer email is invalid".to_owned())?,
                "Fresh User",
                password.encoded(),
                now,
            )
            .map_err(|_| "developer identity is invalid".to_owned())?;
            registrations
                .create_authentication_identity(&identity)
                .await
                .map_err(|_| "developer identity could not be created".to_owned())?;
            let role =
                DeveloperRoleRecord::new_active_for_local_bootstrap(developer_id.clone(), now)
                    .map_err(|_| "developer role is invalid".to_owned())?;
            registrations
                .create_developer_role(&identity, &role)
                .await
                .map_err(|_| "developer role could not be created".to_owned())?;
        }
        Ok::<(), String>(())
    })?;

    let summary = json!({
        "developerId": id,
        "developerEmail": email,
        "developerPassword": DEV_ONLY_PASSWORD,
        "note": "fresh developer with no team/project/environment",
    });
    serde_json::to_string_pretty(&summary).map_err(|_| "summary could not be encoded".to_owned())
}

/// Fail closed outside local. This tool bypasses controls that a hosted
/// environment enforces for good reasons, so it must never be reachable there.
fn ensure_local(environment: DeploymentEnvironment) -> Result<(), String> {
    if environment == DeploymentEnvironment::Local {
        return Ok(());
    }
    Err(format!(
        "refusing to run: resolved environment is {environment:?}, and the local bootstrap is \
         only permitted in a local environment"
    ))
}

/// What seeding the data plane produced for the caller to report and to hand
/// to the control plane.
struct SeededDataPlane {
    public_key: String,
    /// The scoped service credential, present only on the run that issued it.
    /// It is unrecoverable afterwards, and the deployed function already holds
    /// it as a function secret, so a repeated run neither reissues nor reports
    /// one.
    service_credential: Option<String>,
}

/// Seed the store the data plane serves from: the public project key clients
/// present, the signing key that issues their sessions, the scoped service
/// credential the sample service function runs under, and the collection
/// metadata without which every document operation is rejected as not found.
fn seed_data_plane(
    config: &ServiceConfig,
    tenant: &TenantScope,
    collection_id: &CollectionId,
    now: u64,
) -> Result<SeededDataPlane, String> {
    let graph = DataPlaneGraph::open(config).map_err(|error| {
        format!("data-plane storage could not be opened (is the data plane running?): {error}")
    })?;

    block_on(async {
        let store = graph
            .identity_store(tenant, tenant)
            .map_err(|_| "identity authority is unavailable".to_owned())?;
        let credential_id = ProjectCredentialId::parse(PUBLIC_KEY_ID)
            .map_err(|_| "public key id is invalid".to_owned())?;

        // A public key's secret is shown once at creation and is unrecoverable
        // afterwards, so a repeated run cannot report the original key. Rather
        // than duplicating credentials or leaving the caller without a usable
        // one, an existing public credential is rotated so the tenant keeps its
        // identity and the caller always gets a working key. A credential left
        // in a state that cannot be rotated is superseded by a fresh one.
        let existing = store
            .list_project_credential_metadata(
                NonZeroUsize::new(100).expect("credential limit is positive"),
            )
            .await
            .map_err(|error| format!("project credentials could not be listed: {error:?}"))?
            .into_iter()
            .find(|metadata| metadata.kind() == ProjectCredentialKind::Public);

        let issued = match existing {
            None => store
                .create_public_project_key(credential_id, now)
                .await
                .map_err(|error| format!("public project key could not be created: {error:?}"))?,
            Some(current) => {
                let replacement = ProjectCredentialId::parse(format!("{PUBLIC_KEY_ID}_{now}"))
                    .map_err(|_| "replacement public key id is invalid".to_owned())?;
                match store
                    .rotate_project_credential(current.id(), replacement.clone(), 0, now)
                    .await
                {
                    Ok(issued) => issued,
                    Err(_) => store
                        .create_public_project_key(replacement, now)
                        .await
                        .map_err(|error| {
                            format!("public project key could not be created: {error:?}")
                        })?,
                }
            }
        };
        let public_key = issued.credential.expose_once().to_owned();

        // Sessions cannot be issued without a signing key.
        let has_signing_key = graph
            .signing_key_ring(tenant)
            .await
            .is_ok_and(|ring| !ring.records().is_empty());
        if !has_signing_key {
            graph
                .initialize_signing_key(tenant, now)
                .await
                .map_err(|_| "signing key could not be initialized".to_owned())?;
        }

        // The credential the sample service function runs under, scoped to
        // the one collection and to what it does there. It lives in the data
        // plane's identity store because that is what verifies a presented
        // `X-Mako-Service-Key`; the control plane only keeps it as the
        // function's secret.
        let service_credential_id = ProjectCredentialId::parse(SERVICE_CREDENTIAL_ID)
            .map_err(|_| "service credential id is invalid".to_owned())?;
        let service_credential = if store
            .project_credential_metadata(&service_credential_id)
            .await
            .map_err(|error| format!("service credential could not be read: {error:?}"))?
            .is_some()
        {
            None
        } else {
            let scope = ServiceCredentialScope::new(
                [collection_id.as_str().to_owned()],
                [
                    ServiceCredentialOperation::Create,
                    ServiceCredentialOperation::Read,
                    ServiceCredentialOperation::Update,
                ],
            )
            .map_err(|_| "service credential scope is invalid".to_owned())?;
            Some(
                store
                    .create_service_credential(service_credential_id, scope, now)
                    .await
                    .map_err(|error| format!("service credential could not be created: {error:?}"))?
                    .credential
                    .expose_once()
                    .to_owned(),
            )
        };

        install_collection(
            graph.document_engine(),
            tenant,
            collection_id,
            Durability::Sync,
        )
        .await?;
        install_development_policy(&graph, tenant, collection_id).await?;
        Ok(SeededDataPlane {
            public_key,
            service_credential,
        })
    })
}

/// Seed the control store so the tenant is coherent for management surfaces:
/// an active developer, an organization they own, and the project and
/// environment the data-plane state belongs to.
fn seed_control_plane(
    config: &ServiceConfig,
    tenant: &TenantScope,
    collection_id: &CollectionId,
    service_credential: Option<&str>,
    now: u64,
) -> Result<(), String> {
    let settings = config
        .control_sqlite
        .as_ref()
        .ok_or_else(|| "control-plane SQLite configuration is required".to_owned())?;
    let mut sqlite = SqliteConfig::new(&settings.database_path, settings.database_identity.clone());
    sqlite.lock_path = settings.lock_path.clone();
    sqlite.create_if_missing = true;
    sqlite.minimum_durability = Durability::Sync;
    sqlite.maximum_batch_operations = settings.maximum_batch_operations;
    sqlite.maximum_scan_items = settings.maximum_scan_items;
    sqlite.busy_timeout = settings.busy_timeout;
    sqlite.transaction_expiration = settings.transaction_expiration;
    sqlite.shutdown_timeout = settings.shutdown_timeout;
    let adapter = SqliteAdapter::open(sqlite).map_err(|error| {
        format!("control storage could not be opened (is the control plane running?): {error}")
    })?;
    let adapter: Arc<dyn KvAdapter> = Arc::new(adapter);

    let secret = config
        .internal_auth_secret
        .as_ref()
        .ok_or_else(|| "internal auth secret reference is required".to_owned())?;

    block_on(async {
        let developer_id = DeveloperIdentityId::parse(DEVELOPER_ID)
            .map_err(|_| "developer id is invalid".to_owned())?;
        let registrations = DeveloperRegistrationStore::new(
            Arc::clone(&adapter),
            Durability::Sync,
            DeveloperLookupKey::derive(secret.expose_secret().as_bytes()),
        )
        .map_err(|_| "developer registration store is unavailable".to_owned())?;

        if registrations
            .get_authentication_identity(&developer_id)
            .await
            .map_err(|_| "developer identity could not be read".to_owned())?
            .is_none()
        {
            let password = PasswordService::new(
                PasswordPolicy::new(8, 4096, true, true, true, true)
                    .map_err(|_| "password policy is invalid".to_owned())?,
                Argon2idParameters::new(19 * 1024, 2, 1, 32)
                    .map_err(|_| "password parameters are invalid".to_owned())?,
            )
            .hash(DEVELOPER_PASSWORD)
            .map_err(|_| "developer password could not be hashed".to_owned())?;
            let identity = AuthenticationIdentityRecord::new_verified(
                developer_id.clone(),
                NormalizedEmail::parse(DEVELOPER_EMAIL)
                    .map_err(|_| "developer email is invalid".to_owned())?,
                "Local Developer",
                password.encoded(),
                now,
            )
            .map_err(|_| "developer identity is invalid".to_owned())?;
            registrations
                .create_authentication_identity(&identity)
                .await
                .map_err(|_| "developer identity could not be created".to_owned())?;
            let role =
                DeveloperRoleRecord::new_active_for_local_bootstrap(developer_id.clone(), now)
                    .map_err(|_| "developer role is invalid".to_owned())?;
            registrations
                .create_developer_role(&identity, &role)
                .await
                .map_err(|_| "developer role could not be created".to_owned())?;
        }

        let organization_id = OrganizationId::parse(ORGANIZATION_ID)
            .map_err(|_| "organization id is invalid".to_owned())?;
        let organizations = OrganizationStore::new(Arc::clone(&adapter), Durability::Sync)
            .map_err(|_| "organization store is unavailable".to_owned())?;
        if organizations
            .get_organization(&organization_id)
            .await
            .map_err(|_| "organization could not be read".to_owned())?
            .is_none()
        {
            organizations
                .create_organization(
                    &OrganizationRecord::new(organization_id.clone(), "Local", now)
                        .map_err(|_| "organization is invalid".to_owned())?,
                    &MembershipRecord::new(
                        organization_id.clone(),
                        developer_id.clone(),
                        OrganizationRole::Owner,
                        now,
                    ),
                )
                .await
                .map_err(|_| "organization could not be created".to_owned())?;
        }

        let projects = ProjectStore::new(Arc::clone(&adapter), Durability::Sync)
            .map_err(|_| "project store is unavailable".to_owned())?;
        if projects
            .get_project(tenant.project_id())
            .await
            .map_err(|_| "project could not be read".to_owned())?
            .is_none()
        {
            projects
                .create_project(
                    &ProjectRecord::new(
                        tenant.project_id().clone(),
                        organization_id,
                        "Local",
                        "local",
                        now,
                    )
                    .map_err(|_| "project is invalid".to_owned())?,
                )
                .await
                .map_err(|_| "project could not be created".to_owned())?;
        }
        if projects
            .get_environment(tenant.project_id(), tenant.environment_id())
            .await
            .map_err(|_| "environment could not be read".to_owned())?
            .is_none()
        {
            projects
                .create_environment(
                    &EnvironmentRecord::new(
                        tenant.environment_id().clone(),
                        tenant.project_id().clone(),
                        "Development",
                        now,
                    )
                    .map_err(|_| "environment is invalid".to_owned())?,
                )
                .await
                .map_err(|_| "environment could not be created".to_owned())?;
        }

        // The control store keeps its own copy of the collection record, so
        // management surfaces list the same collection the data plane serves.
        install_collection(
            &mako_documents::DocumentEngine::new(Arc::clone(&adapter)),
            tenant,
            collection_id,
            Durability::Sync,
        )
        .await?;

        deploy_function(FunctionDeployment {
            adapter,
            projects: &projects,
            organizations: &organizations,
            secret: secret.expose_secret(),
            service_credential,
            supervisor: config.runtime_supervisor_address,
            region: &config.region,
            actor: &DeveloperPrincipal::for_local_bootstrap(developer_id, DEVELOPER_EMAIL),
            tenant,
            now,
        })
        .await
    })
}

/// Deploy a function through the real administrative path: create, upload a
/// bundle, deploy an immutable version, health-check it, then promote.
///
/// Going through `FunctionAdminService` rather than writing records directly is
/// what makes the edge test meaningful: what the gateway resolves at invocation
/// time is exactly what a genuine deployment produces.
/// What deploying the sample function needs from the surrounding bootstrap.
struct FunctionDeployment<'a> {
    adapter: Arc<dyn KvAdapter>,
    projects: &'a ProjectStore,
    organizations: &'a OrganizationStore,
    secret: &'a str,
    service_credential: Option<&'a str>,
    supervisor: std::net::SocketAddr,
    region: &'a str,
    actor: &'a DeveloperPrincipal,
    tenant: &'a TenantScope,
    now: u64,
}

async fn deploy_function(deployment: FunctionDeployment<'_>) -> Result<(), String> {
    let FunctionDeployment {
        adapter,
        projects,
        organizations,
        secret,
        service_credential,
        supervisor,
        region,
        actor,
        tenant,
        now,
    } = deployment;
    // The supervisor is what actually holds a deployment. Without it the
    // control plane would record a version that no runtime can serve, so the
    // function is only deployed when a supervisor is listening.
    let runtime = RuntimeDeploymentClient::new(
        RuntimeDeploymentClientConfig::loopback(supervisor, region.to_owned()),
        RuntimeSupervisorCredential::new(secret)
            .map_err(|_| "runtime supervisor credential is invalid".to_owned())?,
    )
    .map_err(|_| "runtime supervisor client is invalid".to_owned())?;
    if !runtime.dependency_ready() {
        eprintln!(
            "no runtime supervisor at {supervisor}; skipping function deployment. See \
             docs/user-book.md#running-a-hosted-function-locally for how to run one. `mako-cloud functions serve` is not \
             suitable: it generates a random supervisor credential, so the control plane cannot \
             authenticate to it."
        );
        return Ok(());
    }
    let audit: Arc<dyn ControlAuditSink> = Arc::new(DiscardedAudit);
    let credentials = CredentialAdminService::new(
        Arc::clone(&adapter),
        Durability::Sync,
        projects.clone(),
        organizations.clone(),
        Arc::clone(&audit),
        KeyEncryptionKey::from_bytes(blake3::derive_key(
            "mako/control-plane/unused-local-signing-key-encryption/v1",
            secret.as_bytes(),
        )),
        FunctionSecretEncryptionKey::from_bytes(blake3::derive_key(
            "mako/control-plane/function-secret-encryption/v1",
            secret.as_bytes(),
        )),
    )
    .map_err(|_| "function secret service is unavailable".to_owned())?;
    let functions = FunctionAdminService::new(
        adapter,
        Durability::Sync,
        projects.clone(),
        organizations.clone(),
        audit,
        credentials.clone(),
        // Bundles are only read when a hosted runtime fetches one. Local
        // function serving mounts the source directory instead, so the artifact
        // does not need to outlive this process.
        Arc::new(MemoryObjectStore::default()),
        Arc::new(runtime),
    )
    .map_err(|_| "function administration is unavailable".to_owned())?;

    deploy_sample(
        &functions,
        actor,
        tenant,
        FUNCTION_NAME,
        FUNCTION_SOURCE,
        Vec::new(),
        Vec::new(),
        now,
    )
    .await?;

    // The sandbox probe holds no secret and needs no credential, so it deploys
    // before the gate below: a repeated run that cannot re-issue the service
    // credential still leaves this one deployed. It declares one egress host --
    // a name RFC 2606 guarantees will never resolve -- so the probe can show
    // the difference between a grant that exists and a destination that does
    // not, without ever touching the real network.
    deploy_sample(
        &functions,
        actor,
        tenant,
        SANDBOX_FUNCTION_NAME,
        SANDBOX_FUNCTION_SOURCE,
        Vec::new(),
        vec!["egress-probe.invalid".to_owned()],
        now,
    )
    .await?;

    // The second sample carries the scoped credential as a supplied function
    // secret. Only the run that issued the credential can write the secret --
    // the value is unrecoverable afterwards -- so a later run leaves the
    // already-deployed function and its already-attached secret alone.
    let secret_name = FunctionSecretName::parse(SERVICE_FUNCTION_SECRET)
        .map_err(|_| "function secret name is invalid".to_owned())?;
    match service_credential {
        Some(credential) => {
            let value = FunctionSecretValue::parse(credential)
                .map_err(|_| "service credential is not a usable secret value".to_owned())?;
            credentials
                .create_function_secret_with_value(actor, tenant, secret_name.clone(), value, now)
                .await
                .map_err(|error| format!("function secret could not be created: {error:?}"))?;
        }
        None => {
            eprintln!(
                "no newly issued service credential; leaving the {SERVICE_FUNCTION_NAME} function \
                 and its {SERVICE_FUNCTION_SECRET} secret as they are"
            );
            return Ok(());
        }
    }
    deploy_sample(
        &functions,
        actor,
        tenant,
        SERVICE_FUNCTION_NAME,
        SERVICE_FUNCTION_SOURCE,
        vec![secret_name],
        Vec::new(),
        now,
    )
    .await
}

/// One sample function, from creation to a promoted version. Already deployed
/// is success: repeated runs must not duplicate a version.
#[expect(clippy::too_many_arguments, reason = "a bootstrap-only helper")]
async fn deploy_sample(
    functions: &FunctionAdminService,
    actor: &DeveloperPrincipal,
    tenant: &TenantScope,
    function_name: &str,
    source: &str,
    secret_names: Vec<FunctionSecretName>,
    allowed_hosts: Vec<String>,
    now: u64,
) -> Result<(), String> {
    let name =
        FunctionName::parse(function_name).map_err(|_| "function name is invalid".to_owned())?;
    if functions
        .get_function(actor, tenant, &name, now)
        .await
        .is_ok()
    {
        return Ok(());
    }

    functions
        .create_function(
            actor,
            NewFunction {
                tenant: tenant.clone(),
                name: name.clone(),
                configuration: FunctionConfiguration {
                    verify_jwt: false,
                    regions: vec![FUNCTION_REGION.to_owned()],
                    secret_names,
                    allowed_hosts,
                    limits: FunctionLimits {
                        cpu_milliseconds: 1_000,
                        wall_milliseconds: 10_000,
                        memory_bytes: 128 * 1024 * 1024,
                        request_bytes: 1024 * 1024,
                        response_bytes: 1024 * 1024,
                        concurrency: 4,
                    },
                },
                now_unix_seconds: now,
            },
        )
        .await
        .map_err(|error| format!("function could not be created: {error:?}"))?;

    let outcome = functions
        .upload_bundle(
            actor,
            tenant,
            FunctionBundleUpload::Source {
                entrypoint: FUNCTION_ENTRYPOINT.to_owned(),
                files: vec![FunctionSourceFile {
                    path: FUNCTION_ENTRYPOINT.to_owned(),
                    contents: source.as_bytes().to_vec(),
                }],
                dependencies: BTreeMap::new(),
            },
            now,
        )
        .await
        .map_err(|error| format!("function bundle could not be uploaded: {error:?}"))?;
    let artifact = outcome
        .artifact
        .ok_or_else(|| format!("function bundle was rejected: {:?}", outcome.diagnostics))?;

    functions
        .deploy_version(
            actor,
            NewFunctionVersion {
                tenant: tenant.clone(),
                function_name: name.clone(),
                version: 1,
                bundle_digest: artifact.digest().to_owned(),
                entrypoint: FUNCTION_ENTRYPOINT.to_owned(),
                runtime_version: RUNTIME_VERSION.to_owned(),
                now_unix_seconds: now,
            },
        )
        .await
        .map_err(|error| format!("function version could not be deployed: {error:?}"))?;
    functions
        .check_version_health(actor, tenant, &name, 1, now)
        .await
        .map_err(|error| format!("function version health check failed: {error:?}"))?;
    functions
        .promote(actor, tenant, &name, 1, now)
        .await
        .map_err(|error| format!("function version could not be promoted: {error:?}"))?;
    Ok(())
}

/// Audit output is not part of what the bootstrap reports, and the control
/// plane writes its own records once it is running.
struct DiscardedAudit;

#[async_trait::async_trait]
impl ControlAuditSink for DiscardedAudit {
    fn record(&self, _event: ControlAuditEvent) {}

    async fn commit(
        &self,
        adapter: &dyn KvAdapter,
        write: mako_storage::AtomicWrite,
        _events: &[ControlAuditEvent],
    ) -> mako_storage::StorageResult<mako_storage::CompareAndWriteResult> {
        adapter.compare_and_write(write).await
    }
}

/// The schema the bootstrapped collection uses. Policy compilation validates
/// expressions against this same schema, so both must read it from one place.
fn collection_schema() -> serde_json::Value {
    // Matches the todo shape the reference application under examples/local-first
    // replicates, so a bootstrapped tenant is directly usable by it.
    json!({
        "type": "object",
        "required": ["id", "ownerId", "title", "updatedAt"],
        "properties": {
            "id": { "type": "string" },
            "ownerId": { "type": "string" },
            "title": { "type": "string" },
            "updatedAt": { "type": "integer" }
        },
        "additionalProperties": true
    })
}

/// Activate a permissive document policy for the bootstrapped collection.
///
/// Document authorization is default-deny, so without an active policy every
/// write is refused and the tenant is unusable. This grants full access to any
/// authenticated application user, which is appropriate for a throwaway local
/// tenant and for nothing else: it is why the bootstrap refuses to run outside
/// a local environment.
async fn install_development_policy(
    graph: &DataPlaneGraph,
    tenant: &TenantScope,
    collection_id: &CollectionId,
) -> Result<(), String> {
    let scope = CollectionScope::new(tenant.clone(), collection_id.clone());
    let store = graph
        .policy_store(tenant, scope.clone())
        .map_err(|_| "policy store is unavailable".to_owned())?;
    if store
        .active_policy()
        .await
        .map_err(|_| "active policy could not be read".to_owned())?
        .is_some()
    {
        return Ok(());
    }

    let version = PolicyVersion::new(1).map_err(|_| "policy version is invalid".to_owned())?;
    let rule = PolicyRule::new(
        PolicyRuleId::parse("local-development-allow-all")
            .map_err(|_| "policy rule id is invalid".to_owned())?,
        PolicyEffect::Allow,
        [
            DocumentOperation::Create,
            DocumentOperation::Read,
            DocumentOperation::Update,
            DocumentOperation::Delete,
        ],
        "true",
    )
    .map_err(|_| "policy rule is invalid".to_owned())?;
    let policy = PolicySet::new(scope, version, PolicyState::Draft, [rule], [])
        .map_err(|_| "policy set is invalid".to_owned())?;

    match store.create_draft(&policy).await {
        Ok(()) => {}
        Err(error) => return Err(format!("policy draft could not be created: {error:?}")),
    }

    let schema = collection_schema();
    store
        .activate(version, &schema, &PolicyCompiler::default())
        .await
        .map(|_| ())
        .map_err(|error| format!("policy could not be activated: {error:?}"))
}

/// The collection every bootstrapped tenant gets: a minimal RxDB-shaped
/// document with a string primary key.
async fn install_collection(
    engine: &mako_documents::DocumentEngine,
    tenant: &TenantScope,
    collection_id: &CollectionId,
    durability: Durability,
) -> Result<(), String> {
    let metadata = CollectionMetadata::new(
        collection_id.clone(),
        CollectionMetadataVersion::new(1).map_err(|_| "metadata version is invalid".to_owned())?,
        SchemaVersion::new(1).map_err(|_| "schema version is invalid".to_owned())?,
        collection_schema(),
        PrimaryKeyDefinition::field("id").map_err(|_| "primary key is invalid".to_owned())?,
        SchemaCompatibility::Compatible,
        CollectionLifecycle::Active,
    )
    .map_err(|_| "collection metadata is invalid".to_owned())?;
    let scoped = engine
        .scope_collection(
            tenant,
            CollectionScope::new(tenant.clone(), collection_id.clone()),
        )
        .map_err(|_| "collection scope is invalid".to_owned())?;
    scoped
        .install_collection_metadata(&metadata, durability)
        .await
        .map(|_| ())
        .map_err(|error| format!("collection metadata could not be installed: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstrap_is_refused_outside_a_local_environment() {
        assert!(ensure_local(DeploymentEnvironment::Local).is_ok());
        for environment in [
            DeploymentEnvironment::Development,
            DeploymentEnvironment::Staging,
            DeploymentEnvironment::Production,
        ] {
            let refusal = ensure_local(environment).expect_err("must refuse");
            assert!(refusal.contains("refusing to run"));
        }
    }

    /// The service function's body is a source literal, so the names it reads
    /// cannot be checked by the compiler. Drift here would deploy a function
    /// that looks right and fails at its first request.
    #[test]
    fn the_service_function_reads_the_names_the_bootstrap_actually_seeds() {
        for name in [
            SERVICE_FUNCTION_SECRET,
            SERVICE_FUNCTION_DOCUMENT_ID,
            COLLECTION_ID,
        ] {
            assert!(
                SERVICE_FUNCTION_SOURCE.contains(name),
                "the {SERVICE_FUNCTION_NAME} function does not mention {name}"
            );
        }
        // The whole point of the sample: it imports the SDK the runtime
        // supplies rather than vendoring one, and writes an id that has to be
        // escaped in the path.
        assert!(SERVICE_FUNCTION_SOURCE.contains("\"@mako-cloud/edge-sdk\""));
        assert!(SERVICE_FUNCTION_DOCUMENT_ID.contains(':'));
        FunctionName::parse(SERVICE_FUNCTION_NAME).expect("service function name");
        ProjectCredentialId::parse(SERVICE_CREDENTIAL_ID).expect("service credential id");
        FunctionSecretName::parse(SERVICE_FUNCTION_SECRET).expect("service function secret name");
    }

    #[test]
    fn seeded_identifiers_are_valid_and_fixed() {
        // Fixed identifiers are what make repeated runs deterministic and let
        // the smoke test address the tenant without discovery.
        ProjectId::parse(PROJECT_ID).expect("project id");
        EnvironmentId::parse(ENVIRONMENT_ID).expect("environment id");
        CollectionId::parse(COLLECTION_ID).expect("collection id");
        DeveloperIdentityId::parse(DEVELOPER_ID).expect("developer id");
        OrganizationId::parse(ORGANIZATION_ID).expect("organization id");
        ProjectCredentialId::parse(PUBLIC_KEY_ID).expect("credential id");
        NormalizedEmail::parse(DEVELOPER_EMAIL).expect("developer email");
    }

    #[test]
    fn seeded_collection_is_servable() {
        // A collection the data plane will not serve is useless to the smoke
        // test, so the seeded metadata must be active and compatible.
        let engine = mako_documents::DocumentEngine::new(std::sync::Arc::new(
            mako_storage::MemoryAdapter::new(),
        ));
        let tenant = TenantScope::new(
            ProjectId::parse(PROJECT_ID).expect("project"),
            EnvironmentId::parse(ENVIRONMENT_ID).expect("environment"),
        );
        let collection_id = CollectionId::parse(COLLECTION_ID).expect("collection");
        block_on(install_collection(
            &engine,
            &tenant,
            &collection_id,
            Durability::Memory,
        ))
        .expect("install");

        let scoped = engine
            .scope_collection(
                &tenant,
                CollectionScope::new(tenant.clone(), collection_id.clone()),
            )
            .expect("scope");
        let stored = block_on(scoped.collection_metadata())
            .expect("load")
            .expect("metadata present");
        assert_eq!(stored.lifecycle(), CollectionLifecycle::Active);
        assert_eq!(stored.compatibility(), SchemaCompatibility::Compatible);
        assert_eq!(stored.collection_id(), &collection_id);
    }
}
