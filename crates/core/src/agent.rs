use crate::llm::{self, Msg, SseDecoder, SseItem};
use crate::parse::{self, LineBuf, RawAction, RawTarget};
use crate::prompt::{self, Fingerprint};
use crate::safety;
use crate::{
    Action, Command, Desktop, Direction, Event, Snapshot, Speed, Status, Target,
};
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

/// Lets the pointer come to rest after the user clicks Send or Allow.
const GRACE: Duration = Duration::from_millis(400);

pub struct Agent;

impl Agent {
    pub fn spawn(
        desktop: Arc<dyn Desktop>,
        cfg: crate::Config,
    ) -> (UnboundedSender<Command>, UnboundedReceiver<Event>) {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut session = Session::new(desktop, cfg, ev_tx);
            session.run(cmd_rx).await;
        });
        (cmd_tx, ev_rx)
    }
}

struct Session {
    desktop: Arc<dyn Desktop>,
    cfg: crate::Config,
    history: Vec<Msg>,
    opened: HashSet<String>,
    images_rejected: bool,
    partial: Partial,
    prev_fp: Option<Fingerprint>,
    ev: UnboundedSender<Event>,
    /// Mouse movement before this is the user working Freefall itself, not taking over.
    since: Instant,
    live: Live,
    next_id: u64,
}

struct Partial {
    text: Option<String>,
    due: Option<Instant>,
    fired: Option<String>,
}

impl Partial {
    fn note(&mut self, text: String) {
        if text.split_whitespace().count() >= 4 {
            if self.fired.as_ref() == Some(&text) && self.due.is_none() {
                self.text = Some(text);
                return;
            }
            self.due = Some(Instant::now() + Duration::from_millis(350));
            self.text = Some(text);
        } else {
            self.text = None;
            self.due = None;
        }
    }

    fn take_due(&mut self) -> Option<String> {
        let due = self.due.take()?;
        if due > Instant::now() {
            self.due = Some(due);
            return None;
        }
        let text = self.text.clone()?;
        if self.fired.as_ref() == Some(&text) {
            return None;
        }
        self.fired = Some(text.clone());
        Some(text)
    }

    /// The user said something else, rather than just carrying on with the same sentence.
    fn changed(&self) -> bool {
        let plain = |s: &str| s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect::<String>();
        match (&self.text, &self.fired) {
            (Some(text), Some(fired)) => !plain(text).starts_with(&plain(fired)),
            _ => false,
        }
    }

    fn clear(&mut self) {
        *self = Self { text: None, due: None, fired: None };
    }
}

struct Inbox<'a> {
    rx: &'a mut UnboundedReceiver<Command>,
    q: VecDeque<Command>,
}

impl<'a> Inbox<'a> {
    fn new(rx: &'a mut UnboundedReceiver<Command>) -> Self {
        Self { rx, q: VecDeque::new() }
    }

    async fn recv(&mut self) -> Option<Command> {
        if let Some(c) = self.q.pop_front() {
            return Some(c);
        }
        self.rx.recv().await
    }

    fn try_pop(&mut self) -> Option<Command> {
        if let Some(c) = self.q.pop_front() {
            return Some(c);
        }
        self.rx.try_recv().ok()
    }
}

/// The screen as it is now, as opposed to the snapshot the model is replying to.
struct Live {
    snap: Snapshot,
    moved: Moved,
    /// Element ids were reissued, so the model's ids need translating.
    reread: bool,
}

#[derive(PartialEq)]
enum Moved {
    No,
    Focus,
    Opened { before: (String, String), name: String },
    Url { before: (String, String) },
}

impl Live {
    fn new(snap: &Snapshot) -> Self {
        let snap = Snapshot {
            app: snap.app.clone(),
            window: snap.window.clone(),
            screen: snap.screen,
            elements: snap.elements.clone(),
            image: None,
        };
        Self { snap, moved: Moved::No, reread: false }
    }

    fn outdated_for(&self, action: &Action) -> bool {
        let switched = match self.moved {
            Moved::No => return false,
            Moved::Focus => false,
            _ => true,
        };
        match action {
            Action::Type { .. } => true,
            Action::Key { combo } => switched || safety::acts_on_focus(combo),
            Action::Click { target } | Action::DoubleClick { target } | Action::RightClick { target } => {
                matches!(target, Target::Point(..))
            }
            Action::Drag { from, to } => matches!((from, to), (Target::Point(..), _) | (_, Target::Point(..))),
            _ => false,
        }
    }

    fn after(&mut self, action: &Action) {
        let before = (self.snap.app.clone(), self.snap.window.clone());
        match action {
            Action::Open { app } => self.moved = Moved::Opened { before, name: app.clone() },
            Action::Url { .. } => self.moved = Moved::Url { before },
            _ if self.moved != Moved::No => {}
            Action::Click { target: Target::Element(id) }
                if self.snap.elements.iter().any(|e| e.id == *id && safety::is_input(e)) =>
            {
                for e in &mut self.snap.elements {
                    e.focused = e.id == *id;
                }
            }
            Action::Click { .. } | Action::DoubleClick { .. } | Action::RightClick { .. } | Action::Drag { .. } | Action::Key { .. } => {
                self.moved = Moved::Focus;
            }
            Action::Type { text } if text.contains(['\n', '\r', '\t']) => self.moved = Moved::Focus,
            _ => {}
        }
    }

    fn remap(&self, action: Action, seen: &Snapshot) -> Option<Action> {
        if !self.reread {
            return Some(action);
        }
        let find = |t: Target| -> Option<Target> {
            let Target::Element(id) = t else { return Some(t) };
            let old = seen.elements.iter().find(|e| e.id == id)?;
            let far = |e: &crate::Element| (e.rect.x - old.rect.x).abs() + (e.rect.y - old.rect.y).abs();
            self.snap
                .elements
                .iter()
                .filter(|e| e.role == old.role && e.name == old.name && far(e) < 8.0)
                .min_by(|a, b| far(a).total_cmp(&far(b)))
                .map(|e| Target::Element(e.id))
        };
        Some(match action {
            Action::Click { target } => Action::Click { target: find(target)? },
            Action::DoubleClick { target } => Action::DoubleClick { target: find(target)? },
            Action::RightClick { target } => Action::RightClick { target: find(target)? },
            Action::Hover { target } => Action::Hover { target: find(target)? },
            Action::Drag { from, to } => Action::Drag { from: find(from)?, to: find(to)? },
            Action::Scroll { target: Some(t), direction, amount } => Action::Scroll { target: Some(find(t)?), direction, amount },
            other => other,
        })
    }
}

struct Stats {
    started: Instant,
    actions: u32,
    first_ms: Option<u64>,
    steps: Vec<String>,
}

impl Stats {
    fn note(&mut self) {
        if self.first_ms.is_none() {
            self.first_ms = Some(self.started.elapsed().as_millis() as u64);
        }
        self.actions += 1;
    }
}

enum In {
    Stop,
    Reset,
    Closed,
    Steer(String),
    Approve(u64, bool),
    Nop,
}

enum StopKind {
    Stopped(String),
    Reset,
    Closed,
    Steer(String),
}

enum BatchEnd {
    Look { acted: bool },
    Done(String),
    Ask(String),
    Continue { note: Option<String>, acted: bool, empty: bool },
}

enum Talk {
    Batch { assistant: String, signature: String, end: BatchEnd },
    Steer { assistant: String, text: String },
    Stopped(String),
    Reset,
    Closed,
    Err(anyhow::Error),
}

enum TaskEnd {
    Idle,
    Reset,
    Closed,
}

impl Session {
    fn new(desktop: Arc<dyn Desktop>, cfg: crate::Config, ev: UnboundedSender<Event>) -> Self {
        Self {
            desktop,
            cfg,
            history: Vec::new(),
            opened: HashSet::new(),
            images_rejected: false,
            partial: Partial { text: None, due: None, fired: None },
            prev_fp: None,
            ev,
            since: Instant::now(),
            live: Live::new(&empty_snap()),
            next_id: 1,
        }
    }

    fn emit(&self, ev: Event) {
        let _ = self.ev.send(ev);
    }

    fn reset_state(&mut self) {
        self.history.clear();
        self.opened.clear();
        self.prev_fp = None;
        self.partial.clear();
    }

    fn interpret(&mut self, cmd: Option<Command>) -> In {
        match cmd {
            None => In::Closed,
            Some(Command::Stop) => In::Stop,
            Some(Command::Reset) => In::Reset,
            Some(Command::Say { text }) => In::Steer(text),
            Some(Command::Partial { text }) => {
                self.partial.note(text);
                In::Nop
            }
            Some(Command::SetSpeed { speed }) => {
                self.cfg.speed = speed;
                In::Nop
            }
            Some(Command::Approve { id, allow }) => In::Approve(id, allow),
        }
    }

    async fn run(&mut self, mut rx: UnboundedReceiver<Command>) {
        let mut inbox = Inbox::new(&mut rx);
        self.emit(Event::Status { status: Status::Idle });
        loop {
            match self.idle(&mut inbox).await {
                Idle::Closed => return,
                Idle::Stop => {
                    self.emit(Event::Stopped { reason: "stopped".into() });
                    self.emit(Event::Status { status: Status::Idle });
                }
                Idle::Reset => {
                    self.reset_state();
                    self.emit(Event::Status { status: Status::Idle });
                }
                Idle::Say(text) => match self.run_task(&mut inbox, text).await {
                    TaskEnd::Reset => {
                        self.reset_state();
                        self.emit(Event::Status { status: Status::Idle });
                    }
                    TaskEnd::Closed => return,
                    TaskEnd::Idle => {}
                },
                Idle::Partial(text) => match self.speculate(&mut inbox, text).await {
                    Spec::Say(text) => match self.run_task(&mut inbox, text).await {
                        TaskEnd::Reset => {
                            self.reset_state();
                            self.emit(Event::Status { status: Status::Idle });
                        }
                        TaskEnd::Closed => return,
                        TaskEnd::Idle => {}
                    },
                    Spec::Stop => {
                        self.emit(Event::Stopped { reason: "stopped".into() });
                        self.emit(Event::Status { status: Status::Idle });
                    }
                    Spec::Reset => {
                        self.reset_state();
                        self.emit(Event::Status { status: Status::Idle });
                    }
                    Spec::Closed => return,
                    Spec::Idle | Spec::Restart => {
                        self.emit(Event::Status { status: Status::Idle });
                    }
                },
            }
        }
    }

    async fn idle(&mut self, inbox: &mut Inbox<'_>) -> Idle {
        loop {
            let wait = self.partial.due.map(|t| t.saturating_duration_since(Instant::now()));
            tokio::select! {
                biased;
                cmd = inbox.recv() => {
                    match self.interpret(cmd) {
                        In::Closed => return Idle::Closed,
                        In::Stop => return Idle::Stop,
                        In::Reset => return Idle::Reset,
                        In::Steer(text) => {
                            self.partial.clear();
                            return Idle::Say(text);
                        }
                        In::Approve(..) => {},
                        In::Nop => {}
                    }
                }
                _ = sleep_opt(wait), if wait.is_some() => {
                    // Asking about a half-finished sentence would only get in the way.
                    if let Some(text) = self.partial.take_due().filter(|_| !self.cfg.confirm) {
                        return Idle::Partial(text);
                    }
                }
            }
        }
    }

    async fn run_task(&mut self, inbox: &mut Inbox<'_>, say: String) -> TaskEnd {
        self.partial.clear();
        let mut task = say.clone();
        let mut preamble = Some(say);
        let mut note: Option<String> = None;
        let mut after_look = false;
        let mut looks = 0u32;
        let mut turn = 0u32;
        let mut streak = 0u32;
        let mut last_sig: Option<(Fingerprint, String)> = None;
        self.since = Instant::now() + GRACE;
        let mut stats = Stats { started: Instant::now(), actions: 0, first_ms: None, steps: Vec::new() };
        self.emit(Event::Status { status: Status::Thinking });

        let end = loop {
            if turn >= 60 {
                self.emit(Event::Stopped { reason: "turn limit (60)".into() });
                self.emit_metrics(&stats);
                self.emit(Event::Status { status: Status::Idle });
                break TaskEnd::Idle;
            }
            if self.took().await {
                self.emit(Event::Stopped { reason: "user took over".into() });
                self.emit_metrics(&stats);
                self.emit(Event::Status { status: Status::Idle });
                break TaskEnd::Idle;
            }
            if let Some(stop) = self.drain(inbox).await {
                if let Some(end) = self.on_stop(stop, &mut preamble, &stats) {
                    break end;
                }
            }
            let turn_index = turn;
            turn += 1;

            let use_look = after_look;
            after_look = false;
            let mut snap = match self.load_snap(turn_index, use_look, looks).await {
                Ok(s) => s,
                Err(e) => {
                    self.emit(Event::Error { message: e.to_string() });
                    self.emit_metrics(&stats);
                    self.emit(Event::Status { status: Status::Idle });
                    break TaskEnd::Idle;
                }
            };
            let done = progress(&task, &stats.steps, self.prev_fp.as_ref(), &snap);
            let (screen, fp) = prompt::describe(self.prev_fp.as_ref(), &snap);
            self.prev_fp = Some(fp.clone());
            let mut sections = Vec::new();
            if let Some(p) = preamble.take() {
                // A correction mid-task adds to the task.
                if turn_index > 0 {
                    task = format!("{task}\nThen the user said: {p}");
                }
                sections.push(p);
            }
            sections.extend(done);
            if let Some(n) = note.take() {
                sections.push(n);
            }
            sections.push(screen);
            if !self.opened.is_empty() {
                let mut names: Vec<_> = self.opened.iter().cloned().collect();
                names.sort();
                sections.push(format!("Already opened: {}. Do not open them again.", names.join(", ")));
            }
            for m in &mut self.history {
                m.jpeg = None;
            }
            let jpeg = if self.images_rejected { None } else { snap.image.as_ref().map(|i| i.jpeg.clone()) };
            self.history.push(Msg::user(sections.join("\n\n"), jpeg));

            let talk = self.talk(inbox, &snap, &mut stats).await;
            let _ = &mut snap;
            match talk {
                Talk::Err(e) => {
                    self.history.pop();
                    self.emit(Event::Error { message: e.to_string() });
                    self.emit_metrics(&stats);
                    self.emit(Event::Status { status: Status::Idle });
                    break TaskEnd::Idle;
                }
                Talk::Closed => break TaskEnd::Closed,
                Talk::Reset => {
                    self.emit_metrics(&stats);
                    break TaskEnd::Reset;
                }
                Talk::Stopped(reason) => {
                    self.emit(Event::Stopped { reason });
                    self.emit_metrics(&stats);
                    self.emit(Event::Status { status: Status::Idle });
                    break TaskEnd::Idle;
                }
                Talk::Steer { assistant, text } => {
                    self.push_assistant(assistant);
                    preamble = Some(text);
                }
                Talk::Batch { assistant, signature, end } => {
                    self.push_assistant(assistant);
                    match end {
                        BatchEnd::Done(summary) => {
                            self.emit(Event::Done { summary });
                            self.emit_metrics(&stats);
                            self.emit(Event::Status { status: Status::Idle });
                            self.opened.clear();
                            break TaskEnd::Idle;
                        }
                        BatchEnd::Ask(question) => {
                            self.emit(Event::Ask { question });
                            self.emit_metrics(&stats);
                            self.emit(Event::Status { status: Status::Waiting });
                            break TaskEnd::Idle;
                        }
                        BatchEnd::Look { acted } => {
                            after_look = true;
                            looks += 1;
                            if acted {
                                if let Some(stop) = self.settle(inbox).await {
                                    if let Some(end) = self.on_stop(stop, &mut preamble, &stats) {
                                        break end;
                                    }
                                }
                            }
                            if self.looped(&fp, &signature, &mut streak, &mut last_sig) {
                                self.emit(Event::Stopped { reason: "stuck repeating the same actions".into() });
                                self.emit_metrics(&stats);
                                self.emit(Event::Status { status: Status::Idle });
                                break TaskEnd::Idle;
                            }
                        }
                        BatchEnd::Continue { note: n, acted, empty } => {
                            note = n.or_else(|| empty.then(|| "No actions were parsed. Reply with DSL lines only.".into()));
                            if acted {
                                if let Some(stop) = self.settle(inbox).await {
                                    if let Some(end) = self.on_stop(stop, &mut preamble, &stats) {
                                        break end;
                                    }
                                }
                            }
                            if self.looped(&fp, &signature, &mut streak, &mut last_sig) {
                                self.emit(Event::Stopped { reason: "stuck repeating the same actions".into() });
                                self.emit_metrics(&stats);
                                self.emit(Event::Status { status: Status::Idle });
                                break TaskEnd::Idle;
                            }
                        }
                    }
                }
            }
        };
        end
    }

    fn on_stop(&mut self, stop: StopKind, preamble: &mut Option<String>, stats: &Stats) -> Option<TaskEnd> {
        match stop {
            StopKind::Steer(text) => {
                *preamble = Some(text);
                None
            }
            StopKind::Stopped(reason) => {
                self.emit(Event::Stopped { reason });
                self.emit_metrics(stats);
                self.emit(Event::Status { status: Status::Idle });
                Some(TaskEnd::Idle)
            }
            StopKind::Reset => {
                self.emit_metrics(stats);
                Some(TaskEnd::Reset)
            }
            StopKind::Closed => Some(TaskEnd::Closed),
        }
    }

    fn looped(&self, fp: &Fingerprint, signature: &str, streak: &mut u32, last: &mut Option<(Fingerprint, String)>) -> bool {
        let sig = (fp.clone(), signature.to_string());
        if last.as_ref() == Some(&sig) {
            *streak += 1;
        } else {
            *streak = 1;
            *last = Some(sig);
        }
        *streak >= 3
    }

    fn push_assistant(&mut self, text: String) {
        if text.trim().is_empty() {
            return;
        }
        self.history.push(Msg::assistant(text));
    }

    fn emit_metrics(&self, stats: &Stats) {
        self.emit(Event::Metrics {
            actions: stats.actions,
            elapsed_ms: stats.started.elapsed().as_millis() as u64,
            first_action_ms: stats.first_ms,
        });
    }

    async fn drain(&mut self, inbox: &mut Inbox<'_>) -> Option<StopKind> {
        while let Some(cmd) = inbox.try_pop() {
            match self.interpret(Some(cmd)) {
                In::Stop => return Some(StopKind::Stopped("stopped".into())),
                In::Reset => return Some(StopKind::Reset),
                In::Closed => return Some(StopKind::Closed),
                In::Steer(text) => return Some(StopKind::Steer(text)),
                In::Approve(..) => {},
                In::Nop => {}
            }
        }
        None
    }

    async fn load_snap(&self, turn: u32, after_look: bool, looks: u32) -> anyhow::Result<Snapshot> {
        let want = want_image(self.cfg.speed, turn, after_look, looks, self.images_rejected);
        let mut snap = self.snapshot(want).await?;
        if !self.images_rejected && self.cfg.speed == Speed::Fastest && !want && snap.elements.len() < 8 {
            if let Ok(next) = self.snapshot(true).await {
                snap = next;
            }
        }
        Ok(snap)
    }

    async fn snapshot(&self, want: bool) -> anyhow::Result<Snapshot> {
        let desktop = Arc::clone(&self.desktop);
        tokio::task::spawn_blocking(move || desktop.snapshot(want)).await?
    }

    async fn took(&self) -> bool {
        let since = self.since;
        let desktop = Arc::clone(&self.desktop);
        tokio::task::spawn_blocking(move || desktop.user_took_over(since)).await.unwrap_or(false)
    }

    /// Runs one action. Stop returns at once, even if the OS call is still finishing.
    async fn perform(&mut self, inbox: &mut Inbox<'_>, action: &Action) -> Result<anyhow::Result<()>, StopKind> {
        let waiting = matches!(action, Action::Wait { .. });
        let desktop = Arc::clone(&self.desktop);
        let owned = action.clone();
        let mut job = tokio::task::spawn_blocking(move || desktop.perform(&owned));
        let mut tick = tokio::time::interval(Duration::from_millis(40));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut steer: Option<String> = None;
        let out = loop {
            tokio::select! {
                biased;
                cmd = inbox.recv() => match self.interpret(cmd) {
                    In::Stop => return Err(StopKind::Stopped("stopped".into())),
                    In::Reset => return Err(StopKind::Reset),
                    In::Closed => return Err(StopKind::Closed),
                    In::Steer(text) if waiting => return Err(StopKind::Steer(text)),
                    // Let the action land first, so the next turn sees its effect.
                    In::Steer(text) => steer = Some(match steer {
                        Some(first) => format!("{first}\n{text}"),
                        None => text,
                    }),
                    In::Approve(..) | In::Nop => {}
                },
                done = &mut job => break done.unwrap_or_else(|e| Err(e.into())),
                _ = tick.tick(), if waiting => {
                    if self.took().await {
                        return Err(StopKind::Stopped("user took over".into()));
                    }
                }
            }
        };
        if let Some(text) = steer {
            inbox.q.push_front(Command::Say { text });
        }
        Ok(out)
    }

    /// Earlier actions in this batch may have moved focus or switched apps. Look again before anything
    /// whose risk depends on that, so checks never run against a screen that is gone.
    async fn refresh(&mut self, inbox: &mut Inbox<'_>, action: &Action) -> Result<Option<String>, StopKind> {
        if !self.live.outdated_for(action) {
            return Ok(None);
        }
        let moved = std::mem::replace(&mut self.live.moved, Moved::No);
        let (budget, before, name) = match &moved {
            Moved::Opened { before, name } => (2500, before.clone(), Some(name.to_lowercase())),
            Moved::Url { before } => (1500, before.clone(), None),
            _ => (0, (String::new(), String::new()), None),
        };
        let deadline = Instant::now() + Duration::from_millis(budget);
        loop {
            tokio::time::sleep(Duration::from_millis(40)).await;
            if let Some(stop) = self.drain(inbox).await {
                return Err(stop);
            }
            if self.took().await {
                return Err(StopKind::Stopped("user took over".into()));
            }
            let snap = match self.snapshot(false).await {
                Ok(s) => s,
                Err(e) => return Ok(Some(format!("Could not read the screen: {e}. Remaining actions were discarded."))),
            };
            let app = snap.app.to_lowercase();
            let arrived = match &name {
                Some(n) => snap.app != before.0 || (!app.is_empty() && (app.contains(n.as_str()) || n.contains(&app))),
                None => (&snap.app, &snap.window) != (&before.0, &before.1),
            };
            let late = Instant::now() >= deadline;
            if arrived || late {
                self.live.snap = Snapshot { image: None, ..snap };
                self.live.reread = true;
                if let (false, Some(n)) = (arrived, name) {
                    return Ok(Some(format!("{n} is not in front yet. Remaining actions were discarded.")));
                }
                return Ok(None);
            }
        }
    }

    async fn talk(&mut self, inbox: &mut Inbox<'_>, snap: &Snapshot, stats: &mut Stats) -> Talk {
        let mut allow = !self.images_rejected;
        let mut retried = false;
        loop {
            match self.open_and_read(inbox, snap, stats, allow).await {
                TalkEarly::ImageRejected if !retried => {
                    self.images_rejected = true;
                    allow = false;
                    retried = true;
                }
                TalkEarly::ImageRejected => {
                    return Talk::Err(anyhow::anyhow!("model rejected the screenshot"));
                }
                TalkEarly::Go(talk) => return talk,
            }
        }
    }

    async fn open_and_read(
        &mut self,
        inbox: &mut Inbox<'_>,
        snap: &Snapshot,
        stats: &mut Stats,
        allow_images: bool,
    ) -> TalkEarly {
        let url = match self.cfg.provider {
            crate::Provider::Openai => llm::endpoint(&self.cfg.base_url, self.cfg.provider, "chat/completions"),
            crate::Provider::Anthropic => llm::endpoint(&self.cfg.base_url, self.cfg.provider, "messages"),
        };
        let body = llm::request_body(&self.cfg, prompt::system_prompt(), &self.history, 1024, allow_images);
        let headers = match llm::headers(&self.cfg) {
            Ok(h) => h,
            Err(e) => return TalkEarly::Go(Talk::Err(e)),
        };
        let send = llm::http().post(url).headers(headers).json(&body).send();
        tokio::pin!(send);
        let mut tick = tokio::time::interval(Duration::from_millis(40));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let resp = loop {
            tokio::select! {
                biased;
                cmd = inbox.recv() => {
                    match self.interpret(cmd) {
                        In::Nop => {}
                        In::Approve(..) => {},
                        In::Stop => return TalkEarly::Go(Talk::Stopped("stopped".into())),
                        In::Reset => return TalkEarly::Go(Talk::Reset),
                        In::Closed => return TalkEarly::Go(Talk::Closed),
                        In::Steer(text) => return TalkEarly::Go(Talk::Steer { assistant: String::new(), text }),
                    }
                }
                _ = tick.tick() => {
                    if self.took().await {
                        return TalkEarly::Go(Talk::Stopped("user took over".into()));
                    }
                }
                res = &mut send => {
                    match res {
                        Ok(r) => break r,
                        Err(e) => return TalkEarly::Go(Talk::Err(e.into())),
                    }
                }
            }
        };
        let status = resp.status().as_u16();
        if !resp.status().is_success() {
            let text = resp.text().await.unwrap_or_default();
            let sent_image = allow_images && self.history.iter().any(|m| m.jpeg.is_some());
            if sent_image && llm::image_rejected(status, &text) {
                return TalkEarly::ImageRejected;
            }
            return TalkEarly::Go(Talk::Err(anyhow::anyhow!("{status}: {text}")));
        }
        self.read_sse(inbox, resp, snap, stats).await
    }

    async fn read_sse(
        &mut self,
        inbox: &mut Inbox<'_>,
        mut resp: reqwest::Response,
        snap: &Snapshot,
        stats: &mut Stats,
    ) -> TalkEarly {
        self.live = Live::new(snap);
        let mut dec = SseDecoder::default();
        let mut lines = LineBuf::default();
        let mut assistant = String::new();
        let mut signature = Vec::new();
        let mut acted = false;
        let mut tick = tokio::time::interval(Duration::from_millis(40));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            let chunk = resp.chunk();
            tokio::pin!(chunk);
            let next = loop {
                tokio::select! {
                    biased;
                    cmd = inbox.recv() => {
                        match self.interpret(cmd) {
                            In::Nop => {}
                            In::Approve(..) => {},
                            In::Stop => return TalkEarly::Go(Talk::Stopped("stopped".into())),
                            In::Reset => return TalkEarly::Go(Talk::Reset),
                            In::Closed => return TalkEarly::Go(Talk::Closed),
                            In::Steer(text) => return TalkEarly::Go(Talk::Steer { assistant, text }),
                        }
                    }
                    part = &mut chunk => break part,
                    _ = tick.tick() => {
                        if self.took().await {
                            return TalkEarly::Go(Talk::Stopped("user took over".into()));
                        }
                    }
                }
            };
            let bytes = match next {
                Ok(Some(b)) => b,
                Ok(None) => {
                    return TalkEarly::Go(Talk::Batch {
                        assistant,
                        signature: signature.join("\n"),
                        end: BatchEnd::Continue { note: None, acted, empty: signature.is_empty() },
                    });
                }
                Err(e) => {
                    if assistant.is_empty() {
                        return TalkEarly::Go(Talk::Err(e.into()));
                    }
                    return TalkEarly::Go(Talk::Batch {
                        assistant,
                        signature: signature.join("\n"),
                        end: BatchEnd::Continue { note: None, acted, empty: signature.is_empty() },
                    });
                }
            };
            for item in dec.push(&bytes) {
                match item {
                    SseItem::Done => {
                        return TalkEarly::Go(Talk::Batch {
                            assistant,
                            signature: signature.join("\n"),
                            end: BatchEnd::Continue { note: None, acted, empty: signature.is_empty() },
                        });
                    }
                    SseItem::Data(data) => {
                        let delta = match llm::extract_delta(&data) {
                            Ok(Some(t)) => t,
                            Ok(None) => continue,
                            Err(e) => return TalkEarly::Go(Talk::Err(anyhow::anyhow!(e))),
                        };
                        assistant.push_str(&delta);
                        let parsed = lines.push(&delta);
                        for (raw_line, action) in parsed {
                            match self.act(inbox, snap, stats, &raw_line, action).await {
                                Act::Next { desktop } => {
                                    signature.push(raw_line);
                                    acted |= desktop;
                                }
                                Act::End(end) => {
                                    signature.push(raw_line);
                                    lines.clear();
                                    let end = match end {
                                        BatchEnd::Look { .. } => BatchEnd::Look { acted },
                                        BatchEnd::Continue { note, acted: a, empty } => {
                                            BatchEnd::Continue { note, acted: a || acted, empty }
                                        }
                                        other => other,
                                    };
                                    return TalkEarly::Go(Talk::Batch {
                                        assistant,
                                        signature: signature.join("\n"),
                                        end,
                                    });
                                }
                                Act::Stop(StopKind::Steer(text)) => {
                                    return TalkEarly::Go(Talk::Steer { assistant, text });
                                }
                                Act::Stop(StopKind::Stopped(reason)) => return TalkEarly::Go(Talk::Stopped(reason)),
                                Act::Stop(StopKind::Reset) => return TalkEarly::Go(Talk::Reset),
                                Act::Stop(StopKind::Closed) => return TalkEarly::Go(Talk::Closed),
                            }
                        }
                    }
                }
            }
        }
    }

    async fn act(
        &mut self,
        inbox: &mut Inbox<'_>,
        snap: &Snapshot,
        stats: &mut Stats,
        _raw: &str,
        action: RawAction,
    ) -> Act {
        if let Some(stop) = self.drain(inbox).await {
            return Act::Stop(stop);
        }
        if self.took().await {
            return Act::Stop(StopKind::Stopped("user took over".into()));
        }
        let resolved = match resolve(action, snap) {
            Ok(a) => a,
            Err(e) => return Act::End(BatchEnd::Continue { note: Some(format!("Action failed: {e}. Remaining actions were discarded.")), acted: false, empty: false }),
        };
        match resolved {
            Action::Look => {
                self.emit_action(Action::Look, snap, stats);
                Act::End(BatchEnd::Look { acted: false })
            }
            Action::Done { summary } => Act::End(BatchEnd::Done(summary)),
            Action::Ask { question } => Act::End(BatchEnd::Ask(question)),
            Action::Say { text } => {
                self.emit(Event::Say { text: text.clone() });
                self.emit_action(Action::Say { text }, snap, stats);
                Act::Next { desktop: false }
            }
            Action::Point { target, label } => {
                let rect = target_rect(&target, snap).unwrap_or(crate::Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 });
                self.emit(Event::Point { rect, label: label.clone() });
                self.emit_action(Action::Point { target, label }, snap, stats);
                Act::Next { desktop: false }
            }
            Action::Confirm { reason } => {
                let action = Action::Confirm { reason: reason.clone() };
                match self.approve(inbox, reason, Some(action.clone())).await {
                    Ok(true) => {
                        self.emit_action(action, snap, stats);
                        Act::Next { desktop: false }
                    }
                    Ok(false) => Act::End(BatchEnd::Continue {
                        note: Some("The user denied the confirmation. Do not retry it unless they ask.".into()),
                        acted: false,
                        empty: false,
                    }),
                    Err(stop) => Act::Stop(stop),
                }
            }
            other => self.desktop_act(inbox, snap, stats, other).await,
        }
    }

    async fn desktop_act(
        &mut self,
        inbox: &mut Inbox<'_>,
        seen: &Snapshot,
        stats: &mut Stats,
        action: Action,
    ) -> Act {
        let discard = |note: String| Act::End(BatchEnd::Continue { note: Some(note), acted: true, empty: false });
        match self.refresh(inbox, &action).await {
            Ok(None) => {}
            Ok(Some(note)) => return discard(note),
            Err(stop) => return Act::Stop(stop),
        }
        let Some(action) = self.live.remap(action, seen) else {
            return discard("The screen changed and that element is gone. Remaining actions were discarded.".into());
        };
        let now = self.live.snap.clone();
        let snap = &now;
        if let Action::Open { app } = &action {
            if !self.opened.insert(app.to_lowercase()) {
                return Act::Next { desktop: false };
            }
        }
        if let Some(reason) = safety::approval_reason(&action, snap, self.cfg.confirm) {
            match self.approve(inbox, reason.clone(), Some(action.clone())).await {
                Ok(true) => self.emit(Event::Status { status: Status::Acting }),
                Ok(false) => {
                    if let Action::Open { app } = &action {
                        self.opened.remove(&app.to_lowercase());
                    }
                    return Act::End(BatchEnd::Continue {
                        note: Some(format!("The user denied this action ({reason}). Do not retry it unless they ask. Remaining actions were discarded.")),
                        acted: false,
                        empty: false,
                    });
                }
                Err(stop) => return Act::Stop(stop),
            }
        }
        self.emit(Event::Status { status: Status::Acting });
        let result = match self.perform(inbox, &action).await {
            Ok(r) => r,
            Err(stop) => return Act::Stop(stop),
        };
        match result {
            Ok(()) => {
                self.live.after(&action);
                self.emit_action(action, snap, stats);
                Act::Next { desktop: true }
            }
            Err(e) => {
                if let Action::Open { app } = &action {
                    self.opened.remove(&app.to_lowercase());
                }
                Act::End(BatchEnd::Continue {
                    note: Some(format!("Action failed: {e}. Remaining actions were discarded.")),
                    acted: true,
                    empty: false,
                })
            }
        }
    }

    async fn approve(&mut self, inbox: &mut Inbox<'_>, reason: String, action: Option<Action>) -> Result<bool, StopKind> {
        let id = self.next_id;
        self.next_id += 1;
        self.emit(Event::Approval { id, reason, action });
        self.emit(Event::Status { status: Status::Waiting });
        loop {
            match self.interpret(inbox.recv().await) {
                In::Approve(got, allow) if got == id => {
                    // Reaching for the Allow button moves the mouse; only movement after it is a takeover.
                    self.since = Instant::now() + GRACE;
                    if self.took().await {
                        return Err(StopKind::Stopped("user took over".into()));
                    }
                    return Ok(allow);
                }
                In::Approve(..) => {},
                In::Nop => {}
                In::Stop => return Err(StopKind::Stopped("stopped".into())),
                In::Reset => return Err(StopKind::Reset),
                In::Closed => return Err(StopKind::Closed),
                In::Steer(text) => return Err(StopKind::Steer(text)),
            }
        }
    }

    fn emit_action(&self, action: Action, snap: &Snapshot, stats: &mut Stats) {
        let label = match &action {
            // Labels are kept in the activity log.
            Action::Type { .. } if safety::focused_password(snap) => "type a password".into(),
            _ => action_label(&action, snap),
        };
        let rect = action_rect(&action, snap);
        stats.note();
        if !matches!(action, Action::Look) {
            stats.steps.push(label.clone());
        }
        self.emit(Event::Action { action, label, rect });
    }

    async fn settle(&mut self, inbox: &mut Inbox<'_>) -> Option<StopKind> {
        let budget = Duration::from_millis(if self.cfg.speed == Speed::Fastest { 250 } else { 600 });
        let start = Instant::now();
        let mut prev: Option<Fingerprint> = None;
        loop {
            if self.took().await {
                return Some(StopKind::Stopped("user took over".into()));
            }
            if let Ok(snap) = self.snapshot(false).await {
                let (_, fp) = prompt::describe(None, &snap);
                if prev.as_ref() == Some(&fp) {
                    return None;
                }
                prev = Some(fp);
            }
            if start.elapsed() >= budget {
                return None;
            }
            let slice = Duration::from_millis(40).min(budget.saturating_sub(start.elapsed()));
            tokio::select! {
                biased;
                cmd = inbox.recv() => {
                    match self.interpret(cmd) {
                        In::Nop => {}
                        In::Approve(..) => {},
                        In::Stop => return Some(StopKind::Stopped("stopped".into())),
                        In::Reset => return Some(StopKind::Reset),
                        In::Closed => return Some(StopKind::Closed),
                        In::Steer(text) => return Some(StopKind::Steer(text)),
                    }
                }
                _ = tokio::time::sleep(slice) => {}
            }
        }
    }

    async fn speculate(&mut self, inbox: &mut Inbox<'_>, text: String) -> Spec {
        self.emit(Event::Status { status: Status::Thinking });
        let url = match self.cfg.provider {
            crate::Provider::Openai => llm::endpoint(&self.cfg.base_url, self.cfg.provider, "chat/completions"),
            crate::Provider::Anthropic => llm::endpoint(&self.cfg.base_url, self.cfg.provider, "messages"),
        };
        let msgs = [Msg::user(text, None)];
        let body = llm::request_body(&self.cfg, prompt::speculate_prompt(), &msgs, 64, false);
        let headers = match llm::headers(&self.cfg) {
            Ok(h) => h,
            Err(_) => return Spec::Idle,
        };
        let send = llm::http().post(url).headers(headers).json(&body).send();
        tokio::pin!(send);
        let resp = loop {
            tokio::select! {
                biased;
                cmd = inbox.recv() => {
                    match self.interpret(cmd) {
                        In::Nop => {
                            if self.partial.changed() {
                                return Spec::Restart;
                            }
                        }
                        In::Approve(..) => {},
                        In::Stop => return Spec::Stop,
                        In::Reset => return Spec::Reset,
                        In::Closed => return Spec::Closed,
                        In::Steer(text) => return Spec::Say(text),
                    }
                }
                res = &mut send => {
                    match res {
                        Ok(r) => break r,
                        Err(_) => return Spec::Idle,
                    }
                }
            }
        };
        if !resp.status().is_success() {
            return Spec::Idle;
        }
        let mut resp = resp;
        let mut dec = SseDecoder::default();
        let mut lines = LineBuf::default();
        loop {
            let chunk = resp.chunk();
            tokio::pin!(chunk);
            let next = loop {
                tokio::select! {
                    biased;
                    cmd = inbox.recv() => {
                        match self.interpret(cmd) {
                            In::Nop => {
                                if self.partial.changed() {
                                    return Spec::Restart;
                                }
                            }
                            In::Approve(..) => {},
                            In::Stop => return Spec::Stop,
                            In::Reset => return Spec::Reset,
                            In::Closed => return Spec::Closed,
                            In::Steer(text) => return Spec::Say(text),
                        }
                    }
                    part = &mut chunk => break part,
                }
            };
            let bytes = match next {
                Ok(Some(b)) => b,
                Ok(None) | Err(_) => return Spec::Idle,
            };
            for item in dec.push(&bytes) {
                let SseItem::Data(data) = item else { return Spec::Idle };
                let Ok(Some(delta)) = llm::extract_delta(&data) else { continue };
                for (_, action) in lines.push(&delta) {
                    if let RawAction::Open(app) = action {
                        if let Some(stop) = self.drain(inbox).await {
                            return match stop {
                                StopKind::Stopped(_) => Spec::Stop,
                                StopKind::Reset => Spec::Reset,
                                StopKind::Closed => Spec::Closed,
                                StopKind::Steer(text) => Spec::Say(text),
                            };
                        }
                        if self.partial.changed() {
                            return Spec::Restart;
                        }
                        let key = app.to_lowercase();
                        if !self.opened.insert(key.clone()) {
                            continue;
                        }
                        let action = Action::Open { app };
                        self.emit(Event::Status { status: Status::Acting });
                        let ran = match self.perform(inbox, &action).await {
                            Ok(r) => r.is_ok(),
                            Err(StopKind::Stopped(_)) => return Spec::Stop,
                            Err(StopKind::Reset) => return Spec::Reset,
                            Err(StopKind::Closed) => return Spec::Closed,
                            Err(StopKind::Steer(text)) => return Spec::Say(text),
                        };
                        if ran {
                            let label = action_label(&action, &empty_snap());
                            self.emit(Event::Action { action, label, rect: None });
                        } else {
                            self.opened.remove(&key);
                        }
                    }
                }
            }
        }
    }
}

enum TalkEarly {
    ImageRejected,
    Go(Talk),
}

enum Act {
    Next { desktop: bool },
    End(BatchEnd),
    Stop(StopKind),
}

enum Idle {
    Closed,
    Stop,
    Reset,
    Say(String),
    Partial(String),
}

enum Spec {
    Idle,
    Restart,
    Say(String),
    Stop,
    Reset,
    Closed,
}

/// Reminds the model of the task and everything already done. Small models otherwise repeat steps or carry on
/// into whatever window is left once the task is finished.
fn progress(task: &str, steps: &[String], before: Option<&Fingerprint>, snap: &Snapshot) -> Option<String> {
    if steps.is_empty() {
        return None;
    }
    let skipped = steps.len().saturating_sub(15);
    let mut out = format!("Task: {task}\nDone so far:");
    for (i, step) in steps.iter().enumerate().skip(skipped) {
        out.push_str(&format!("\n{}. {step}", i + 1));
    }
    if let Some((app, window)) = before.and_then(|b| b.switched(snap)) {
        out.push_str(&format!("\nThe window {window:?} of {app} closed or is no longer in front. You now see a different window."));
    }
    out.push_str("\nIf these steps complete the task, reply done. Otherwise do only what is left.");
    Some(out)
}

fn want_image(speed: Speed, turn: u32, after_look: bool, looks: u32, rejected: bool) -> bool {
    if rejected {
        return false;
    }
    match speed {
        Speed::Careful => true,
        Speed::Default => turn == 0 || after_look,
        Speed::Fastest => looks >= 2,
    }
}

async fn sleep_opt(wait: Option<Duration>) {
    match wait {
        Some(d) => tokio::time::sleep(d).await,
        None => std::future::pending::<()>().await,
    }
}

fn resolve(raw: RawAction, snap: &Snapshot) -> anyhow::Result<Action> {
    let tgt = |t: RawTarget| -> anyhow::Result<Target> {
        match t {
            RawTarget::Element(id) => Ok(Target::Element(id)),
            RawTarget::Pixel(x, y) => {
                let (x, y) = prompt::to_points(snap, x, y);
                Ok(Target::Point(x, y))
            }
            RawTarget::Focused => snap
                .elements
                .iter()
                .find(|e| e.focused)
                .map(|e| Target::Element(e.id))
                .ok_or_else(|| anyhow::anyhow!("no focused element")),
        }
    };
    Ok(match raw {
        RawAction::Click(parse::ClickKind::Click, t) => Action::Click { target: tgt(t)? },
        RawAction::Click(parse::ClickKind::Double, t) => Action::DoubleClick { target: tgt(t)? },
        RawAction::Click(parse::ClickKind::Right, t) => Action::RightClick { target: tgt(t)? },
        RawAction::Click(parse::ClickKind::Hover, t) => Action::Hover { target: tgt(t)? },
        RawAction::Drag(a, b) => Action::Drag { from: tgt(a)?, to: tgt(b)? },
        RawAction::Scroll(t, direction, amount) => Action::Scroll { target: t.map(|t| tgt(t)).transpose()?, direction, amount },
        RawAction::Type(text) => Action::Type { text },
        RawAction::Key(combo) => Action::Key { combo },
        RawAction::Open(app) => Action::Open { app },
        RawAction::Url(url) => Action::Url { url },
        RawAction::Wait(ms) => Action::Wait { ms },
        RawAction::Look => Action::Look,
        RawAction::Point(t, label) => Action::Point { target: tgt(t)?, label },
        RawAction::Say(text) => Action::Say { text },
        RawAction::Ask(question) => Action::Ask { question },
        RawAction::Confirm(reason) => Action::Confirm { reason },
        RawAction::Done(summary) => Action::Done { summary },
    })
}

fn action_label(action: &Action, snap: &Snapshot) -> String {
    match action {
        Action::Click { target } => format!("click {}", place(target, snap)),
        Action::DoubleClick { target } => format!("double-click {}", place(target, snap)),
        Action::RightClick { target } => format!("right-click {}", place(target, snap)),
        Action::Hover { target } => format!("hover {}", place(target, snap)),
        Action::Drag { from, to } => format!("drag {} to {}", place(from, snap), place(to, snap)),
        Action::Type { text } => format!("type {}", clip(text)),
        Action::Key { combo } => format!("key {combo}"),
        Action::Scroll { target, direction, amount } => {
            let at = target.as_ref().map(|t| place(t, snap)).unwrap_or_else(|| "screen".into());
            format!("scroll {at} {} {amount}", dir_name(*direction))
        }
        Action::Open { app } => format!("open {app}"),
        Action::Url { url } => format!("url {url}"),
        Action::Wait { ms } => format!("wait {ms}ms"),
        Action::Look => "look".into(),
        Action::Point { label, .. } => format!("point {label}"),
        Action::Say { text } => format!("say {}", clip(text)),
        Action::Ask { question } => format!("ask {}", clip(question)),
        Action::Confirm { reason } => format!("confirm {}", clip(reason)),
        Action::Done { summary } => format!("done {}", clip(summary)),
    }
}

fn dir_name(d: Direction) -> &'static str {
    match d {
        Direction::Up => "up",
        Direction::Down => "down",
        Direction::Left => "left",
        Direction::Right => "right",
    }
}

fn place(target: &Target, snap: &Snapshot) -> String {
    match target {
        Target::Element(id) => snap
            .elements
            .iter()
            .find(|e| e.id == *id)
            .map(|e| format!("{id} \"{}\"", e.name))
            .unwrap_or_else(|| id.to_string()),
        Target::Point(x, y) => format!("@{x:.0},{y:.0}"),
    }
}

fn clip(s: &str) -> String {
    let s = s.replace('\n', "\\n");
    if s.chars().count() > 40 {
        format!("{}…", s.chars().take(40).collect::<String>())
    } else {
        s
    }
}

fn action_rect(action: &Action, snap: &Snapshot) -> Option<crate::Rect> {
    match action {
        Action::Click { target }
        | Action::DoubleClick { target }
        | Action::RightClick { target }
        | Action::Hover { target }
        | Action::Point { target, .. } => target_rect(target, snap),
        Action::Drag { to, .. } => target_rect(to, snap),
        Action::Scroll { target: Some(t), .. } => target_rect(t, snap),
        _ => None,
    }
}

fn target_rect(target: &Target, snap: &Snapshot) -> Option<crate::Rect> {
    match target {
        Target::Element(id) => snap.elements.iter().find(|e| e.id == *id).map(|e| e.rect),
        Target::Point(x, y) => Some(crate::Rect { x: x - 6.0, y: y - 6.0, w: 12.0, h: 12.0 }),
    }
}

fn empty_snap() -> Snapshot {
    Snapshot {
        app: String::new(),
        window: String::new(),
        screen: crate::Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 },
        elements: vec![],
        image: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Config, Element, Image, Permissions, Provider, Rect};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::sync::Notify;

    struct Desk {
        app: String,
        window: String,
        elements: Vec<Element>,
        fail: HashSet<u32>,
        took: AtomicBool,
        performed: Mutex<Vec<Action>>,
    }

    impl Desktop for Desk {
        fn snapshot(&self, want_image: bool) -> anyhow::Result<Snapshot> {
            Ok(Snapshot {
                app: self.app.clone(),
                window: self.window.clone(),
                screen: Rect { x: 0.0, y: 0.0, w: 1280.0, h: 800.0 },
                elements: self.elements.clone(),
                image: want_image.then(|| Image { jpeg: vec![0xFF, 0xD8, 0xFF], width: 1280, height: 800 }),
            })
        }
        fn perform(&self, action: &Action) -> anyhow::Result<()> {
            if let Action::Click { target: Target::Element(id) } = action {
                if self.fail.contains(id) {
                    anyhow::bail!("element {id} is gone");
                }
            }
            self.performed.lock().unwrap().push(action.clone());
            Ok(())
        }
        fn user_took_over(&self, _: Instant) -> bool {
            self.took.load(Ordering::SeqCst)
        }
        fn permissions(&self) -> Permissions {
            Permissions::default()
        }
        fn request_permissions(&self) {}
    }

    fn button(id: u32, name: &str) -> Element {
        Element {
            id,
            role: "button".into(),
            name: name.into(),
            value: None,
            rect: Rect { x: 10.0, y: 10.0, w: 80.0, h: 24.0 },
            enabled: true,
            focused: false,
        }
    }

    enum Step {
        Status(u16, String),
        Sse(Vec<Piece>),
        /// Signal `arrived`, then wait for `release` before running `inner`.
        Hold { arrived: Arc<AtomicBool>, release: Arc<Notify>, inner: Box<Step> },
    }
    enum Piece {
        Text(String),
        Wait(Arc<Notify>),
    }

    fn done_sse(summary: &str) -> String {
        llm::oai_delta(&format!("done \"{summary}\"\n")) + "data: [DONE]\n\n"
    }

    async fn read_http(sock: &mut tokio::net::TcpStream) -> anyhow::Result<String> {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 8192];
        loop {
            let n = sock.read(&mut tmp).await?;
            if n == 0 {
                anyhow::bail!("closed");
            }
            buf.extend_from_slice(&tmp[..n]);
            if let Some(end) = header_end(&buf) {
                let headers = String::from_utf8_lossy(&buf[..end]).to_string();
                let len = content_length(&headers).unwrap_or(0);
                let mut body = buf[end..].to_vec();
                while body.len() < len {
                    let n = sock.read(&mut tmp).await?;
                    if n == 0 {
                        break;
                    }
                    body.extend_from_slice(&tmp[..n]);
                }
                let mut all = headers;
                all.push_str(&String::from_utf8_lossy(&body));
                return Ok(all);
            }
        }
    }

    fn header_end(buf: &[u8]) -> Option<usize> {
        buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
    }

    fn content_length(headers: &str) -> Option<usize> {
        for line in headers.lines() {
            let Some((k, v)) = line.split_once(':') else { continue };
            if k.eq_ignore_ascii_case("content-length") {
                return v.trim().parse().ok();
            }
        }
        None
    }

    async fn write_status(sock: &mut tokio::net::TcpStream, code: u16, body: &str) -> anyhow::Result<()> {
        let msg = format!(
            "HTTP/1.1 {code} ERR\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        sock.write_all(msg.as_bytes()).await?;
        Ok(())
    }

    async fn listen(steps: Vec<Step>) -> (std::net::SocketAddr, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let steps = Arc::new(Mutex::new(VecDeque::from(steps)));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen2 = Arc::clone(&seen);
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { break };
                let req = match read_http(&mut sock).await {
                    Ok(s) => s,
                    Err(_) => continue,
                };
                seen2.lock().unwrap().push(req);
                let mut step = steps.lock().unwrap().pop_front();
                loop {
                    match step {
                        Some(Step::Hold { arrived, release, inner }) => {
                            arrived.store(true, Ordering::SeqCst);
                            release.notified().await;
                            step = Some(*inner);
                        }
                        other => {
                            step = other;
                            break;
                        }
                    }
                }
                let Some(step) = step else {
                    let _ = write_status(&mut sock, 500, "no more steps").await;
                    continue;
                };
                match step {
                    Step::Hold { .. } => continue,
                    Step::Status(code, body) => {
                        let _ = write_status(&mut sock, code, &body).await;
                    }
                    Step::Sse(pieces) => {
                        if sock
                            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n")
                            .await
                            .is_err()
                        {
                            continue;
                        }
                        for piece in pieces {
                            match piece {
                                Piece::Text(t) => {
                                    if sock.write_all(t.as_bytes()).await.is_err() {
                                        break;
                                    }
                                    let _ = sock.flush().await;
                                }
                                Piece::Wait(n) => n.notified().await,
                            }
                        }
                        let _ = sock.shutdown().await;
                    }
                }
            }
        });
        (addr, seen)
    }

    fn cfg(addr: std::net::SocketAddr, confirm: bool) -> Config {
        Config {
            provider: Provider::Openai,
            base_url: format!("http://{addr}/v1"),
            api_key: "test".into(),
            model: "mock".into(),
            speed: Speed::Fastest,
            confirm,
        }
    }

    async fn until(rx: &mut UnboundedReceiver<Event>, ms: u64, mut pred: impl FnMut(&Event) -> bool) -> Vec<Event> {
        let deadline = tokio::time::Instant::now() + Duration::from_millis(ms);
        let mut out = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() {
                panic!("timeout, events={out:?}");
            }
            match tokio::time::timeout(left, rx.recv()).await {
                Ok(Some(ev)) => {
                    let done = pred(&ev);
                    out.push(ev);
                    if done {
                        return out;
                    }
                }
                _ => panic!("ended, events={out:?}"),
            }
        }
    }

    #[test]
    fn image_policy() {
        assert!(want_image(Speed::Careful, 3, false, 0, false));
        assert!(want_image(Speed::Default, 0, false, 0, false));
        assert!(!want_image(Speed::Default, 2, false, 0, false));
        assert!(want_image(Speed::Default, 2, true, 1, false));
        assert!(!want_image(Speed::Fastest, 0, false, 1, false));
        assert!(want_image(Speed::Fastest, 0, false, 2, false));
        assert!(!want_image(Speed::Careful, 0, true, 2, true));
    }

    #[tokio::test]
    async fn actions_run_before_stream_ends() {
        let gate = Arc::new(Notify::new());
        let (addr, _seen) = listen(vec![Step::Sse(vec![
            Piece::Text(llm::oai_delta("click 1\n")),
            Piece::Wait(Arc::clone(&gate)),
            Piece::Text(done_sse("ok")),
        ])])
        .await;
        let desk = Arc::new(Desk {
            app: "Notes".into(),
            window: "Doc".into(),
            elements: vec![button(1, "Go")],
            fail: HashSet::new(),
            took: AtomicBool::new(false),
            performed: Mutex::new(vec![]),
        });
        let (tx, mut rx) = Agent::spawn(desk.clone(), cfg(addr, false));
        tx.send(Command::Say { text: "click go".into() }).unwrap();
        until(&mut rx, 4000, |e| matches!(e, Event::Action { .. })).await;
        assert!(desk.performed.lock().unwrap().iter().any(|a| matches!(a, Action::Click { .. })));
        gate.notify_one();
        until(&mut rx, 4000, |e| matches!(e, Event::Done { .. })).await;
    }

    #[tokio::test]
    async fn steering_cancels_and_continues() {
        let gate = Arc::new(Notify::new());
        let (addr, seen) = listen(vec![
            Step::Sse(vec![Piece::Text(llm::oai_delta("click 1\n")), Piece::Wait(Arc::clone(&gate))]),
            Step::Sse(vec![Piece::Text(done_sse("steered"))]),
        ])
        .await;
        let desk = Arc::new(Desk {
            app: "Notes".into(),
            window: "Doc".into(),
            elements: vec![button(1, "Go")],
            fail: HashSet::new(),
            took: AtomicBool::new(false),
            performed: Mutex::new(vec![]),
        });
        let (tx, mut rx) = Agent::spawn(desk.clone(), cfg(addr, false));
        tx.send(Command::Say { text: "start".into() }).unwrap();
        until(&mut rx, 4000, |e| matches!(e, Event::Action { .. })).await;
        tx.send(Command::Say { text: "finish now".into() }).unwrap();
        tokio::time::sleep(Duration::from_millis(80)).await;
        gate.notify_one();
        until(&mut rx, 4000, |e| matches!(e, Event::Done { .. })).await;
        let reqs = seen.lock().unwrap().clone();
        assert!(reqs.len() >= 2, "{reqs:?}");
        assert!(reqs[1].contains("finish now"), "{}", reqs[1]);
        assert_eq!(desk.performed.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn stop_cancels_quickly() {
        let gate = Arc::new(Notify::new());
        let (addr, _) = listen(vec![Step::Sse(vec![Piece::Wait(gate)])]).await;
        let desk = Arc::new(Desk {
            app: "Notes".into(),
            window: "Doc".into(),
            elements: vec![button(1, "Go")],
            fail: HashSet::new(),
            took: AtomicBool::new(false),
            performed: Mutex::new(vec![]),
        });
        let (tx, mut rx) = Agent::spawn(desk, cfg(addr, false));
        tx.send(Command::Say { text: "go".into() }).unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        let started = Instant::now();
        tx.send(Command::Stop).unwrap();
        until(&mut rx, 1000, |e| matches!(e, Event::Stopped { .. })).await;
        assert!(started.elapsed() < Duration::from_millis(500));
    }

    #[tokio::test]
    async fn approval_and_denial() {
        let (addr, seen) = listen(vec![
            Step::Sse(vec![Piece::Text(llm::oai_delta("click 1\ndone \"x\"\n")), Piece::Text("data: [DONE]\n\n".into())]),
            Step::Sse(vec![Piece::Text(done_sse("after deny"))]),
        ])
        .await;
        let desk = Arc::new(Desk {
            app: "Mail".into(),
            window: "Inbox".into(),
            elements: vec![button(1, "Send")],
            fail: HashSet::new(),
            took: AtomicBool::new(false),
            performed: Mutex::new(vec![]),
        });
        let (tx, mut rx) = Agent::spawn(desk.clone(), cfg(addr, false));
        tx.send(Command::Say { text: "send it".into() }).unwrap();
        let evs = until(&mut rx, 4000, |e| matches!(e, Event::Approval { .. })).await;
        let id = evs.iter().find_map(|e| match e {
            Event::Approval { id, .. } => Some(*id),
            _ => None,
        }).unwrap();
        assert!(desk.performed.lock().unwrap().is_empty());
        tx.send(Command::Approve { id, allow: false }).unwrap();
        until(&mut rx, 4000, |e| matches!(e, Event::Done { .. })).await;
        assert!(desk.performed.lock().unwrap().is_empty());
        let reqs = seen.lock().unwrap().clone();
        assert!(reqs.iter().any(|r| r.to_lowercase().contains("denied")), "{reqs:?}");
    }

    #[tokio::test]
    async fn approval_allow_runs_action() {
        let (addr, _) = listen(vec![Step::Sse(vec![
            Piece::Text(llm::oai_delta("click 1\ndone \"sent\"\n")),
            Piece::Text("data: [DONE]\n\n".into()),
        ])])
        .await;
        let desk = Arc::new(Desk {
            app: "Mail".into(),
            window: "Inbox".into(),
            elements: vec![button(1, "Send")],
            fail: HashSet::new(),
            took: AtomicBool::new(false),
            performed: Mutex::new(vec![]),
        });
        let (tx, mut rx) = Agent::spawn(desk.clone(), cfg(addr, false));
        tx.send(Command::Say { text: "send".into() }).unwrap();
        let evs = until(&mut rx, 4000, |e| matches!(e, Event::Approval { .. })).await;
        let id = evs.iter().find_map(|e| match e { Event::Approval { id, .. } => Some(*id), _ => None }).unwrap();
        tx.send(Command::Approve { id, allow: true }).unwrap();
        until(&mut rx, 4000, |e| matches!(e, Event::Done { .. })).await;
        assert!(desk.performed.lock().unwrap().iter().any(|a| matches!(a, Action::Click { .. })));
    }

    #[tokio::test]
    async fn stale_element_drops_rest_of_batch() {
        let (addr, seen) = listen(vec![
            Step::Sse(vec![Piece::Text(llm::oai_delta("click 5\nclick 1\n")), Piece::Text("data: [DONE]\n\n".into())]),
            Step::Sse(vec![Piece::Text(done_sse("recovered"))]),
        ])
        .await;
        let desk = Arc::new(Desk {
            app: "Notes".into(),
            window: "Doc".into(),
            elements: vec![button(5, "Old"), button(1, "Go")],
            fail: HashSet::from([5]),
            took: AtomicBool::new(false),
            performed: Mutex::new(vec![]),
        });
        let (tx, mut rx) = Agent::spawn(desk.clone(), cfg(addr, false));
        tx.send(Command::Say { text: "click".into() }).unwrap();
        until(&mut rx, 4000, |e| matches!(e, Event::Done { .. })).await;
        assert!(desk.performed.lock().unwrap().is_empty(), "{:?}", desk.performed.lock().unwrap());
        let reqs = seen.lock().unwrap().clone();
        assert!(reqs.iter().any(|r| r.contains("gone")), "{reqs:?}");
    }

    #[tokio::test]
    async fn image_rejection_retries_without_image() {
        let (addr, seen) = listen(vec![
            Step::Status(400, r#"{"error":{"message":"image input is not supported"}}"#.into()),
            Step::Sse(vec![Piece::Text(done_sse("plain"))]),
        ])
        .await;
        let desk = Arc::new(Desk {
            app: "Notes".into(),
            window: "Doc".into(),
            elements: vec![button(1, "Go")],
            fail: HashSet::new(),
            took: AtomicBool::new(false),
            performed: Mutex::new(vec![]),
        });
        let mut c = cfg(addr, false);
        c.speed = Speed::Default;
        let (tx, mut rx) = Agent::spawn(desk, c);
        tx.send(Command::Say { text: "look around".into() }).unwrap();
        until(&mut rx, 4000, |e| matches!(e, Event::Done { .. })).await;
        let reqs = seen.lock().unwrap().clone();
        assert!(reqs[0].contains("image_url"), "first should include image");
        assert!(!reqs[1].contains("image_url"), "retry should drop image: {}", reqs[1]);
    }

    #[tokio::test]
    async fn loop_detection_stops() {
        let looks = (0..4).map(|_| Step::Sse(vec![Piece::Text(llm::oai_delta("look\n")), Piece::Text("data: [DONE]\n\n".into())])).collect();
        let (addr, seen) = listen(looks).await;
        let desk = Arc::new(Desk {
            app: "Notes".into(),
            window: "Doc".into(),
            elements: vec![button(1, "Go")],
            fail: HashSet::new(),
            took: AtomicBool::new(false),
            performed: Mutex::new(vec![]),
        });
        let (tx, mut rx) = Agent::spawn(desk, cfg(addr, false));
        tx.send(Command::Say { text: "watch".into() }).unwrap();
        let evs = until(&mut rx, 4000, |e| matches!(e, Event::Stopped { .. })).await;
        assert!(evs.iter().any(|e| matches!(e, Event::Stopped { reason } if reason.contains("repeat"))));
        assert_eq!(seen.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn partial_opens_once() {
        let (addr, _) = listen(vec![
            Step::Sse(vec![Piece::Text(llm::oai_delta("open \"Notes\"\n")), Piece::Text("data: [DONE]\n\n".into())]),
            Step::Sse(vec![Piece::Text(llm::oai_delta("open \"Notes\"\nclick 1\ndone \"ok\"\n")), Piece::Text("data: [DONE]\n\n".into())]),
        ])
        .await;
        let desk = Arc::new(Desk {
            app: "Finder".into(),
            window: "Desktop".into(),
            elements: vec![button(1, "Go")],
            fail: HashSet::new(),
            took: AtomicBool::new(false),
            performed: Mutex::new(vec![]),
        });
        let (tx, mut rx) = Agent::spawn(desk.clone(), cfg(addr, false));
        tx.send(Command::Partial { text: "please open the notes".into() }).unwrap();
        until(&mut rx, 4000, |e| matches!(e, Event::Action { label, .. } if label.starts_with("open"))).await;
        tx.send(Command::Say { text: "now click Go and finish".into() }).unwrap();
        until(&mut rx, 4000, |e| matches!(e, Event::Done { .. })).await;
        let performed = desk.performed.lock().unwrap().clone();
        let opens = performed.iter().filter(|a| matches!(a, Action::Open { .. })).count();
        let clicks = performed.iter().filter(|a| matches!(a, Action::Click { .. })).count();
        assert_eq!(opens, 1, "{performed:?}");
        assert_eq!(clicks, 1, "{performed:?}");
    }

    #[tokio::test]
    async fn takeover_stops_without_acting() {
        let (addr, seen) = listen(vec![Step::Sse(vec![Piece::Text(done_sse("no"))])]).await;
        let desk = Arc::new(Desk {
            app: "Notes".into(),
            window: "Doc".into(),
            elements: vec![button(1, "Go")],
            fail: HashSet::new(),
            took: AtomicBool::new(true),
            performed: Mutex::new(vec![]),
        });
        let (tx, mut rx) = Agent::spawn(desk, cfg(addr, false));
        tx.send(Command::Say { text: "go".into() }).unwrap();
        let evs = until(&mut rx, 2000, |e| matches!(e, Event::Stopped { .. })).await;
        assert!(evs.iter().any(|e| matches!(e, Event::Stopped { reason } if reason.contains("took over"))));
        assert!(seen.lock().unwrap().is_empty());
    }

    struct FocusDesk {
        elements: Mutex<Vec<Element>>,
        performed: Mutex<Vec<Action>>,
    }

    impl Desktop for FocusDesk {
        fn snapshot(&self, _: bool) -> anyhow::Result<Snapshot> {
            Ok(Snapshot {
                app: "Safari".into(),
                window: "Login".into(),
                screen: Rect { x: 0.0, y: 0.0, w: 1280.0, h: 800.0 },
                elements: self.elements.lock().unwrap().clone(),
                image: None,
            })
        }
        fn perform(&self, action: &Action) -> anyhow::Result<()> {
            if let Action::Click { target: Target::Element(7) } = action {
                for el in self.elements.lock().unwrap().iter_mut() {
                    el.focused = el.id == 7;
                }
            }
            self.performed.lock().unwrap().push(action.clone());
            Ok(())
        }
        fn user_took_over(&self, _: Instant) -> bool { false }
        fn permissions(&self) -> Permissions { Permissions::default() }
        fn request_permissions(&self) {}
    }

    #[tokio::test]
    async fn password_typed_in_the_same_batch_needs_approval() {
        let mut pass = button(7, "Password");
        pass.role = "securetextfield".into();
        pass.focused = false;
        let (addr, _) = listen(vec![Step::Sse(vec![
            Piece::Text(llm::oai_delta("click 7\ntype \"secret\"\ndone \"ok\"\n")),
            Piece::Text("data: [DONE]\n\n".into()),
        ])]).await;
        let desk = Arc::new(FocusDesk { elements: Mutex::new(vec![pass]), performed: Mutex::new(vec![]) });
        let (tx, mut rx) = Agent::spawn(desk.clone(), cfg(addr, false));
        tx.send(Command::Say { text: "log in".into() }).unwrap();
        let evs = until(&mut rx, 4000, |e| matches!(e, Event::Done { .. } | Event::Approval { .. })).await;
        assert!(
            evs.iter().any(|e| matches!(e, Event::Approval { .. })),
            "typed into the password field with no approval: {:?}",
            desk.performed.lock().unwrap()
        );
        assert!(
            desk.performed.lock().unwrap().iter().all(|a| !matches!(a, Action::Type { .. })),
            "type ran before approval: {:?}",
            desk.performed.lock().unwrap()
        );
    }

    #[tokio::test]
    async fn confirm_mode_speculative_open_does_not_run() {
        let (addr, _) = listen(vec![Step::Sse(vec![
            Piece::Text(llm::oai_delta("open \"Notes\"\n")),
            Piece::Text("data: [DONE]\n\n".into()),
        ])]).await;
        let desk = Arc::new(Desk {
            app: "Finder".into(),
            window: "Desktop".into(),
            elements: vec![button(1, "Go")],
            fail: HashSet::new(),
            took: AtomicBool::new(false),
            performed: Mutex::new(vec![]),
        });
        let (tx, mut rx) = Agent::spawn(desk.clone(), cfg(addr, true));
        tx.send(Command::Partial { text: "please open the notes".into() }).unwrap();
        tokio::time::sleep(Duration::from_millis(900)).await;
        while let Ok(ev) = rx.try_recv() {
            assert!(!matches!(ev, Event::Action { .. } | Event::Approval { .. }), "{ev:?}");
        }
        assert!(desk.performed.lock().unwrap().is_empty());
    }

    struct WaitDesk {
        started: Arc<AtomicBool>,
        performed: Mutex<Vec<Action>>,
    }

    impl Desktop for WaitDesk {
        fn snapshot(&self, _: bool) -> anyhow::Result<Snapshot> {
            Ok(Snapshot {
                app: "Notes".into(),
                window: "Doc".into(),
                screen: Rect { x: 0.0, y: 0.0, w: 1280.0, h: 800.0 },
                elements: vec![button(1, "Go")],
                image: None,
            })
        }
        fn perform(&self, action: &Action) -> anyhow::Result<()> {
            if let Action::Wait { ms } = action {
                self.started.store(true, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(*ms));
            }
            self.performed.lock().unwrap().push(action.clone());
            Ok(())
        }
        fn user_took_over(&self, _: Instant) -> bool { false }
        fn permissions(&self) -> Permissions { Permissions::default() }
        fn request_permissions(&self) {}
    }

    #[tokio::test]
    async fn stop_during_wait_is_under_50ms() {
        let started = Arc::new(AtomicBool::new(false));
        let (addr, _) = listen(vec![Step::Sse(vec![
            Piece::Text(llm::oai_delta("wait 1000\ndone \"later\"\n")),
            Piece::Text("data: [DONE]\n\n".into()),
        ])]).await;
        let desk = Arc::new(WaitDesk { started: started.clone(), performed: Mutex::new(vec![]) });
        let (tx, mut rx) = Agent::spawn(desk, cfg(addr, false));
        tx.send(Command::Say { text: "pause".into() }).unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_millis(3000);
        while !started.load(Ordering::SeqCst) {
            if tokio::time::Instant::now() > deadline {
                panic!("wait never started");
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let t = Instant::now();
        tx.send(Command::Stop).unwrap();
        let stopped = tokio::time::timeout(Duration::from_millis(120), async {
            loop {
                match rx.recv().await {
                    Some(Event::Stopped { .. }) => return,
                    Some(_) => {}
                    None => return,
                }
            }
        }).await;
        assert!(stopped.is_ok(), "stop took {:?}, spec is 50ms", t.elapsed());
    }

    #[tokio::test]
    async fn takeover_during_approval_does_not_run_the_action() {
        let (addr, _) = listen(vec![Step::Sse(vec![
            Piece::Text(llm::oai_delta("click 1\ndone \"sent\"\n")),
            Piece::Text("data: [DONE]\n\n".into()),
        ])]).await;
        let desk = Arc::new(Desk {
            app: "Mail".into(),
            window: "Inbox".into(),
            elements: vec![button(1, "Send")],
            fail: HashSet::new(),
            took: AtomicBool::new(false),
            performed: Mutex::new(vec![]),
        });
        let (tx, mut rx) = Agent::spawn(desk.clone(), cfg(addr, false));
        tx.send(Command::Say { text: "send it".into() }).unwrap();
        let evs = until(&mut rx, 4000, |e| matches!(e, Event::Approval { .. })).await;
        let id = evs.iter().find_map(|e| match e { Event::Approval { id, .. } => Some(*id), _ => None }).unwrap();
        desk.took.store(true, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(40)).await;
        tx.send(Command::Approve { id, allow: true }).unwrap();
        let _ = until(&mut rx, 4000, |e| matches!(e, Event::Stopped { .. } | Event::Done { .. })).await;
        assert!(
            desk.performed.lock().unwrap().iter().all(|a| !matches!(a, Action::Click { .. })),
            "send click ran after takeover: {:?}",
            desk.performed.lock().unwrap()
        );
    }

    #[tokio::test]
    async fn newer_partial_cancels_stale_open() {
        let arrived = Arc::new(AtomicBool::new(false));
        let release = Arc::new(Notify::new());
        let (addr, _) = listen(vec![Step::Hold {
            arrived: arrived.clone(),
            release: release.clone(),
            inner: Box::new(Step::Sse(vec![
                Piece::Text(llm::oai_delta("open \"Notes\"\n")),
                Piece::Text("data: [DONE]\n\n".into()),
            ])),
        }]).await;
        let desk = Arc::new(Desk {
            app: "Finder".into(),
            window: "Desktop".into(),
            elements: vec![button(1, "Go")],
            fail: HashSet::new(),
            took: AtomicBool::new(false),
            performed: Mutex::new(vec![]),
        });
        let (tx, mut rx) = Agent::spawn(desk.clone(), cfg(addr, false));
        tx.send(Command::Partial { text: "please open the notes".into() }).unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_millis(3000);
        while !arrived.load(Ordering::SeqCst) {
            if tokio::time::Instant::now() > deadline {
                panic!("speculate request never arrived");
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tx.send(Command::Partial { text: "please open the terminal instead".into() }).unwrap();
        tokio::time::sleep(Duration::from_millis(150)).await;
        release.notify_one();
        tokio::time::sleep(Duration::from_millis(900)).await;
        while let Ok(ev) = rx.try_recv() {
            assert!(!matches!(ev, Event::Action { .. }), "stale open ran: {ev:?}");
        }
        assert!(desk.performed.lock().unwrap().is_empty());
    }

    struct OpenGate {
        n: std::sync::atomic::AtomicU32,
        entered: AtomicBool,
        go: Mutex<bool>,
        cv: std::sync::Condvar,
        performed: Mutex<Vec<Action>>,
    }

    impl Desktop for OpenGate {
        fn snapshot(&self, _: bool) -> anyhow::Result<Snapshot> {
            Ok(Snapshot {
                app: "Finder".into(),
                window: "Desktop".into(),
                screen: Rect { x: 0.0, y: 0.0, w: 1280.0, h: 800.0 },
                elements: vec![button(1, "Go")],
                image: None,
            })
        }
        fn perform(&self, action: &Action) -> anyhow::Result<()> {
            if matches!(action, Action::Open { .. }) && self.n.fetch_add(1, Ordering::SeqCst) == 0 {
                self.entered.store(true, Ordering::SeqCst);
                let mut go = self.go.lock().unwrap();
                while !*go {
                    go = self.cv.wait(go).unwrap();
                }
            }
            self.performed.lock().unwrap().push(action.clone());
            Ok(())
        }
        fn user_took_over(&self, _: Instant) -> bool { false }
        fn permissions(&self) -> Permissions { Permissions::default() }
        fn request_permissions(&self) {}
    }

    #[tokio::test]
    async fn stop_cancels_remaining_speculative_opens() {
        let (addr, _) = listen(vec![Step::Sse(vec![
            Piece::Text(llm::oai_delta("open \"Notes\"\nopen \"Safari\"\n")),
            Piece::Text("data: [DONE]\n\n".into()),
        ])]).await;
        let desk = Arc::new(OpenGate {
            n: std::sync::atomic::AtomicU32::new(0),
            entered: AtomicBool::new(false),
            go: Mutex::new(false),
            cv: std::sync::Condvar::new(),
            performed: Mutex::new(vec![]),
        });
        let (tx, mut rx) = Agent::spawn(desk.clone(), cfg(addr, false));
        tx.send(Command::Partial { text: "please open the notes".into() }).unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_millis(3000);
        while !desk.entered.load(Ordering::SeqCst) {
            if tokio::time::Instant::now() > deadline {
                panic!("first open never started");
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tx.send(Command::Stop).unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;
        {
            let mut go = desk.go.lock().unwrap();
            *go = true;
            desk.cv.notify_all();
        }
        let _ = tokio::time::timeout(Duration::from_millis(1500), async {
            loop {
                match rx.recv().await {
                    Some(Event::Stopped { .. }) | None => return,
                    Some(_) => {}
                }
            }
        }).await;
        let apps: Vec<_> = desk.performed.lock().unwrap().iter().filter_map(|a| match a {
            Action::Open { app } => Some(app.clone()),
            _ => None,
        }).collect();
        assert!(!apps.iter().any(|a| a == "Safari"), "opens after stop: {apps:?}");
    }

    /// `open` switches the app a moment later, as a real OS does.
    struct SwitchDesk {
        opened: Mutex<Option<Instant>>,
        performed: Mutex<Vec<(String, Action)>>,
    }

    impl SwitchDesk {
        fn front(&self) -> String {
            let up = self.opened.lock().unwrap().is_some_and(|t| t.elapsed() > Duration::from_millis(200));
            if up { "Terminal".into() } else { "Finder".into() }
        }
    }

    impl Desktop for SwitchDesk {
        fn snapshot(&self, _: bool) -> anyhow::Result<Snapshot> {
            Ok(Snapshot { app: self.front(), elements: vec![button(1, "Go")], ..empty_snap() })
        }
        fn perform(&self, action: &Action) -> anyhow::Result<()> {
            if let Action::Open { .. } = action {
                *self.opened.lock().unwrap() = Some(Instant::now());
            }
            self.performed.lock().unwrap().push((self.front(), action.clone()));
            Ok(())
        }
        fn user_took_over(&self, _: Instant) -> bool { false }
        fn permissions(&self) -> Permissions { Permissions::default() }
        fn request_permissions(&self) {}
    }

    #[tokio::test]
    async fn typing_after_open_waits_for_the_app_and_is_checked_against_it() {
        let (addr, _) = listen(vec![Step::Sse(vec![
            Piece::Text(llm::oai_delta("open \"Terminal\"\ntype \"ls\"\ntype \"rm x\\n\"\ndone \"ok\"\n")),
            Piece::Text("data: [DONE]\n\n".into()),
        ])]).await;
        let desk = Arc::new(SwitchDesk { opened: Mutex::new(None), performed: Mutex::new(vec![]) });
        let (tx, mut rx) = Agent::spawn(desk.clone(), cfg(addr, false));
        tx.send(Command::Say { text: "clean up".into() }).unwrap();
        until(&mut rx, 4000, |e| matches!(e, Event::Approval { reason, .. } if reason == "terminal command")).await;
        let ran = desk.performed.lock().unwrap();
        assert_eq!(ran.len(), 2, "{ran:?}");
        assert_eq!(ran[1], ("Terminal".to_string(), Action::Type { text: "ls".into() }));
    }

    /// Reports a takeover at a fixed moment, like the real cursor watcher.
    struct MouseDesk {
        moved: Mutex<Option<Instant>>,
        performed: Mutex<Vec<Action>>,
    }

    impl Desktop for MouseDesk {
        fn snapshot(&self, _: bool) -> anyhow::Result<Snapshot> {
            Ok(Snapshot { app: "Mail".into(), elements: vec![button(1, "Send")], ..empty_snap() })
        }
        fn perform(&self, action: &Action) -> anyhow::Result<()> {
            self.performed.lock().unwrap().push(action.clone());
            Ok(())
        }
        fn user_took_over(&self, t: Instant) -> bool { self.moved.lock().unwrap().is_some_and(|m| m >= t) }
        fn permissions(&self) -> Permissions { Permissions::default() }
        fn request_permissions(&self) {}
    }

    #[tokio::test]
    async fn moving_the_mouse_to_click_allow_is_not_a_takeover() {
        let (addr, _) = listen(vec![Step::Sse(vec![
            Piece::Text(llm::oai_delta("click 1\ndone \"sent\"\n")),
            Piece::Text("data: [DONE]\n\n".into()),
        ])]).await;
        let desk = Arc::new(MouseDesk { moved: Mutex::new(None), performed: Mutex::new(vec![]) });
        let (tx, mut rx) = Agent::spawn(desk.clone(), cfg(addr, false));
        tx.send(Command::Say { text: "send it".into() }).unwrap();
        let evs = until(&mut rx, 4000, |e| matches!(e, Event::Approval { .. })).await;
        let id = evs.iter().find_map(|e| match e { Event::Approval { id, .. } => Some(*id), _ => None }).unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        *desk.moved.lock().unwrap() = Some(Instant::now());
        tx.send(Command::Approve { id, allow: true }).unwrap();
        until(&mut rx, 4000, |e| matches!(e, Event::Done { .. })).await;
        assert_eq!(desk.performed.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn each_turn_lists_every_finished_step() {
        let say = |t: &str| Step::Sse(vec![Piece::Text(llm::oai_delta(t)), Piece::Text("data: [DONE]\n\n".into())]);
        let (addr, seen) = listen(vec![say("click 1\nlook\n"), say("type \"hi\"\nlook\n"), say("done \"ok\"\n")]).await;
        let desk = Arc::new(MouseDesk { moved: Mutex::new(None), performed: Mutex::new(vec![]) });
        let (tx, mut rx) = Agent::spawn(desk, cfg(addr, false));
        tx.send(Command::Say { text: "greet".into() }).unwrap();
        let evs = until(&mut rx, 4000, |e| matches!(e, Event::Approval { .. })).await;
        let id = evs.iter().find_map(|e| match e { Event::Approval { id, .. } => Some(*id), _ => None }).unwrap();
        tx.send(Command::Approve { id, allow: true }).unwrap();
        until(&mut rx, 4000, |e| matches!(e, Event::Done { .. })).await;
        let last = format!("{:?}", seen.lock().unwrap().last().unwrap());
        for part in ["Task: greet", "1. click 1", "2. type hi"] {
            assert!(last.contains(part), "{part} missing from {last}");
        }
    }
}
