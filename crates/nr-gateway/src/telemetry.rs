//! Observability: tracing terstruktur, ekspor OpenTelemetry (OTLP/HTTP) dengan
//! atribut semantic conventions GenAI, propagasi W3C `traceparent`, dan metrik
//! Prometheus di `/metrics`.

use axum::http::HeaderMap;
use opentelemetry::propagation::{Extractor, TextMapPropagator};
use opentelemetry::trace::{TraceContextExt, TracerProvider as _};
use opentelemetry_otlp::WithExportConfig;
use opentelemetry_sdk::propagation::TraceContextPropagator;
use opentelemetry_sdk::trace::SdkTracerProvider;
use opentelemetry_sdk::Resource;
use tracing_opentelemetry::OpenTelemetrySpanExt;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::EnvFilter;

use crate::config::Config;

pub struct Telemetry {
    pub provider: Option<SdkTracerProvider>,
    pub prometheus: Option<metrics_exporter_prometheus::PrometheusHandle>,
}

impl Telemetry {
    pub fn shutdown(&self) {
        if let Some(p) = &self.provider {
            let _ = p.shutdown();
        }
    }
}

/// Inisialisasi subscriber global. Dipanggil sekali di `main`.
pub fn init(cfg: &Config) -> Telemetry {
    opentelemetry::global::set_text_map_propagator(TraceContextPropagator::new());
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,sqlx=warn,hyper=warn,reqwest=warn"));
    let provider = cfg.otlp_endpoint.as_ref().and_then(|ep| {
        let endpoint = if ep.ends_with("/v1/traces") { ep.clone() } else { format!("{}/v1/traces", ep.trim_end_matches('/')) };
        let exporter = opentelemetry_otlp::SpanExporter::builder().with_http().with_endpoint(endpoint).build().ok()?;
        Some(
            SdkTracerProvider::builder()
                .with_batch_exporter(exporter)
                .with_resource(Resource::builder().with_service_name(cfg.service_name.clone()).build())
                .build(),
        )
    });
    let otel_layer = provider.as_ref().map(|p| tracing_opentelemetry::layer().with_tracer(p.tracer("9router-rs")));
    let registry = tracing_subscriber::registry().with(filter).with(otel_layer);
    if cfg.log_json {
        registry.with(tracing_subscriber::fmt::layer().json()).init();
    } else {
        registry.with(tracing_subscriber::fmt::layer()).init();
    }
    let prometheus = metrics_exporter_prometheus::PrometheusBuilder::new()
        .set_buckets(&[0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0, 120.0])
        .ok()
        .and_then(|b| b.install_recorder().ok());
    Telemetry { provider, prometheus }
}

struct HeaderExtractor<'a>(&'a HeaderMap);

impl Extractor for HeaderExtractor<'_> {
    fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).and_then(|v| v.to_str().ok())
    }
    fn keys(&self) -> Vec<&str> {
        self.0.keys().map(|k| k.as_str()).collect()
    }
}

/// Sambungkan span ke trace induk dari header `traceparent` dan kembalikan trace id.
pub fn link_parent(span: &tracing::Span, headers: &HeaderMap) -> String {
    let parent = TraceContextPropagator::new().extract(&HeaderExtractor(headers));
    if parent.span().span_context().is_valid() {
        span.set_parent(parent);
    }
    let tid = span.context().span().span_context().trace_id();
    if tid != opentelemetry::trace::TraceId::INVALID {
        return tid.to_string();
    }
    if let Some(tp) = headers.get("traceparent").and_then(|v| v.to_str().ok()) {
        if let Some(t) = tp.split('-').nth(1).filter(|t| t.len() == 32) {
            return t.to_string();
        }
    }
    uuid::Uuid::new_v4().simple().to_string()
}
