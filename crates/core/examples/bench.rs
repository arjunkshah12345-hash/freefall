use freefall_core::*;
use std::env;
use std::sync::{Arc, Mutex};
use std::time::Instant;

struct BenchDesktop {
    log: Mutex<Vec<String>>,
}

impl Desktop for BenchDesktop {
    fn snapshot(&self, want_image: bool) -> anyhow::Result<Snapshot> {
        Ok(Snapshot {
            app: "Notes".into(),
            window: "Bench".into(),
            screen: Rect { x: 0.0, y: 0.0, w: 1280.0, h: 800.0 },
            elements: vec![Element {
                id: 1,
                role: "button".into(),
                name: "Go".into(),
                value: None,
                rect: Rect { x: 100.0, y: 100.0, w: 80.0, h: 32.0 },
                enabled: true,
                focused: false,
            }],
            image: want_image.then(|| Image { jpeg: vec![0xFF, 0xD8, 0xFF, 0xD9], width: 1280, height: 800 }),
        })
    }

    fn perform(&self, action: &Action) -> anyhow::Result<()> {
        self.log.lock().unwrap().push(format!("{action:?}"));
        Ok(())
    }

    fn user_took_over(&self, _: Instant) -> bool {
        false
    }

    fn permissions(&self) -> Permissions {
        Permissions { accessibility: true, screen: true, notes: vec![] }
    }

    fn request_permissions(&self) {}
}

#[tokio::main]
async fn main() {
    let provider = match env::var("FREEFALL_PROVIDER").unwrap_or_else(|_| "openai".into()).to_lowercase().as_str() {
        "anthropic" => Provider::Anthropic,
        _ => Provider::Openai,
    };
    let cfg = Config {
        provider,
        base_url: env::var("FREEFALL_BASE_URL").unwrap_or_else(|_| "http://127.0.0.1:11434/v1".into()),
        api_key: env::var("FREEFALL_API_KEY").unwrap_or_default(),
        model: env::var("FREEFALL_MODEL").unwrap_or_else(|_| "llama3.2".into()),
        speed: match env::var("FREEFALL_SPEED").unwrap_or_else(|_| "fastest".into()).to_lowercase().as_str() {
            "careful" => Speed::Careful,
            "default" => Speed::Default,
            _ => Speed::Fastest,
        },
        confirm: false,
    };
    let (tx, mut rx) = Agent::spawn(Arc::new(BenchDesktop { log: Mutex::new(vec![]) }), cfg);
    tx.send(Command::Say { text: "Click the Go button, then done.".into() }).expect("send");
    while let Some(ev) = rx.recv().await {
        match ev {
            Event::Metrics { actions, elapsed_ms, first_action_ms } => {
                let first = first_action_ms.unwrap_or(elapsed_ms);
                let mins = (elapsed_ms as f64 / 60_000.0).max(1.0 / 60_000.0);
                println!("time-to-first-action: {first}ms");
                println!("actions/min: {:.1}", actions as f64 / mins);
            }
            Event::Done { summary } => {
                println!("done: {summary}");
                break;
            }
            Event::Stopped { reason } => {
                println!("stopped: {reason}");
                break;
            }
            Event::Error { message } => {
                println!("error: {message}");
                break;
            }
            Event::Ask { question } => {
                println!("ask: {question}");
                break;
            }
            _ => {}
        }
    }
}
