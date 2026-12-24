//! Biner `ninerouter-gateway`.

use std::net::SocketAddr;

use nr_gateway::config::Config;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cfg = Config::from_env();
    let tel = nr_gateway::telemetry::init(&cfg);
    for w in cfg.insecure_defaults() {
        tracing::warn!(variable = w, "nilai default tidak aman; ganti sebelum produksi");
    }
    let bind = cfg.bind.clone();
    let (state, log_task) = nr_gateway::build_state(cfg, tel.prometheus.clone()).await?;
    nr_gateway::spawn_background(state.clone());
    let app = nr_gateway::build_router(state.clone());
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    tracing::info!(%bind, "9router-rs gateway berjalan");
    axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    drop(state);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), log_task).await;
    tel.shutdown();
    Ok(())
}
