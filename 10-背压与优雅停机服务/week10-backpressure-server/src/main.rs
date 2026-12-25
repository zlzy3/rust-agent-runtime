mod api;
mod service;

use service::{ServiceConfig, ShutdownReport, SubmitMode};
use std::time::{Duration, Instant};
use tokio::task::JoinSet;

fn config() -> ServiceConfig {
    ServiceConfig {
        workers: 2,
        queue_capacity: 4,
        drain_timeout: Duration::from_millis(500),
        force_timeout: Duration::from_millis(100),
    }
}

#[derive(Debug)]
struct LoadReport {
    mode: &'static str,
    submitted: u64,
    elapsed_ms: u128,
    shutdown: ShutdownReport,
}

async fn run_load(mode: SubmitMode) -> Result<LoadReport, Box<dyn std::error::Error>> {
    let (service, runner) = service::start(config())?;
    let started = Instant::now();
    let mut submitters = JoinSet::new();
    let submitted = 12;

    for index in 0..submitted {
        let service = service.clone();

        submitters.spawn(async move {
            service
                .submit(Duration::from_millis(20), index % 5 == 0, mode)
                .await
        });
    }

    while let Some(result) = submitters.join_next().await {
        // JoinError 或 SubmitError 都保留在指标中，不把拒绝伪装成完成。
        let _ = result?;
    }

    let shutdown = runner.shutdown().await;
    let mode_name = match mode {
        SubmitMode::Reject => "reject",
        SubmitMode::Backpressure => "backpressure",
    };

    Ok(LoadReport {
        mode: mode_name,
        submitted,
        elapsed_ms: started.elapsed().as_millis(),
        shutdown,
    })
}

fn print_report(report: &LoadReport) {
    let metrics = report.shutdown.metrics;
    let finished = metrics.completed + metrics.failed;
    let throughput = if report.elapsed_ms == 0 {
        0.0
    } else {
        finished as f64 * 1_000.0 / report.elapsed_ms as f64
    };

    println!("=== {} ===", report.mode);
    println!("submitted={}", report.submitted);
    println!("accepted={}", metrics.accepted);
    println!("rejected={}", metrics.rejected);
    println!("completed={}", metrics.completed);
    println!("failed={}", metrics.failed);
    println!("cancelled={}", metrics.cancelled);
    println!("max_queue={}", metrics.max_queue);
    println!("elapsed_ms={}", report.elapsed_ms);
    println!("submit_wait_micros={}", metrics.submit_wait_micros);
    println!("finished_throughput_per_sec={throughput:.2}");
    println!("forced={}", report.shutdown.forced);
    println!("force_expired={}", report.shutdown.force_expired);

    assert_eq!(report.submitted, metrics.accepted + metrics.rejected);
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let command = std::env::args().nth(1).unwrap_or_else(|| "load".to_owned());

    match command.as_str() {
        "load" => {
            let reject = run_load(SubmitMode::Reject).await?;
            print_report(&reject);

            let backpressure = run_load(SubmitMode::Backpressure).await?;
            print_report(&backpressure);
        }
        "serve" => {
            let (service, runner) = service::start(config())?;
            let listener = tokio::net::TcpListener::bind("127.0.0.1:3000").await?;
            println!("listening on http://127.0.0.1:3000");

            axum::serve(listener, api::router(service))
                .with_graceful_shutdown(async {
                    let _ = tokio::signal::ctrl_c().await;
                })
                .await?;

            let report = runner.shutdown().await;
            println!(
                "shutdown: forced={}, force_expired={}, queued_dropped={}",
                report.forced, report.force_expired, report.queued_dropped,
            );
        }
        _ => {
            eprintln!("用法：cargo run -- load 或 cargo run -- serve");
        }
    }

    Ok(())
}
