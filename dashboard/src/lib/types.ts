/** Shapes returned by the gateway admin API (`crates/keiko-gateway/src/admin`). */

export type Role = "viewer" | "member" | "admin" | "owner";

export type Me = {
  id: string;
  email: string;
  name: string;
  role: Role;
  org_id: string;
  must_change_password: boolean;
  password_min_length: number;
  auth_provider: string;
  insecure_defaults: string[];
};

export type Settings = {
  require_api_key: boolean;
  account_strategy: "fill-first" | "round-robin";
  sticky_round_robin_limit: number;
  combo_sticky_round_robin_limit: number;
  token_saver_rtk: boolean;
  caveman: boolean;
  log_request_bodies: boolean;
  log_response_bodies: boolean;
  log_max_body_bytes: number;
  log_retention_days: number;
  alert_webhook_url: string | null;
  model_list_mode: string;
  oidc_auto_provision: boolean;
  oidc_default_role: string;
  oidc_allowed_domains: string[];
  login_max_attempts: number;
  login_lockout_minutes: number;
  password_min_length: number;
  password_history: number;
  theme_signals: [string, string, string];
};

export type System = {
  version: string;
  uptime_secs: number;
  providers: number;
  models: number;
  connections: number;
  combos: number;
  mcp_servers: number;
  otel_enabled: boolean;
  oidc_enabled: boolean;
};

export type Group = {
  name: string | null;
  requests: number;
  errors: number;
  input_tokens: number;
  output_tokens: number;
  cache_read_tokens: number;
  cache_write_tokens: number;
  cost_micros: number;
  avg_latency_ms: number;
  p95_latency_ms: number;
};

export type Summary = Record<"total" | "by_model" | "by_key" | "by_team" | "by_provider" | "by_endpoint", Group[]> & {
  all_time: Group;
  top_models: Group[];
};

export type Bucket = {
  bucket: string;
  requests: number;
  errors: number;
  input_tokens: number;
  output_tokens: number;
  cache_read_tokens: number;
  cost_micros: number;
  avg_latency_ms: number;
};

export type Timeseries = { unit: "hour" | "day"; points: Bucket[] };

export type AccountCooldown = {
  connection_id: string;
  provider: string;
  name: string;
  model: string | null;
  remaining_ms: number;
  level: number;
  status: number;
};

export type LogRow = {
  id: string;
  created_at: string;
  trace_id: string | null;
  key_id: string | null;
  key_name: string | null;
  endpoint: string;
  client_format: string;
  requested_model: string | null;
  provider: string | null;
  model: string | null;
  combo: string | null;
  stream: boolean;
  status_code: number;
  error: string | null;
  input_tokens: number;
  output_tokens: number;
  cache_read_tokens: number;
  cache_write_tokens: number;
  reasoning_tokens: number;
  cost_micros: number;
  latency_ms: number;
  ttft_ms: number | null;
  attempt_count: number;
};

export type Attempt = {
  provider: string;
  model: string;
  connection_id: string | null;
  status: number;
  error: string | null;
  latency_ms: number;
  cooldown_ms: number | null;
};

export type LogDetail = Omit<LogRow, "key_name" | "attempt_count"> & {
  user_id: string | null;
  team_id: string | null;
  project_id: string | null;
  connection_id: string | null;
  upstream_latency_ms: number | null;
  attempts: Attempt[];
  request_headers: Record<string, string>;
  request_body: unknown;
  request_body_raw: string | null;
  response_body: string | null;
  response_truncated: boolean;
  client_ip: string | null;
  user_agent: string | null;
};

export type Provider = {
  id: string;
  alias: string | null;
  name: string;
  website: string | null;
  category: string;
  auth_type: string;
  format: string;
  base_url: string | null;
  has_free: boolean;
  custom: boolean;
  supported: boolean;
  model_count: number;
  connection_count: number;
  /** Off means the gateway lists none of its models and refuses calls to them. */
  enabled: boolean;
  /** What `enabled` would be without an admin's choice: on once it has an account, or needs none. */
  enabled_by_default: boolean;
  /** An admin has turned it on or off by hand. */
  state_set: boolean;
  service_kinds: string[];
};

export type Connection = {
  id: string;
  provider_id: string;
  name: string;
  auth_type: "apikey" | "oauth" | "none";
  has_secret: boolean;
  token_expires_at: string | null;
  base_url_override: string | null;
  proxy_url: string | null;
  priority: number;
  is_active: boolean;
  created_at: string;
  cooldown: { remaining_ms: number; level: number; status: number } | null;
};

export type ProviderNode = { id: string; name: string; format: string; base_url: string; headers: Record<string, string> };

export type ConnectionTest = { ok: boolean; status: number; latency_ms: number; model?: string; body?: string; error?: string };

export type Price = { input: number; output: number; cached: number; reasoning: number; cache_creation: number };

export type Model = {
  id: string;
  model: string;
  name: string;
  kind: string;
  provider: string;
  provider_name: string;
  /** How the provider signs in: `apikey`, `oauth`, `cookie` or `none`. */
  auth_type?: string;
  custom: boolean;
  connected: boolean;
  context_window: number | null;
  disabled: boolean;
  provider_enabled: boolean;
  pricing: Price | null;
  meta?: ModelMeta | null;
};

/** Reasoning levels, weakest first, as the gateway names them. */
export const reasoningLevels = ["none", "minimal", "low", "medium", "high", "xhigh", "max"] as const;

/** Limits, modalities and reasoning from the model metadata. Fields the sources lack are missing. */
export type ModelMeta = {
  /** Input limit: the most tokens the prompt can hold. */
  context?: number;
  max_output?: number;
  input?: string[];
  output?: string[];
  reasoning?: { levels: string[]; default?: string; adaptive?: boolean; always_on?: boolean; fixed?: string };
  /** Source of each field, such as `codex-models:gpt-6-astra` or `9router-registry:kiro/gpt-5.6-sol`. */
  src?: Record<string, string>;
  /** Fields that are the model maker's figures, not the serving provider's. */
  maker?: string[];
};

export type MetaSource = { name: string; url: string; license: string; synced_at: string };

export type PriceOverride = Price & { provider_id: string; model_id: string };

export const strategies = ["fallback", "round-robin", "weighted", "cheapest", "least-latency", "smart", "fusion"] as const;
export type Strategy = (typeof strategies)[number];

export type Combo = {
  name: string;
  strategy: Strategy;
  models: string[];
  config: { weights?: Record<string, number>; router_model?: string; judge_model?: string };
};

export type KeyScope = "user" | "team" | "project" | "organization";

export type VirtualKey = {
  id: string;
  name: string;
  key_prefix: string;
  scope: KeyScope;
  owner_user_id: string | null;
  owner_email: string | null;
  team_id: string | null;
  project_id: string | null;
  allowed_models: string[];
  blocked_models: string[];
  allowed_mcp_tools: string[];
  rpm_limit: number | null;
  tpm_limit: number | null;
  expires_at: string | null;
  status: "active" | "revoked";
  created_at: string;
  last_used_at: string | null;
  spend_30d_micros: number;
};

export type Budget = {
  id: string;
  name: string;
  scope_type: "org" | "team" | "project" | "user" | "key" | "model";
  scope_id: string;
  model_pattern: string | null;
  period: "daily" | "weekly" | "monthly" | "total";
  limit_micros: number;
  soft_limit_pct: number;
  action: "block" | "alert";
  spent_micros: number;
};

export type User = {
  id: string;
  email: string;
  name: string;
  role: Role;
  status: "active" | "disabled";
  auth_provider: string;
  created_at: string;
  last_login_at: string | null;
  locked_until: string | null;
};

export type Team = { id: string; name: string; description: string; member_count: number; created_at: string };
export type TeamMember = { user_id: string; email: string; name: string; role: "lead" | "member" };
export type Project = { id: string; name: string; description: string; team_id: string | null; created_at: string };

export type McpServer = {
  id: string;
  name: string;
  transport: "http" | "stdio";
  url: string | null;
  command: string | null;
  args: string[];
  denied_tools: string[];
  enabled: boolean;
  env_keys: string[];
  header_keys: string[];
};

export type McpToolset = {
  server: string;
  ok: boolean;
  error?: string;
  tools?: { name: string; description: string | null; denied: boolean }[];
};

export type McpCall = {
  id: string;
  created_at: string;
  trace_id: string | null;
  key_id: string | null;
  server: string;
  tool: string;
  status: string;
  latency_ms: number;
  arguments: unknown;
  error: string | null;
};

export type AuditEvent = {
  id: string;
  created_at: string;
  actor_email: string | null;
  action: string;
  target: string;
  details: Record<string, unknown>;
  ip: string | null;
};

export type TokenCount = {
  provider: string;
  model: string;
  tokens: number;
  /** False when the count uses a stand-in tokenizer. */
  exact: boolean;
  encoding: string;
  output_tokens: number;
  context_window: number | null;
  pricing: Price | null;
  cost: { input_usd: number; output_usd: number; total_usd: number } | null;
};

/** One usage window of a sign-in, such as ChatGPT's 5-hour limit. */
export type QuotaWindow = { id: string; label: string; used_percent: number; resets_at: string | null; window_seconds: number | null };

/** What the gateway last read of a sign-in's plan limits. */
export type QuotaState = {
  status: "ok" | "stale" | "unavailable" | "unsupported";
  reading: { plan: string | null; windows: QuotaWindow[]; limit_reached: boolean; reset_credits: number | null } | null;
  read_at: string | null;
  error: string | null;
};

/** One active provider account on the Account limits page. */
export type AccountQuota = {
  connection_id: string;
  provider: string;
  provider_name: string;
  name: string;
  auth_type: string;
  kind: "chatgpt" | "claude" | null;
  priority: number;
  paused: { model: string | null; remaining_ms: number; status: number }[];
  quota: QuotaState;
};
