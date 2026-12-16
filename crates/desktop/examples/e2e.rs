//! Runs one instruction through the real agent and the real OS layer, then exits.
//! It controls this computer. CI uses it in a virtual display; see .github/e2e.sh.
//!   cargo run -p freefall-desktop --example e2e -- <base_url> <model> <instruction>
use freefall_core::{Agent, Command, Config, Event};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [base_url, model, text] = args.as_slice() else { anyhow::bail!("usage: e2e <base_url> <model> <instruction>") };
    let limit = std::env::var("E2E_SECONDS").ok().and_then(|s| s.parse().ok()).unwrap_or(60);
    let cfg = Config { base_url: base_url.clone(), model: model.clone(), ..Config::default() };
    let (tx, mut rx) = Agent::spawn(freefall_desktop::native()?, cfg);
    tx.send(Command::Say { text: text.clone() })?;
    let run = async {
        while let Some(ev) = rx.recv().await {
            println!("{}", serde_json::to_string(&ev)?);
            match ev {
                Event::Done { .. } => return Ok(()),
                Event::Approval { reason, .. } => anyhow::bail!("needs approval: {reason}"),
                Event::Stopped { reason } => anyhow::bail!("stopped: {reason}"),
                Event::Error { message } => anyhow::bail!("{message}"),
                _ => {}
            }
        }
        anyhow::bail!("agent ended")
    };
    tokio::time::timeout(std::time::Duration::from_secs(limit), run).await?
}
