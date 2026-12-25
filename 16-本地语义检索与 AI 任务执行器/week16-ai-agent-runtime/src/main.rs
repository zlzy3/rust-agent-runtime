use std::sync::Arc;
use week16_ai_agent_runtime::graph::TaskSpec;
use week16_ai_agent_runtime::model::MockProvider;
use week16_ai_agent_runtime::runtime::{FailPoint, Runtime, RuntimeError};
use week16_ai_agent_runtime::store::TaskState;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let provider = Arc::new(MockProvider);

    let mut crashing = Runtime::open(
        directory.path(),
        provider.clone(),
        2,
        Some(FailPoint::AfterClaim),
    )?;

    crashing.submit(TaskSpec {
        id: "task-rust".to_owned(),
        query: "rust async".to_owned(),
        dependencies: vec![],
    })?;
    crashing.submit(TaskSpec {
        id: "task-recovery".to_owned(),
        query: "sqlite recovery".to_owned(),
        dependencies: vec!["task-rust".to_owned()],
    })?;

    assert!(matches!(
        crashing.run_all().await,
        Err(RuntimeError::CrashSimulated)
    ));
    drop(crashing);

    let mut recovered = Runtime::open(directory.path(), provider, 2, None)?;
    let results = recovered.run_all().await?;
    assert_eq!(results.len(), 2);
    assert!(
        results
            .iter()
            .all(|result| { result.context.len() == 2 && result.tool_results.len() == 2 })
    );
    assert!(
        recovered
            .records()?
            .iter()
            .all(|record| record.state == TaskState::Succeeded)
    );

    let repeated = recovered.run_all().await?;
    assert_eq!(repeated.len(), 0);
    recovered.audit().verify()?;
    assert_eq!(recovered.audit().len(), 8);

    println!("恢复执行结果：{}", serde_json::to_string_pretty(&results)?);
    println!("重复执行结果数：{}", repeated.len());
    println!("审计事件数：{}", recovered.audit().len());
    println!("崩溃恢复、幂等完成和审计验证全部通过");
    Ok(())
}
