mod client;
mod mock;

use std::sync::Arc;
use std::time::Duration;

use client::{ModelApi, ResilienceConfig, ResilientClient};
use mock::{MockModelApi, MockResponse};

fn config() -> ResilienceConfig {
    ResilienceConfig {
        bucket_capacity: 2,
        refill_per_second: 1,
        timeout: Duration::from_millis(30),
        window: Duration::from_millis(100),
        failure_threshold: 3,
        open_duration: Duration::from_millis(40),
    }
}

fn circuit_config() -> ResilienceConfig {
    ResilienceConfig {
        bucket_capacity: 10,
        refill_per_second: 100,
        ..config()
    }
}

async fn rate_limit_demo() {
    let api: Arc<dyn ModelApi> = Arc::new(MockModelApi::new(vec![MockResponse::Success]));
    let client = ResilientClient::new(api, config()).unwrap();

    println!("=== 限流演示 ===");

    for index in 1..=3 {
        match client.call("hello").await {
            Ok(text) => println!("第 {index} 次成功：{text}"),
            Err(error) => println!("第 {index} 次被拒绝：{error}"),
        }
    }
}

#[tokio::main]
async fn main() {
    rate_limit_demo().await;

    let api = Arc::new(MockModelApi::new(vec![
        MockResponse::Unavailable,
        MockResponse::Unavailable,
        MockResponse::Unavailable,
        MockResponse::Success,
    ]));

    let client = ResilientClient::new(api.clone(), circuit_config()).unwrap();

    println!("=== 熔断演示 ===");

    for _ in 0..3 {
        let _ = client.call("test").await;
    }

    println!("连续失败后：{:?}", client.status().await);

    match client.call("too-early").await {
        Err(error) => println!("打开期间调用：{error}"),
        Ok(text) => println!("意外成功：{text}"),
    }

    println!("打开期间真实下游调用次数：{}", api.calls());

    tokio::time::sleep(Duration::from_millis(50)).await;

    match client.call("probe").await {
        Ok(text) => println!("半开探测成功：{text}"),
        Err(error) => println!("半开探测失败：{error}"),
    }

    println!("恢复后状态：{:?}", client.status().await);
}
