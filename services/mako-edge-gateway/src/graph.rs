use std::{
    collections::HashMap,
    error::Error,
    fmt,
    net::SocketAddr,
    num::{NonZeroU64, NonZeroUsize},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use async_trait::async_trait;
use futures::executor::block_on;
use mako_api::{EnvironmentId, ProjectId, TenantScope};
use mako_audit::{
    ActorIdentity, AuditCategory, AuditEvent, AuditOutcome, AuditStore, AuditStoreConfig,
    CorrelationId, CursorSigningKey, RequestId, ResourceReference, SafeAttributes, SignalContext,
    SignalScope, TelemetryRedactor, TraceId,
};
use mako_config::{DeploymentEnvironment, ServiceConfig, ServiceKind};
use mako_edge_gateway::{
    FunctionAccessTokenVerifier, FunctionInvocationActor, FunctionInvocationAuditEvent,
    FunctionInvocationAuditOutcome, FunctionInvocationAuditSink, FunctionMetricEvent,
    FunctionMetricsSink, FunctionRouteError, FunctionRouteResolver,
    GatewayFunctionInvocationAdmission, RegionalDeploymentHealth, ResolvedFunctionRoute,
};
use mako_gateway::{
    AccessTokenVerificationError, GatewayQuotaEngine, GatewayQuotaEngineConfig, GatewayQuotaLimit,
    GatewayQuotaPolicy, GatewayQuotaResource, GatewayQuotaWindow, VerifiedAccessIdentity,
    VerifiedEmail,
};
use mako_identity::{AccessAuthorizationEpochs, AppUserId, SessionId};
use mako_internal_rpc::{
    DeploymentKey, EdgeToControlClient, EdgeToDataClient, FunctionSecretResolutionRequest,
    FunctionSecretResolutionResponse, IdentityVerificationOperation, IdentityVerificationRequest,
    IdentityVerificationResponse, InternalCaller, InternalHttpClient, InternalHttpClientConfig,
    InternalRequestAuthenticator, RocksInternalReplayGuard,
};

use mako_service_runtime::{ReadinessProbe, ReadinessSnapshot};
use mako_storage::{
    Durability, KvAdapter, ProductionRocksDb, ProductionRocksDbConfig, ProductionVolumeIdentity,
    RocksDbAdapter, RocksDbConfig, StorageError, StorageReadiness, check_storage_readiness,
};
use mako_telemetry_client::TelemetryEmitter;
use rand_core::{OsRng, RngCore};

use crate::runtime::LoopbackRuntimeInvoker;

const AUDIT_RETENTION_MILLISECONDS: u64 = 90 * 24 * 60 * 60 * 1_000;

enum StorageOwner {
    Local(RocksDbAdapter),
    Production(Box<ProductionRocksDb>),
}

impl StorageOwner {
    fn open(config: &ServiceConfig) -> Result<Self, StorageError> {
        if config.environment == DeploymentEnvironment::Production {
            let identity = ProductionVolumeIdentity::new(
                config.service.name(),
                format!("{}-{}", config.service.name(), config.region),
            )?;
            return block_on(ProductionRocksDb::open(ProductionRocksDbConfig {
                cleanup: Some(config.rocksdb.cleanup),
                replication: config.rocksdb.replication.clone(),
                database_path: config.rocksdb.path.clone(),
                identity,
                maximum_batch_operations: config.rocksdb.maximum_batch_operations,
                maximum_scan_items: config.rocksdb.maximum_scan_items,
                transaction_lock_timeout: config.rocksdb.transaction_lock_timeout,
                transaction_expiration: config.rocksdb.transaction_expiration,
                disk_warning_free_bytes: config.rocksdb.disk_warning_free_bytes,
                disk_critical_free_bytes: config.rocksdb.disk_critical_free_bytes,
            }))
            .map(Box::new)
            .map(Self::Production);
        }
        let mut rocks = RocksDbConfig::new(&config.rocksdb.path);
        rocks.cleanup = Some(config.rocksdb.cleanup);
        rocks.replication = config.rocksdb.replication.clone();
        rocks.minimum_durability = Durability::Sync;
        rocks.maximum_batch_operations = config.rocksdb.maximum_batch_operations;
        rocks.maximum_scan_items = config.rocksdb.maximum_scan_items;
        RocksDbAdapter::open(rocks).map(Self::Local)
    }

    fn adapter(&self) -> RocksDbAdapter {
        match self {
            Self::Local(adapter) => adapter.clone(),
            Self::Production(storage) => storage.adapter().clone(),
        }
    }
}

/// How long a resolved route may be reused.
///
/// Short enough that promoting, rolling back, or retiring a function takes
/// effect within it, and comfortably inside the ten-second validity stamped
/// onto regional deployment health.
const ROUTE_CACHE_TTL: Duration = Duration::from_secs(5);
/// Bounded so a tenant cannot grow this without limit by invoking many names.
const ROUTE_CACHE_CAPACITY: usize = 1_024;

/// Keyed by project reference and function name.
type RouteKey = (String, String);
/// One resolution gate per function.
type RouteGates = Arc<Mutex<HashMap<RouteKey, Arc<Mutex<()>>>>>;

#[derive(Clone)]
struct CachedRoute {
    resolved_at: Instant,
    organization_id: String,
    function_name: String,
    active_version: u64,
    selected_regions: Vec<String>,
    verify_jwt: bool,
    request_limit_bytes: u64,
    response_limit_bytes: u64,
    custom_domains: Vec<String>,
    allowed_origins: Vec<String>,
}

/// Resolves a function's routing configuration from the control plane.
///
/// Resolution used to run on every single invocation, and the internal-RPC
/// client opens a fresh TCP connection per call, so sustained function traffic
/// filled the ephemeral port range with TIME-WAIT sockets until connections
/// started failing and the gateway answered "function routing is unavailable".
/// Measured at 64 concurrent invocations, more than half were failing and the
/// rate worsened with each burst.
///
/// Routing configuration changes rarely, so it is cached for a bounded
/// interval. Nothing secret is cached: the resolution response carries function
/// secrets, and this deliberately keeps none of them.
#[derive(Clone)]
pub(crate) struct PrivateRouteResolver {
    client: EdgeToControlClient,
    region: String,
    cache: Arc<Mutex<HashMap<RouteKey, CachedRoute>>>,
    /// One gate per function, so concurrent invocations of the same function
    /// resolve it once between them instead of all at once.
    resolving: RouteGates,
}

impl PrivateRouteResolver {
    fn new(client: EdgeToControlClient, region: String) -> Self {
        Self {
            client,
            region,
            cache: Arc::new(Mutex::new(HashMap::new())),
            resolving: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn gate(&self, key: &RouteKey) -> Option<Arc<Mutex<()>>> {
        let mut resolving = self.resolving.lock().ok()?;
        if resolving.len() > ROUTE_CACHE_CAPACITY {
            resolving.retain(|_, gate| Arc::strong_count(gate) > 1);
        }
        Some(Arc::clone(
            resolving
                .entry(key.clone())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        ))
    }

    fn cached(&self, key: &RouteKey) -> Option<CachedRoute> {
        let mut cache = self.cache.lock().ok()?;
        let entry = cache.get(key)?;
        if entry.resolved_at.elapsed() > ROUTE_CACHE_TTL {
            cache.remove(key);
            return None;
        }
        Some(entry.clone())
    }

    fn remember(&self, key: RouteKey, route: CachedRoute) {
        let Ok(mut cache) = self.cache.lock() else {
            return;
        };
        if cache.len() >= ROUTE_CACHE_CAPACITY {
            cache.retain(|_, entry| entry.resolved_at.elapsed() <= ROUTE_CACHE_TTL);
            if cache.len() >= ROUTE_CACHE_CAPACITY {
                return;
            }
        }
        cache.insert(key, route);
    }

    /// Deployment health carries its own validity stamp, so it is rebuilt on
    /// every hit rather than served from a cached moment in the past.
    fn route_from(&self, tenant: TenantScope, cached: CachedRoute) -> ResolvedFunctionRoute {
        let regional_deployments = cached
            .selected_regions
            .iter()
            .map(|region| RegionalDeploymentHealth {
                region: region.clone(),
                healthy: region == &self.region,
                valid_until_unix_seconds: now_unix_seconds().saturating_add(10),
            })
            .collect();
        ResolvedFunctionRoute {
            tenant,
            organization_id: cached.organization_id,
            function_name: cached.function_name,
            active_version: cached.active_version,
            selected_regions: cached.selected_regions,
            regional_deployments,
            verify_jwt: cached.verify_jwt,
            request_limit_bytes: cached.request_limit_bytes,
            response_limit_bytes: cached.response_limit_bytes,
            custom_domains: cached.custom_domains,
            allowed_origins: cached.allowed_origins,
        }
    }
}

#[async_trait]
impl FunctionRouteResolver for PrivateRouteResolver {
    async fn resolve(
        &self,
        project_ref: &str,
        function_name: &str,
    ) -> Result<Option<ResolvedFunctionRoute>, FunctionRouteError> {
        // A reference that names no environment, a bare project id say, is an
        // address nothing can own: not found, like an unknown function. It used
        // to be reported as unavailable, a 503 that tells the client to retry.
        let Some(tenant) = tenant_from_project_ref(project_ref) else {
            return Ok(None);
        };
        let key = (project_ref.to_owned(), function_name.to_owned());
        if let Some(cached) = self.cached(&key) {
            return Ok(Some(self.route_from(tenant, cached)));
        }
        // A cold entry used to let every concurrent invocation of the same
        // function resolve it simultaneously. Measured on the public beta, a
        // burst of 32 identical invocations against an expired entry failed a
        // third of the time while the same burst against a warm one was clean.
        // Whichever thread takes this gate resolves once; the rest find the
        // result already cached when they take their turn.
        let gate = self.gate(&key);
        let _resolving = gate.as_ref().map(|gate| gate.lock());
        if let Some(cached) = self.cached(&key) {
            return Ok(Some(self.route_from(tenant, cached)));
        }
        let request_id = internal_request_id("route", project_ref, function_name);
        let response: FunctionSecretResolutionResponse = match self.client.resolve(
            &tenant,
            &request_id,
            &FunctionSecretResolutionRequest {
                project_ref: project_ref.to_owned(),
                function_name: function_name.to_owned(),
                region: self.region.clone(),
            },
        ) {
            Ok(response) => response,
            Err(mako_internal_rpc::InternalClientError::Remote { status: 404, .. }) => {
                return Ok(None);
            }
            Err(_) => return Err(FunctionRouteError::Unavailable),
        };
        let organization_id = response.organization_id.clone();
        if response.function_name != function_name
            || response.version == 0
            || response.secrets.iter().any(|secret| {
                secret.name.is_empty()
                    || secret.version == 0
                    || secret.value.len() > 64 * 1024
                    || secret.value.chars().any(char::is_control)
            })
        {
            return Err(FunctionRouteError::Unavailable);
        }
        let cached = CachedRoute {
            resolved_at: Instant::now(),
            organization_id,
            function_name: response.function_name,
            active_version: response.version,
            selected_regions: response.selected_regions,
            verify_jwt: response.verify_jwt,
            request_limit_bytes: response.request_limit_bytes,
            response_limit_bytes: response.response_limit_bytes,
            custom_domains: response.custom_domains,
            allowed_origins: response.allowed_origins,
        };
        self.remember(key, cached.clone());
        Ok(Some(self.route_from(tenant, cached)))
    }
}

/// How long a hostname's tenant (or its absence) is reused, like a route.
const CUSTOM_DOMAIN_CACHE_TTL: Duration = ROUTE_CACHE_TTL;
const CUSTOM_DOMAIN_CACHE_CAPACITY: usize = ROUTE_CACHE_CAPACITY;
const CUSTOM_DOMAIN_LOOKUP_TIMEOUT: Duration = Duration::from_secs(2);
const CUSTOM_DOMAIN_LOOKUP_PATH: &str = "/_internal/v1/custom-domains/ask";
const MAXIMUM_LOOKUP_RESPONSE_BYTES: usize = 16 * 1024;

/// Which environment a custom hostname belongs to, from the control plane's
/// loopback-only `ask` endpoint -- the same answer Caddy's on-demand TLS
/// consults, so a hostname is served here only if a certificate could be
/// issued for it. The answer is the *candidate* tenant; the route the
/// control plane then resolves for that tenant repeats the verified list,
/// and the request is served only if its host is in it.
pub(crate) struct CustomDomainLookup {
    endpoint: SocketAddr,
    cache: Mutex<HashMap<String, (Instant, Option<TenantScope>)>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CustomDomainLookupError {
    Unavailable,
}

impl CustomDomainLookup {
    fn new(endpoint: SocketAddr) -> Self {
        Self {
            endpoint,
            cache: Mutex::new(HashMap::new()),
        }
    }

    /// The environment `hostname` is verified for, or `None`.
    pub(crate) fn tenant_for(
        &self,
        hostname: &str,
    ) -> Result<Option<TenantScope>, CustomDomainLookupError> {
        if let Ok(cache) = self.cache.lock()
            && let Some((resolved_at, tenant)) = cache.get(hostname)
            && resolved_at.elapsed() <= CUSTOM_DOMAIN_CACHE_TTL
        {
            return Ok(tenant.clone());
        }
        let tenant = self.fetch(hostname)?;
        if let Ok(mut cache) = self.cache.lock() {
            if cache.len() >= CUSTOM_DOMAIN_CACHE_CAPACITY {
                cache
                    .retain(|_, (resolved_at, _)| resolved_at.elapsed() <= CUSTOM_DOMAIN_CACHE_TTL);
            }
            if cache.len() < CUSTOM_DOMAIN_CACHE_CAPACITY {
                cache.insert(hostname.to_owned(), (Instant::now(), tenant.clone()));
            }
        }
        Ok(tenant)
    }

    fn fetch(&self, hostname: &str) -> Result<Option<TenantScope>, CustomDomainLookupError> {
        let (status, body) = loopback_get(
            self.endpoint,
            &format!("{CUSTOM_DOMAIN_LOOKUP_PATH}?domain={hostname}"),
        )
        .map_err(|_| CustomDomainLookupError::Unavailable)?;
        match status {
            200 => {
                let answer: CustomDomainAnswer = serde_json::from_slice(&body)
                    .map_err(|_| CustomDomainLookupError::Unavailable)?;
                if answer.hostname != hostname {
                    return Err(CustomDomainLookupError::Unavailable);
                }
                Ok(Some(TenantScope::new(
                    ProjectId::parse(answer.project_id)
                        .map_err(|_| CustomDomainLookupError::Unavailable)?,
                    EnvironmentId::parse(answer.environment_id)
                        .map_err(|_| CustomDomainLookupError::Unavailable)?,
                )))
            }
            404 => Ok(None),
            _ => Err(CustomDomainLookupError::Unavailable),
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct CustomDomainAnswer {
    hostname: String,
    project_id: String,
    environment_id: String,
}

/// One plain HTTP/1.1 GET over loopback: the status and the body.
fn loopback_get(endpoint: SocketAddr, path_and_query: &str) -> std::io::Result<(u16, Vec<u8>)> {
    use std::io::{Read as _, Write as _};

    if !endpoint.ip().is_loopback() {
        return Err(std::io::Error::other("lookup endpoint is not loopback"));
    }
    let mut stream = std::net::TcpStream::connect_timeout(&endpoint, CUSTOM_DOMAIN_LOOKUP_TIMEOUT)?;
    stream.set_read_timeout(Some(CUSTOM_DOMAIN_LOOKUP_TIMEOUT))?;
    stream.set_write_timeout(Some(CUSTOM_DOMAIN_LOOKUP_TIMEOUT))?;
    stream.write_all(
        format!(
            "GET {path_and_query} HTTP/1.1\r\nHost: {}\r\nAccept: application/json\r\nConnection: close\r\n\r\n",
            endpoint.ip()
        )
        .as_bytes(),
    )?;
    let mut raw = Vec::new();
    stream
        .take(u64::try_from(MAXIMUM_LOOKUP_RESPONSE_BYTES).unwrap_or(u64::MAX))
        .read_to_end(&mut raw)?;
    let head_end = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| std::io::Error::other("response has no header block"))?;
    let head = String::from_utf8_lossy(&raw[..head_end]).into_owned();
    let mut lines = head.lines();
    let status = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| std::io::Error::other("response has no status"))?;
    let content_length = lines
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.trim().eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse::<usize>().ok());
    let body = raw[head_end + 4..].to_vec();
    if content_length.is_some_and(|length| body.len() < length) {
        return Err(std::io::Error::other("response body is incomplete"));
    }
    Ok((status, body))
}

#[derive(Clone)]
pub(crate) struct PrivateTokenVerifier {
    client: EdgeToDataClient,
}

impl FunctionAccessTokenVerifier for PrivateTokenVerifier {
    fn verify(
        &self,
        token: &str,
        tenant: &TenantScope,
        _now_unix_seconds: u64,
    ) -> Result<VerifiedAccessIdentity, AccessTokenVerificationError> {
        let request_id = internal_request_id(
            "token",
            tenant.project_id().as_str(),
            tenant.environment_id().as_str(),
        );
        let response: IdentityVerificationResponse = self
            .client
            .verify(
                tenant,
                &request_id,
                &IdentityVerificationRequest {
                    operation: IdentityVerificationOperation::AccessToken,
                    presented_credential: token.to_owned(),
                    collection_id: None,
                    requested_operation: None,
                },
            )
            .map_err(|_| AccessTokenVerificationError::Malformed)?;
        let IdentityVerificationResponse::AccessToken {
            user_id,
            role,
            session_id,
            environment_authorization_epoch,
            user_authorization_epoch,
            email,
            email_verified,
            trusted_claims,
        } = response
        else {
            return Err(AccessTokenVerificationError::Malformed);
        };
        VerifiedAccessIdentity::from_authority(
            tenant.clone(),
            AppUserId::parse(user_id).map_err(|_| AccessTokenVerificationError::Malformed)?,
            role,
            VerifiedEmail::parse(email, email_verified).ok(),
            SessionId::parse(session_id).map_err(|_| AccessTokenVerificationError::Malformed)?,
            AccessAuthorizationEpochs {
                environment: environment_authorization_epoch,
                user: user_authorization_epoch,
            },
            trusted_claims,
        )
    }
}

pub(crate) struct PersistentFunctionAudit {
    store: AuditStore,
    redactor: TelemetryRedactor,
    healthy: AtomicBool,
    /// Every invocation passes through this sink, so it is also where the
    /// invocation becomes reportable usage.
    telemetry: Arc<TelemetryEmitter>,
}

impl PersistentFunctionAudit {
    fn healthy(&self) -> bool {
        self.healthy.load(Ordering::Acquire)
    }
}

/// Emits one metric record per completed invocation, measured at the gateway.
///
/// Compute time is not something the runtime reports separately, so none is
/// invented: the record carries zero for compute and the measured wall time
/// for latency, and a reader sees an unmeasured field rather than a made-up
/// one.
pub(crate) struct TelemetryFunctionMetrics {
    telemetry: Arc<TelemetryEmitter>,
}

impl FunctionMetricsSink for TelemetryFunctionMetrics {
    fn record(&self, event: FunctionMetricEvent) {
        self.telemetry.record(mako_api::ObservabilityRecord {
            tenant: event.tenant,
            timestamp_unix_milliseconds: now_unix_seconds().max(1).saturating_mul(1_000),
            payload: mako_api::ObservabilityPayload::FunctionMetric {
                function_name: event.function_name,
                version: event.version,
                region: event.region,
                invocation_count: 1,
                error_count: u64::from(event.response_status >= 500),
                latency_milliseconds: event.elapsed_milliseconds,
                compute_milliseconds: 0,
            },
        });
    }
}

impl FunctionInvocationAuditSink for PersistentFunctionAudit {
    fn record(&self, event: FunctionInvocationAuditEvent) {
        let context = &event.context;
        let actor = match &context.actor {
            FunctionInvocationActor::ApplicationUser {
                user_id,
                session_id,
            } => ActorIdentity::ApplicationUser {
                actor_id: user_id.clone(),
                session_id: session_id.clone(),
            },
            FunctionInvocationActor::PublicWebhook => ActorIdentity::Anonymous,
            FunctionInvocationActor::Schedule {
                schedule_id,
                run_id,
            } => ActorIdentity::System {
                component: format!("function-scheduler/{schedule_id}/{run_id}"),
            },
        };
        // Only an admitted invocation ran, so only that is charged as usage.
        // A throttled or rejected one is still audited below.
        if matches!(event.outcome, FunctionInvocationAuditOutcome::Admitted) {
            self.telemetry.record(mako_api::ObservabilityRecord {
                tenant: context.tenant.clone(),
                timestamp_unix_milliseconds: now_unix_seconds().max(1).saturating_mul(1_000),
                payload: mako_api::ObservabilityPayload::Usage {
                    resource: mako_api::QuotaResource::EdgeInvocationsPerMonth,
                    quantity: 1,
                    unit: "invocations".to_owned(),
                },
            });
        }
        let outcome = match event.outcome {
            FunctionInvocationAuditOutcome::Admitted => AuditOutcome::Allowed,
            FunctionInvocationAuditOutcome::Throttled
            | FunctionInvocationAuditOutcome::QuotaRejected => AuditOutcome::Denied,
            FunctionInvocationAuditOutcome::RuntimeRejected => AuditOutcome::Failed,
        };
        let digest = blake3::hash(format!("{}:{:?}", context.request_id, event.outcome).as_bytes())
            .to_hex()
            .to_string();
        let built = (|| {
            Some(AuditEvent {
                context: SignalContext::new(
                    SignalScope::Tenant {
                        tenant: context.tenant.clone(),
                        organization_id: Some(context.organization_id.clone()),
                    },
                    actor,
                    ResourceReference::new("function", context.function_name.clone()).ok()?,
                    RequestId::parse(context.request_id.clone()).ok()?,
                    CorrelationId::parse(context.request_id.clone()).ok()?,
                    TraceId::parse(context.trace_id.clone()).ok(),
                )
                .ok()?,
                event_id: format!("evt_{}", &digest[..32]),
                occurred_at_unix_milliseconds: now_unix_seconds().max(1).saturating_mul(1_000),
                action: "function_invoke".to_owned(),
                outcome,
                reason_code: match event.outcome {
                    FunctionInvocationAuditOutcome::Admitted => "admitted",
                    FunctionInvocationAuditOutcome::Throttled => "throttled",
                    FunctionInvocationAuditOutcome::QuotaRejected => "quota_rejected",
                    FunctionInvocationAuditOutcome::RuntimeRejected => "runtime_rejected",
                }
                .to_owned(),
                details: SafeAttributes::default(),
            })
        })();
        let Some(audit) = built else {
            eprintln!("function audit rejected a locally constructed event");
            self.healthy.store(false, Ordering::Release);
            return;
        };
        let result = std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    block_on(self.store.append(
                        &context.tenant,
                        AuditCategory::Function,
                        audit,
                        &self.redactor,
                    ))
                })
                .join()
        });
        match result {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => {
                eprintln!("function audit persistence failed: {error:?}");
                self.healthy.store(false, Ordering::Release);
            }
            Err(_) => {
                eprintln!("function audit persistence worker panicked");
                self.healthy.store(false, Ordering::Release);
            }
        }
    }
}

pub struct EdgeGatewayGraph {
    _storage: StorageOwner,
    adapter: Arc<dyn KvAdapter>,
    pub(crate) routes: PrivateRouteResolver,
    pub(crate) custom_domains: CustomDomainLookup,
    pub(crate) tokens: PrivateTokenVerifier,
    pub(crate) admission: GatewayFunctionInvocationAdmission,
    pub(crate) audit: Arc<PersistentFunctionAudit>,
    pub(crate) metrics: TelemetryFunctionMetrics,
    pub(crate) runtime: LoopbackRuntimeInvoker,
    data_client: EdgeToDataClient,
    control_client: EdgeToControlClient,
    region: String,
    telemetry: Arc<TelemetryEmitter>,
    /// Verifies the control plane's scheduler on the internal hop.
    internal_deployment_key: DeploymentKey,
}

impl EdgeGatewayGraph {
    #[must_use]
    pub fn telemetry(&self) -> &Arc<TelemetryEmitter> {
        &self.telemetry
    }

    pub fn open(config: &ServiceConfig) -> Result<Self, EdgeGatewayGraphError> {
        if config.service != ServiceKind::EdgeGateway {
            return Err(EdgeGatewayGraphError::WrongService);
        }
        let secret = config
            .internal_auth_secret
            .as_ref()
            .ok_or(EdgeGatewayGraphError::MissingKeyMaterial)?;
        let deployment_key = DeploymentKey::derive(secret.expose_secret())?;
        let storage = StorageOwner::open(config)?;
        let adapter: Arc<dyn KvAdapter> = Arc::new(storage.adapter());
        if !block_on(check_storage_readiness(adapter.as_ref(), Durability::Sync)).is_ready()
            && config.rocksdb.replication.is_none()
        {
            return Err(EdgeGatewayGraphError::StorageNotReady);
        }
        let data_client = EdgeToDataClient::new(InternalHttpClient::new(
            InternalHttpClientConfig::loopback(config.data_plane_address),
            deployment_key.clone(),
            InternalCaller::EdgeGateway,
        )?)?;
        let control_client = EdgeToControlClient::new(InternalHttpClient::new(
            InternalHttpClientConfig::loopback(config.control_plane_address),
            deployment_key.clone(),
            InternalCaller::EdgeGateway,
        )?)?;
        let engine = Arc::new(GatewayQuotaEngine::new(
            Arc::clone(&adapter),
            GatewayQuotaEngineConfig {
                durability: Durability::Sync,
                maximum_conflict_retries: NonZeroUsize::new(128).expect("nonzero"),
                maximum_charges_per_request: NonZeroUsize::new(8).expect("nonzero"),
            },
        ));
        let policy = Arc::new(GatewayQuotaPolicy::new([
            (
                GatewayQuotaResource::FunctionInvocations,
                rate_limit(600, 60_000),
            ),
            (
                GatewayQuotaResource::PublicFunctionInvocations,
                rate_limit(120, 60_000),
            ),
            (
                GatewayQuotaResource::FunctionRequestBytes,
                rate_limit(64 * 1024 * 1024, 60_000),
            ),
        ])?);
        let audit_store = AuditStore::new(
            Arc::clone(&adapter),
            AuditStoreConfig {
                durability: Durability::Sync,
                retention_milliseconds: AUDIT_RETENTION_MILLISECONDS,
                maximum_page_records: NonZeroUsize::new(100).expect("nonzero"),
                maximum_export_records: NonZeroUsize::new(10_000).expect("nonzero"),
                maximum_examined_records: NonZeroUsize::new(50_000).expect("nonzero"),
                cursor_signing_key: CursorSigningKey::new(blake3::derive_key(
                    "mako/edge-gateway/audit-cursor-signing/v1",
                    secret.expose_secret().as_bytes(),
                )),
            },
        )?;
        let telemetry = Arc::new(TelemetryEmitter::new(
            config.telemetry_query_address,
            secret.expose_secret(),
            "mako.edge-gateway",
        ));
        let audit = Arc::new(PersistentFunctionAudit {
            store: audit_store,
            redactor: TelemetryRedactor::new([secret.expose_secret()])?,
            healthy: AtomicBool::new(true),
            telemetry: Arc::clone(&telemetry),
        });
        Ok(Self {
            _storage: storage,
            adapter,
            metrics: TelemetryFunctionMetrics {
                telemetry: Arc::clone(&telemetry),
            },
            telemetry,
            routes: PrivateRouteResolver::new(control_client.clone(), config.region.clone()),
            custom_domains: CustomDomainLookup::new(config.control_plane_address),
            tokens: PrivateTokenVerifier {
                client: data_client.clone(),
            },
            admission: GatewayFunctionInvocationAdmission::new(engine, policy),
            audit,
            runtime: LoopbackRuntimeInvoker::new(config.runtime_address),
            data_client,
            control_client,
            region: config.region.clone(),
            internal_deployment_key: deployment_key,
        })
    }

    pub(crate) fn region(&self) -> &str {
        &self.region
    }

    /// Verifies a request the control plane signed for this gateway.
    #[must_use]
    pub fn internal_authenticator(&self) -> InternalRequestAuthenticator {
        InternalRequestAuthenticator::new(
            self.internal_deployment_key.clone(),
            InternalCaller::ControlPlane,
        )
    }

    pub fn internal_replay_guard(
        &self,
        tenant: &TenantScope,
    ) -> Result<RocksInternalReplayGuard, EdgeGatewayGraphError> {
        RocksInternalReplayGuard::new(Arc::clone(&self.adapter), tenant, tenant)
            .map_err(|_| EdgeGatewayGraphError::ReplayGuard)
    }
}

impl ReadinessProbe for EdgeGatewayGraph {
    fn accepts_requests(&self) -> bool {
        self.adapter.accepts_requests()
    }
    fn snapshot(&self) -> ReadinessSnapshot {
        let storage = block_on(check_storage_readiness(
            self.adapter.as_ref(),
            Durability::Sync,
        ));
        let data = self.data_client.dependency_ready().unwrap_or(false);
        let control = self.control_client.dependency_ready().unwrap_or(false);
        let runtime = self.runtime.dependency_ready();
        let audit = self.audit.healthy();
        readiness_snapshot(&storage, data, control, runtime, audit)
    }
}

fn readiness_snapshot(
    storage_readiness: &StorageReadiness,
    data: bool,
    control: bool,
    runtime: bool,
    audit: bool,
) -> ReadinessSnapshot {
    let storage = storage_readiness.is_ready();
    if storage && data && control && runtime && audit {
        ReadinessSnapshot::ready("storage_identity_control_runtime_audit_ready")
    } else {
        ReadinessSnapshot::not_ready(storage_readiness.with_operator_diagnostic(format!(
            "dependencies_not_ready:storage={storage},data={data},control={control},runtime={runtime},audit={audit}"
        )))
    }
}

fn tenant_from_project_ref(value: &str) -> Option<TenantScope> {
    let (project, environment_suffix) = value.rsplit_once("--env_")?;
    Some(TenantScope::new(
        ProjectId::parse(project.to_owned()).ok()?,
        EnvironmentId::parse(format!("env_{environment_suffix}")).ok()?,
    ))
}

fn internal_request_id(domain: &str, left: &str, right: &str) -> String {
    let mut random = [0_u8; 32];
    OsRng.fill_bytes(&mut random);
    let digest = blake3::keyed_hash(
        &random,
        format!("{domain}:{left}:{right}:{}", now_unix_seconds()).as_bytes(),
    )
    .to_hex()
    .to_string();
    format!("req_{}", &digest[..32])
}

fn now_unix_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |duration| duration.as_secs().max(1))
}

fn rate_limit(limit: u64, window_milliseconds: u64) -> GatewayQuotaLimit {
    GatewayQuotaLimit {
        hard: None,
        rate: Some(GatewayQuotaWindow {
            limit: NonZeroU64::new(limit).expect("nonzero quota limit"),
            window_milliseconds: NonZeroU64::new(window_milliseconds)
                .expect("nonzero quota window"),
        }),
    }
}

#[derive(Debug)]
pub enum EdgeGatewayGraphError {
    WrongService,
    MissingKeyMaterial,
    StorageNotReady,
    ReplayGuard,
    Storage(StorageError),
    Internal(mako_internal_rpc::InternalClientError),
    InternalAuth(mako_internal_rpc::InternalAuthError),
    Quota(mako_gateway::GatewayQuotaError),
    Audit(mako_audit::AuditStoreError),
    Redaction(mako_audit::RedactionError),
}

impl fmt::Display for EdgeGatewayGraphError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Self::Storage(error) = self {
            return write!(
                formatter,
                "edge gateway storage could not be opened: {error}"
            );
        }
        formatter.write_str("edge gateway production composition failed")
    }
}

impl Error for EdgeGatewayGraphError {}

impl From<StorageError> for EdgeGatewayGraphError {
    fn from(value: StorageError) -> Self {
        Self::Storage(value)
    }
}
impl From<mako_internal_rpc::InternalClientError> for EdgeGatewayGraphError {
    fn from(value: mako_internal_rpc::InternalClientError) -> Self {
        Self::Internal(value)
    }
}
impl From<mako_internal_rpc::InternalAuthError> for EdgeGatewayGraphError {
    fn from(value: mako_internal_rpc::InternalAuthError) -> Self {
        Self::InternalAuth(value)
    }
}
impl From<mako_gateway::GatewayQuotaError> for EdgeGatewayGraphError {
    fn from(value: mako_gateway::GatewayQuotaError) -> Self {
        Self::Quota(value)
    }
}
impl From<mako_audit::AuditStoreError> for EdgeGatewayGraphError {
    fn from(value: mako_audit::AuditStoreError) -> Self {
        Self::Audit(value)
    }
}
impl From<mako_audit::RedactionError> for EdgeGatewayGraphError {
    fn from(value: mako_audit::RedactionError) -> Self {
        Self::Redaction(value)
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use mako_config::ConfigLoader;
    use mako_storage::{ProductionVolumeIdentity, provision_production_volume};
    use tempfile::{Builder, TempDir};

    use super::*;

    #[test]
    fn a_storage_corruption_signal_names_the_runbook_in_the_readiness_detail() {
        let directory = local_tempdir("edge-gateway-corruption-readiness");
        let adapter = RocksDbAdapter::open(RocksDbConfig::new(directory.path().join("rocksdb")))
            .expect("open RocksDB");
        let mut storage = block_on(check_storage_readiness(&adapter, Durability::Sync));
        assert_eq!(
            readiness_snapshot(&storage, true, true, true, true),
            ReadinessSnapshot::ready("storage_identity_control_runtime_audit_ready")
        );
        // Another dependency failing says nothing about storage.
        assert_eq!(
            readiness_snapshot(&storage, true, false, true, true).detail,
            "dependencies_not_ready:storage=true,data=true,control=false,runtime=true,audit=true"
        );

        // What storage reports once RocksDB has signalled corruption.
        storage.status = mako_storage::ReadinessStatus::NotReady;
        storage.failures = vec![mako_storage::ReadinessFailure::HealthNotHealthy(
            mako_storage::HealthStatus::Unavailable,
        )];
        storage
            .health
            .as_mut()
            .expect("health report")
            .safe_diagnostic = Some(mako_storage::ROCKSDB_CORRUPTION_DIAGNOSTIC.to_owned());
        let snapshot = readiness_snapshot(&storage, true, true, true, true);
        assert!(!snapshot.ready);
        assert_eq!(
            snapshot.detail,
            format!(
                "dependencies_not_ready:storage=false,data=true,control=true,runtime=true,audit=true;{}",
                mako_storage::ROCKSDB_CORRUPTION_DIAGNOSTIC
            )
        );
        assert!(snapshot.detail.len() <= 512);
    }

    /// Resolution ran on every invocation and the internal-RPC client opens a
    /// connection per call, so sustained function traffic exhausted the
    /// ephemeral port range and the gateway started answering "function routing
    /// is unavailable". These are the properties the cache has to hold for that
    /// not to come back, and for a promotion to still take effect promptly.
    #[test]
    fn resolved_routes_are_reused_briefly_and_never_serve_stale_deployment_health() {
        let directory = local_tempdir("edge-gateway-route-cache");
        let config = config_for(directory.path(), DeploymentEnvironment::Local);
        let graph = EdgeGatewayGraph::open(&config).expect("edge graph");
        let resolver = &graph.routes;
        let key = (
            "prj_example00--env_example00".to_owned(),
            "hello".to_owned(),
        );
        let entry = CachedRoute {
            resolved_at: Instant::now(),
            organization_id: "org_example00".to_owned(),
            function_name: "hello".to_owned(),
            active_version: 7,
            selected_regions: vec![config.region.clone()],
            verify_jwt: true,
            request_limit_bytes: 1_024,
            response_limit_bytes: 2_048,
            custom_domains: vec!["api.example.com".to_owned()],
            allowed_origins: vec!["https://app.example.com".to_owned()],
        };

        resolver.remember(key.clone(), entry.clone());
        let hit = resolver.cached(&key).expect("a fresh entry is reused");
        assert_eq!(hit.active_version, 7);

        // Deployment health carries its own validity window, so a hit must
        // stamp a new one rather than replay the moment it was resolved.
        let tenant = tenant_from_project_ref(&key.0).expect("tenant");
        let route = resolver.route_from(tenant, hit);
        assert!(
            route
                .regional_deployments
                .iter()
                .all(|deployment| deployment.valid_until_unix_seconds > now_unix_seconds()),
            "a cache hit served deployment health that had already expired"
        );

        // Past the interval the entry is not reused, so a promotion, rollback,
        // or retirement takes effect.
        let stale = CachedRoute {
            resolved_at: Instant::now() - (ROUTE_CACHE_TTL + Duration::from_secs(1)),
            ..entry
        };
        resolver.remember(key.clone(), stale);
        assert!(
            resolver.cached(&key).is_none(),
            "an entry older than the cache interval was still reused"
        );
    }

    #[test]
    fn a_reference_without_an_environment_resolves_to_no_function() {
        let directory = local_tempdir("edge-gateway-bare-reference");
        let config = config_for(directory.path(), DeploymentEnvironment::Local);
        let graph = EdgeGatewayGraph::open(&config).expect("edge graph");
        for reference in [
            "prj_example00",
            "prj_example00--",
            "prj_example00--env_",
            "prj_example00--environment",
        ] {
            let route = block_on(graph.routes.resolve(reference, "hello"));
            assert!(
                matches!(route, Ok(None)),
                "{reference} must be not found, not unavailable"
            );
        }
    }

    #[test]
    fn local_graph_registers_only_the_stable_invocation_contract() {
        let directory = local_tempdir("edge-gateway-local");
        let config = config_for(directory.path(), DeploymentEnvironment::Local);
        let graph = Arc::new(EdgeGatewayGraph::open(&config).expect("edge graph"));
        let router = crate::edge_gateway_router(graph).expect("edge routes");
        // Seven methods each on the public shape and the custom-domain shape,
        // at the function's root and under the path it owns, plus the
        // scheduler's internal hop.
        assert_eq!(router.route_count(), 29);
        for method in [
            mako_service_runtime::HttpMethod::Get,
            mako_service_runtime::HttpMethod::Head,
            mako_service_runtime::HttpMethod::Post,
            mako_service_runtime::HttpMethod::Put,
            mako_service_runtime::HttpMethod::Patch,
            mako_service_runtime::HttpMethod::Delete,
            mako_service_runtime::HttpMethod::Options,
        ] {
            assert!(router.permits(
                method,
                "/prj_example00--env_example00/functions/v1/hello-world"
            ));
            // The custom-domain shape: the hostname names the environment.
            assert!(router.permits(method, "/functions/v1/hello-world"));
            // A function owns the path under its name, on both shapes.
            assert!(router.permits(method, "/functions/v1/hello-world/private"));
            assert!(router.permits(
                method,
                "/prj_example00--env_example00/functions/v1/hello-world/orders/42"
            ));
            assert!(!router.permits(method, "/functions/v2/hello-world"));
        }
        assert!(!router.permits(
            mako_service_runtime::HttpMethod::Get,
            "/_internal/v1/control/functions/resolve"
        ));
        // The scheduler's hop is served, on its one method only.
        assert!(router.permits(
            mako_service_runtime::HttpMethod::Post,
            "/_internal/v1/edge/function-schedule-invoke"
        ));
        assert!(!router.permits(
            mako_service_runtime::HttpMethod::Get,
            "/_internal/v1/edge/function-schedule-invoke"
        ));
        assert!(!router.permits(
            mako_service_runtime::HttpMethod::Get,
            "/prj_example00--env_example00/functions/v2/hello-world"
        ));
    }

    #[test]
    fn production_requires_and_opens_only_its_owned_volume() {
        let empty = local_tempdir("edge-gateway-empty-production");
        let empty_config = config_for(empty.path(), DeploymentEnvironment::Production);
        assert!(matches!(
            EdgeGatewayGraph::open(&empty_config),
            Err(EdgeGatewayGraphError::Storage(_))
        ));

        let directory = local_tempdir("edge-gateway-production");
        let config = config_for(directory.path(), DeploymentEnvironment::Production);
        provision_production_volume(
            &config.rocksdb.path,
            ProductionVolumeIdentity::new("mako-edge-gateway", "mako-edge-gateway-us-east-1-beta")
                .expect("volume identity"),
        )
        .expect("provision volume");
        EdgeGatewayGraph::open(&config).expect("production edge graph");
    }

    #[test]
    fn persistent_function_audit_accepts_the_hosted_invocation_shape() {
        let directory = local_tempdir("edge-gateway-audit");
        let config = config_for(directory.path(), DeploymentEnvironment::Local);
        let graph = EdgeGatewayGraph::open(&config).expect("edge graph");
        let tenant = TenantScope::new(
            ProjectId::parse("prj_d2b2dcc3f5acbcc2105200bafbde2134".to_owned()).expect("project"),
            EnvironmentId::parse("env_4cfece7ecdaeba1f83064208c1cd84d6".to_owned())
                .expect("environment"),
        );
        graph.audit.record(FunctionInvocationAuditEvent {
            context: mako_edge_gateway::FunctionInvocationAuditContext {
                tenant,
                organization_id: "org_74d122b2a75fbf4f9fe389f62156f0e9".to_owned(),
                function_name: "qualification-stream".to_owned(),
                version: 1,
                region: "us-east-1-beta".to_owned(),
                regional_failover: false,
                request_id: "req_0123456789abcdef01234567".to_owned(),
                trace_id: "trc_4bf92f3577b34da6a3ce929d0e0e4736".to_owned(),
                actor: FunctionInvocationActor::ApplicationUser {
                    user_id: "usr_8c4c7ec8d2f8ce2d37252f8eed4886df92fe1b5ae166d63ad5beda788df02dc0"
                        .to_owned(),
                    session_id: "ses_0123456789abcdef".to_owned(),
                },
            },
            outcome: FunctionInvocationAuditOutcome::Admitted,
        });
        assert!(graph.audit.healthy());
    }

    /// Invocations are what an edge platform bills for, and the audit sink is
    /// the one place every invocation passes through. Only an invocation that
    /// actually ran may be charged.
    #[test]
    fn only_an_admitted_invocation_is_reported_as_usage() {
        let directory = local_tempdir("edge-gateway-invocation-usage");
        let config = config_for(directory.path(), DeploymentEnvironment::Local);
        let graph = EdgeGatewayGraph::open(&config).expect("edge graph");
        let tenant = TenantScope::new(
            ProjectId::parse("prj_d2b2dcc3f5acbcc2105200bafbde2134".to_owned()).expect("project"),
            EnvironmentId::parse("env_4cfece7ecdaeba1f83064208c1cd84d6".to_owned())
                .expect("environment"),
        );
        let event = |outcome| FunctionInvocationAuditEvent {
            context: mako_edge_gateway::FunctionInvocationAuditContext {
                tenant: tenant.clone(),
                organization_id: "org_74d122b2a75fbf4f9fe389f62156f0e9".to_owned(),
                function_name: "qualification-stream".to_owned(),
                version: 1,
                region: "us-east-1-beta".to_owned(),
                regional_failover: false,
                request_id: "req_0123456789abcdef01234567".to_owned(),
                trace_id: "trc_4bf92f3577b34da6a3ce929d0e0e4736".to_owned(),
                actor: FunctionInvocationActor::PublicWebhook,
            },
            outcome,
        };

        assert_eq!(graph.telemetry().buffered(), 0);
        graph
            .audit
            .record(event(FunctionInvocationAuditOutcome::Admitted));
        assert_eq!(
            graph.telemetry().buffered(),
            1,
            "an admitted invocation was not reported as usage"
        );

        // A caller that was turned away did not run anything, so charging for
        // it would bill a tenant for work the platform refused to do.
        for refused in [
            FunctionInvocationAuditOutcome::Throttled,
            FunctionInvocationAuditOutcome::QuotaRejected,
            FunctionInvocationAuditOutcome::RuntimeRejected,
        ] {
            graph.audit.record(event(refused));
        }
        assert_eq!(
            graph.telemetry().buffered(),
            1,
            "an invocation that never ran was reported as usage"
        );
        assert!(graph.audit.healthy());
    }

    fn config_for(root: &Path, environment: DeploymentEnvironment) -> ServiceConfig {
        let rocksdb = root.join("rocksdb");
        let backup = root.join("backup");
        fs::create_dir_all(&rocksdb).expect("database directory");
        fs::create_dir_all(&backup).expect("backup directory");
        ConfigLoader::from_environment([
            (
                "MAKO_ENVIRONMENT",
                if environment == DeploymentEnvironment::Production {
                    "production"
                } else {
                    "local"
                },
            ),
            ("MAKO_REGION", "us-east-1-beta"),
            ("MAKO_PUBLIC_URL", "https://api.example.test"),
            ("MAKO_ROCKSDB_PATH", rocksdb.to_str().expect("UTF-8 path")),
            (
                "MAKO_ROCKSDB_BACKUP_DESTINATION",
                backup.to_str().expect("UTF-8 path"),
            ),
            ("MAKO_ROCKSDB_DISK_WARNING_FREE_BYTES", "134217728"),
            ("MAKO_ROCKSDB_DISK_CRITICAL_FREE_BYTES", "67108864"),
            (
                "MAKO_INTERNAL_AUTH_SECRET_REF",
                "env:TEST_EDGE_GATEWAY_ROOT_KEY",
            ),
            (
                "TEST_EDGE_GATEWAY_ROOT_KEY",
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            ),
        ])
        .load(ServiceKind::EdgeGateway)
        .expect("configuration")
    }

    fn local_tempdir(prefix: &str) -> TempDir {
        let root = std::env::current_dir()
            .expect("working directory")
            .join(".local");
        fs::create_dir_all(&root).expect("local test root");
        Builder::new()
            .prefix(prefix)
            .tempdir_in(root)
            .expect("temporary directory")
    }
}
