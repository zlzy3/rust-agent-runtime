use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use week15_model_provider_cli::{
    Agent, AgentConfig, HttpProvider, MockEvent, MockProvider, RecordingProvider, ReplayProvider,
    load_journal, save_journal,
};

const PROMPT: &str = "请检索 Rust async 的学习资料";
const VALID_TOOL: &str =
    r#"{"action":"call_tool","name":"search","arguments":{"query":"Rust async","limit":3}}"#;

fn config() -> AgentConfig {
    AgentConfig {
        timeout: Duration::from_millis(20),
        max_provider_calls: 4,
        max_retries: 2,
        base_delay: Duration::from_millis(1),
        max_delay: Duration::from_millis(5),
        max_output_chars: 2_000,
        max_message_chars: 500,
    }
}

async fn demo() -> Result<(), Box<dyn std::error::Error>> {
    let journal = Arc::new(Mutex::new(Vec::new()));
    let mock = MockProvider::new(vec![
        MockEvent::Unavailable,
        MockEvent::Text(VALID_TOOL.to_owned()),
    ]);
    let recording = RecordingProvider::new(mock, journal.clone());
    let agent = Agent::new(Arc::new(recording), config())?;

    let recorded = agent.run(PROMPT).await?;
    save_journal("week15-demo-journal.json", &journal.lock().await)?;

    let replay = ReplayProvider::new(load_journal("week15-demo-journal.json")?);
    let replay_handle = replay.clone();
    let replay_agent = Agent::new(Arc::new(replay), config())?;
    let replayed = replay_agent.run(PROMPT).await?;

    assert_eq!(recorded, replayed);
    assert_eq!(replay_handle.remaining().await, 0);
    assert_eq!(recorded.provider_calls, 2);
    assert_eq!(recorded.retries, 1);

    println!("记录结果：{recorded:#?}");
    println!("回放结果：{replayed:#?}");
    println!("回放校验通过：动作、调用次数和重试次数一致");
    Ok(())
}

async fn replay() -> Result<(), Box<dyn std::error::Error>> {
    let provider = ReplayProvider::new(load_journal("week15-demo-journal.json")?);
    let agent = Agent::new(Arc::new(provider), config())?;
    let report = agent.run(PROMPT).await?;
    println!("{report:#?}");
    Ok(())
}

async fn live(prompt: &str) -> Result<(), Box<dyn std::error::Error>> {
    let provider = HttpProvider::new(
        std::env::var("MODEL_BASE_URL")?,
        std::env::var("MODEL_API_KEY")?,
        std::env::var("MODEL_NAME")?,
    );
    let journal = Arc::new(Mutex::new(Vec::new()));
    let recording = RecordingProvider::new(provider, journal.clone());
    let agent = Agent::new(Arc::new(recording), config())?;

    let result = agent.run(prompt).await;
    save_journal("week15-live-journal.json", &journal.lock().await)?;
    println!("{:#?}", result?);
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();

    match args.get(1).map(String::as_str).unwrap_or("demo") {
        "demo" => demo().await?,
        "replay" => replay().await?,
        "live" => {
            let prompt = args.get(2).expect("live 需要 prompt");
            live(prompt).await?;
        }
        _ => eprintln!("用法：demo | replay | live <prompt>"),
    }

    Ok(())
}
