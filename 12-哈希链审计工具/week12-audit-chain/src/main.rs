mod audit;

use audit::{AuditLog, ChainHead, replay, verify_chain, verify_records};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let command = args.get(1).map(String::as_str).unwrap_or("verify");
    let log = AuditLog::new("week12-audit.jsonl");

    match command {
        "append" => {
            let actor = args.get(2).expect("缺少 actor");
            let action = args.get(3).expect("缺少 action");
            let task_id = args.get(4).expect("缺少 task_id");
            let payload = args.get(5).expect("缺少 payload");
            let record = log.append(actor, action, task_id, payload)?;
            println!("已追加 sequence={} hash={}", record.sequence, record.hash);
        }
        "verify" => {
            let records = log.read_verified()?;
            let head = ChainHead::from_records(&records);
            println!("验证通过：{} 条记录，head={}", records.len(), head.hash);
        }
        "replay" => {
            let records = log.read_verified()?;
            for task in replay(&records)? {
                println!("{} => {:?}", task.task_id, task.operations);
            }
        }
        "demo" => run_demo()?,
        _ => {
            eprintln!("用法：append <actor> <action> <task_id> <payload>");
            eprintln!("      verify | replay | demo");
        }
    }

    Ok(())
}

fn run_demo() -> Result<(), Box<dyn std::error::Error>> {
    let path = "week12-demo.jsonl";
    let head_path = "week12-demo.jsonl.head";

    for file in [path, head_path] {
        if std::path::Path::new(file).exists() {
            std::fs::remove_file(file)?;
        }
    }

    let log = AuditLog::new(path);
    log.append("alice", "task.created", "task-001", "created")?;
    log.append("bob", "task.started", "task-001", "running")?;
    log.append("alice", "task.finished", "task-001", "succeeded")?;

    let original = log.read_verified()?;
    println!("原始链验证通过：{} 条", original.len());

    let mut modified = original.clone();
    modified[1].action = "task.deleted".to_owned();
    println!("修改第二条：{}", verify_records(&modified).unwrap_err());

    // 后续删除、调换和截断继续使用 original。
    let mut deleted = original.clone();
    deleted.remove(1);
    println!("删除第二条：{}", verify_records(&deleted).unwrap_err());

    let mut swapped = original.clone();
    swapped.swap(1, 2);
    println!("调换后两条：{}", verify_records(&swapped).unwrap_err());

    let saved_head = ChainHead::from_records(&original);
    let truncated = original[..original.len() - 1].to_vec();

    // 只看剩余记录，它们仍然合法。
    verify_records(&truncated)?;
    println!(
        "删除最后一条并检查 head：{}",
        verify_chain(&truncated, Some(&saved_head)).unwrap_err(),
    );

    Ok(())
}
