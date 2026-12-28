//! Biner `keiko-gateway`.

use std::net::SocketAddr;

use keiko_gateway::config::Config;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let old = keiko_gateway::config::old_names_in_use(|k| std::env::var(k).ok());
    if !old.is_empty() {
        let list = old.iter().map(|(o, n)| format!("{o} -> {n}")).collect::<Vec<_>>().join(", ");
        anyhow::bail!("these variables were renamed and are no longer read: {list}. Rename them in .env (see docs/DEPLOY.md) and start again");
    }
    let cfg = Config::from_env();
    let tel = keiko_gateway::telemetry::init(&cfg);
    for w in cfg.insecure_defaults() {
        tracing::warn!(variable = w, "nilai default tidak aman; ganti sebelum produksi");
    }
    let bind = cfg.bind.clone();
    let (state, log_task) = keiko_gateway::build_state(cfg, tel.prometheus.clone()).await?;
    keiko_gateway::spawn_background(state.clone());
    let app = keiko_gateway::build_router(state.clone());
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    tracing::info!(%bind, "Keiko gateway berjalan");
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
