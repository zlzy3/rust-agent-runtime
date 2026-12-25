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

    if concurrency == 0 {
        return Err("后台并发数必须大于 0".into());
    }

    let app = api::router(concurrency);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:3000").await?;

    println!("任务 API 已启动：http://127.0.0.1:3000");
    axum::serve(listener, app).await?;

    Ok(())
}
