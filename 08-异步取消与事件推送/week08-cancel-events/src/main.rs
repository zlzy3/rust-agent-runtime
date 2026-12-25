mod api;
mod model;
// 本周 API 只使用内存仓库；JSONL 仓库与行级错误变体供后续章节和单元测试使用。
#[allow(dead_code)]
mod store;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let concurrency = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "2".to_string())
        .parse::<usize>()?;

    let timeout_ms = std::env::args()
        .nth(2)
        .unwrap_or_else(|| "100".to_string())
        .parse::<u64>()?;

    if concurrency == 0 || timeout_ms == 0 {
        return Err("并发数与超时必须大于 0".into());
    }

    let (app, control) = api::router(concurrency, timeout_ms);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:3000").await?;
    let shutdown = control.clone();

    println!("任务 API 已启动：http://127.0.0.1:3000");

    let result = axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = tokio::signal::ctrl_c().await;
            shutdown.begin_shutdown();
        })
        .await;

    // 即使 serve 返回错误，也统一取消并等待后台任务。
    control.begin_shutdown();
    control.wait_for_tasks().await;

    result?;
    Ok(())
}
