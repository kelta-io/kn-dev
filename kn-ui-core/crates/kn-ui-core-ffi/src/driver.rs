//! The Rust driver for native hosts (kn-dev spec p2/46 R15; p8/02 R12, §9): the core's effects as
//! calls on one foreign trait [`Host`], its patches on a [`PatchSink`], and the loop that answers
//! them, [`UiCore::run`]. No tokio and no executor of its own: `run` is an `async` uniffi method,
//! so the foreign language's executor (Swift's `CoreActor` task) polls it, and the pending foreign
//! calls sit in one `FuturesUnordered`. `cancel {id}` drops that call's future, which uniffi turns
//! into the foreign task's cancellation.
//!
//! Every effect with an `id` but `cancel` is answered (`http`, `upload`, `timer`, `confirm`,
//! `files.*`, the device effects): [`Host::answer`] gets the effect's JSON and returns its
//! `result`. Every other effect is one-way (`navigate`, `openExternal`, `toast`, `focus`,
//! `realtime.send`, `theme.apply`, `signedOut`, `inert`): [`Host::send`]. One method per kind
//! would only repeat the effect schema in the trait; the effect's `kind` names it.

use std::collections::BTreeMap;
use std::sync::Arc;

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use futures::future::{AbortHandle, Abortable, BoxFuture};
use futures::stream::{FuturesUnordered, StreamExt};
use futures::{FutureExt, select};
use serde_json::{Map, Value};

use crate::{CoreError, UiCore, parse};

/// The host's side of the effect loop (R15).
#[uniffi::export(with_foreign)]
#[async_trait::async_trait]
pub trait Host: Send + Sync {
    /// Carries out an answered effect (`core-effect.v1` JSON) and returns its answer's `result`
    /// (`{status, headers, body}`, `{failure}`, `{fired: true}`, `{confirmed}`, a pick's files…).
    async fn answer(&self, effect: String) -> String;
    /// Carries out a one-way effect (`core-effect.v1` JSON).
    fn send(&self, effect: String);
    /// The time now, RFC 3339 (R12): every input is handled at it.
    fn now(&self) -> String;
}

/// Where the core's patches go (`render-patch.v1` JSON, one per session per input).
#[uniffi::export(with_foreign)]
pub trait PatchSink: Send + Sync {
    /// Applies one patch to the host's node store.
    fn apply(&self, patch: String);
}

/// The attached host: its effects queue until [`UiCore::run`] takes them.
pub(crate) struct Attached {
    host: Arc<dyn Host>,
    sink: Arc<dyn PatchSink>,
    effects: UnboundedSender<Value>,
    queue: Option<UnboundedReceiver<Value>>,
}

/// The host, the sink and the effect queue's sender, as `attached` answers them.
type Wiring = (Arc<dyn Host>, Arc<dyn PatchSink>, UnboundedSender<Value>);

type Pending = FuturesUnordered<BoxFuture<'static, (String, Option<String>)>>;

fn effect_id(effect: &Value) -> Option<String> {
    effect.get("id").and_then(Value::as_str).map(str::to_owned)
}

impl UiCore {
    fn attached(&self) -> Result<Wiring, CoreError> {
        let driver = self.driver.lock().map_err(|_| CoreError::Poisoned)?;
        let attached = driver.as_ref().ok_or(CoreError::NotAttached)?;
        Ok((
            Arc::clone(&attached.host),
            Arc::clone(&attached.sink),
            attached.effects.clone(),
        ))
    }

    /// One input through the core at the host's `now`: its patches to the sink, its effects to the
    /// queue. Answers the patches' sessions.
    pub(crate) fn input(&self, input: &Value) -> Result<Vec<String>, CoreError> {
        let (host, sink, effects) = self.attached()?;
        let now = host.now();
        let output = {
            let mut core = self.core.lock().map_err(|_| CoreError::Poisoned)?;
            core.handle(input, Some(&now))
        };
        let sessions = output
            .patches
            .iter()
            .filter_map(|patch| {
                patch
                    .get("session")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .collect();
        for patch in &output.patches {
            sink.apply(patch.to_string());
        }
        for effect in output.effects {
            // The receiver is gone only after `stop`: the effect has no one to run it.
            let _ = effects.unbounded_send(effect);
        }
        Ok(sessions)
    }

    fn start(
        &self,
        host: &Arc<dyn Host>,
        effect: Value,
        pending: &mut Pending,
        aborts: &mut BTreeMap<String, AbortHandle>,
    ) {
        let kind = effect
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match (kind, effect_id(&effect)) {
            ("cancel", Some(id)) => {
                if let Some(abort) = aborts.remove(&id) {
                    abort.abort();
                }
            }
            (_, Some(id)) => {
                let (abort, registration) = AbortHandle::new_pair();
                aborts.insert(id.clone(), abort);
                let host = Arc::clone(host);
                let call = Abortable::new(
                    async move { host.answer(effect.to_string()).await },
                    registration,
                );
                pending.push(async move { (id, call.await.ok()) }.boxed());
            }
            _ => host.send(effect.to_string()),
        }
    }

    /// An answer the host returned, as the core's `answer` input; a result that is not a JSON
    /// object is a network failure.
    fn answered(&self, id: String, result: &str) -> Result<(), CoreError> {
        let result = serde_json::from_str::<Value>(result)
            .ok()
            .filter(Value::is_object)
            .unwrap_or_else(|| serde_json::json!({"failure": "network"}));
        let mut input = Map::new();
        input.insert("kind".into(), Value::from("answer"));
        input.insert("id".into(), Value::from(id));
        input.insert("result".into(), result);
        self.input(&Value::Object(input)).map(drop)
    }
}

#[uniffi::export]
impl UiCore {
    /// Gives the core its host and patch sink (R15). Inputs may follow at once; their effects
    /// wait for [`UiCore::run`].
    pub fn attach(&self, host: Arc<dyn Host>, sink: Arc<dyn PatchSink>) -> Result<(), CoreError> {
        let (effects, queue) = unbounded();
        *self.driver.lock().map_err(|_| CoreError::Poisoned)? = Some(Attached {
            host,
            sink,
            effects,
            queue: Some(queue),
        });
        Ok(())
    }

    /// The effect loop: runs every queued effect on the host and hands each answer back, until
    /// [`UiCore::stop`]. Concurrent answers complete in any order; a `cancel` drops its call.
    pub async fn run(&self) -> Result<(), CoreError> {
        let (host, queue) = {
            let mut driver = self.driver.lock().map_err(|_| CoreError::Poisoned)?;
            let attached = driver.as_mut().ok_or(CoreError::NotAttached)?;
            (Arc::clone(&attached.host), attached.queue.take())
        };
        let Some(mut queue) = queue else {
            return Err(CoreError::Running);
        };
        let mut pending: Pending = FuturesUnordered::new();
        let mut aborts = BTreeMap::new();
        loop {
            select! {
                effect = queue.next() => match effect {
                    Some(effect) => self.start(&host, effect, &mut pending, &mut aborts),
                    None => break,
                },
                done = pending.select_next_some() => {
                    let (id, result) = done;
                    aborts.remove(&id);
                    if let Some(result) = result {
                        self.answered(id, &result)?;
                    }
                },
            }
        }
        Ok(())
    }

    /// Ends the loop: every pending call is dropped, and the host detached.
    pub fn stop(&self) -> Result<(), CoreError> {
        self.driver.lock().map_err(|_| CoreError::Poisoned)?.take();
        Ok(())
    }

    /// One `core-input.v1` document through the driver: a `manifest`, `context` or `realtime`
    /// input (R36, R39, R40).
    pub fn send(&self, input: String) -> Result<(), CoreError> {
        self.input(&parse(&input, "the input")?).map(drop)
    }

    /// Opens a view (`{target, sizeClass, area?, preview?}`: an `open` input without its kind);
    /// its first patch is on the sink.
    pub fn open(self: Arc<Self>, open: String) -> Result<Arc<ViewSession>, CoreError> {
        let mut input = match parse(&open, "the open input")? {
            Value::Object(input) => input,
            _ => {
                return Err(CoreError::Json {
                    what: "the open input".into(),
                });
            }
        };
        input.insert("kind".into(), Value::from("open"));
        let session = self
            .input(&Value::Object(input))?
            .into_iter()
            .next()
            .ok_or(CoreError::NotAttached)?;
        Ok(Arc::new(ViewSession {
            core: self,
            session,
        }))
    }
}

/// One open view (R15, p8/02 §9): its renderer's events, its size class and its close.
#[derive(uniffi::Object)]
pub struct ViewSession {
    core: Arc<UiCore>,
    session: String,
}

impl ViewSession {
    fn send(&self, mut input: Map<String, Value>) -> Result<(), CoreError> {
        input.insert("session".into(), Value::from(self.session.as_str()));
        self.core.input(&Value::Object(input)).map(drop)
    }
}

#[uniffi::export]
impl ViewSession {
    /// The session's id (`s<n>`), as its patches name it.
    pub fn id(&self) -> String {
        self.session.clone()
    }

    /// A renderer event (`{generation, node, name, payload?}`: an `event` input without its kind
    /// and session).
    pub fn dispatch(&self, event: String) -> Result<(), CoreError> {
        let Value::Object(mut input) = parse(&event, "the event")? else {
            return Err(CoreError::Json {
                what: "the event".into(),
            });
        };
        input.insert("kind".into(), Value::from("event"));
        self.send(input)
    }

    /// The session's size class changed (R39): `compact`, `regular` or `wide`.
    pub fn resize(&self, size_class: String) -> Result<(), CoreError> {
        let mut input = Map::new();
        input.insert("kind".into(), Value::from("resize"));
        input.insert("sizeClass".into(), Value::from(size_class));
        self.send(input)
    }

    /// Closes the view: its reads are cancelled and its watch ends.
    pub fn close(&self) -> Result<(), CoreError> {
        let mut input = Map::new();
        input.insert("kind".into(), Value::from("close"));
        self.send(input)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use futures::channel::oneshot;
    use futures::executor::LocalPool;
    use futures::task::LocalSpawnExt;
    use serde_json::json;

    use super::*;

    /// A host whose answers the test gives by hand, one per effect id.
    #[derive(Default)]
    struct Hand {
        waiting: Mutex<BTreeMap<String, oneshot::Sender<String>>>,
        sent: Mutex<Vec<Value>>,
        asked: Mutex<Vec<Value>>,
        dropped: AtomicUsize,
    }

    struct Dropped<'a>(&'a AtomicUsize, bool);

    impl Drop for Dropped<'_> {
        fn drop(&mut self) {
            if !self.1 {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    #[async_trait::async_trait]
    impl Host for Hand {
        async fn answer(&self, effect: String) -> String {
            let effect: Value = serde_json::from_str(&effect).expect("JSON");
            let (tx, rx) = oneshot::channel();
            let id = effect["id"].as_str().expect("id").to_owned();
            self.asked.lock().expect("lock").push(effect);
            self.waiting.lock().expect("lock").insert(id, tx);
            let mut guard = Dropped(&self.dropped, false);
            let answer = rx.await.unwrap_or_default();
            guard.1 = true;
            answer
        }

        fn send(&self, effect: String) {
            self.sent
                .lock()
                .expect("lock")
                .push(serde_json::from_str(&effect).expect("JSON"));
        }

        fn now(&self) -> String {
            "2026-03-31T12:00:00Z".into()
        }
    }

    impl Hand {
        fn give(&self, id: &str, result: Value) {
            let sender = self
                .waiting
                .lock()
                .expect("lock")
                .remove(id)
                .expect("asked");
            sender.send(result.to_string()).expect("waiting");
        }

        fn asked(&self, kind: &str) -> Vec<String> {
            self.asked
                .lock()
                .expect("lock")
                .iter()
                .filter(|effect| effect["kind"] == kind)
                .map(|effect| effect["id"].as_str().expect("id").to_owned())
                .collect()
        }
    }

    #[derive(Default)]
    struct Patches(Mutex<Vec<Value>>);

    impl PatchSink for Patches {
        fn apply(&self, patch: String) {
            self.0
                .lock()
                .expect("lock")
                .push(serde_json::from_str(&patch).expect("JSON"));
        }
    }

    const FIXTURE: &str =
        include_str!("../../../../kn-protocol/ui/conformance/render/bindings/kinds.json");

    fn core() -> (Arc<UiCore>, Arc<Hand>, Arc<Patches>) {
        let fixture: Value = serde_json::from_str(FIXTURE).expect("fixture");
        let core = Arc::new(
            UiCore::new(
                fixture["catalog"].to_string(),
                fixture["manifest"].to_string(),
                fixture["context"].to_string(),
                None,
            )
            .expect("a core"),
        );
        let host = Arc::new(Hand::default());
        let sink = Arc::new(Patches::default());
        core.attach(host.clone(), sink.clone()).expect("attached");
        (core, host, sink)
    }

    fn ack() -> String {
        json!({"kind": "realtime", "frame": {"type": "view.subscribed", "subscriptionId": "00000000-0000-4000-8000-000000000001", "watchGeneration": "0190a0c0-0000-7000-8000-0000000000aa", "sequence": "1"}}).to_string()
    }

    #[test]
    fn driver_runs_effects_concurrently_without_tokio() {
        let fixture: Value = serde_json::from_str(FIXTURE).expect("fixture");
        let (core, host, sink) = core();
        let mut pool = LocalPool::new();
        let runner = Arc::clone(&core);
        pool.spawner()
            .spawn_local(async move { runner.run().await.expect("ran") })
            .expect("spawned");
        let session = Arc::clone(&core)
            .open(
                json!({"target": fixture["steps"][0]["input"]["target"], "sizeClass": "regular"})
                    .to_string(),
            )
            .expect("opened");
        assert_eq!(session.id(), "s1");
        pool.run_until_stalled();
        assert!(
            host.sent
                .lock()
                .expect("lock")
                .iter()
                .any(|e| e["kind"] == "realtime.send")
        );
        core.send(ack()).expect("ack");
        pool.run_until_stalled();
        let render = fixture["steps"][2]["input"]["result"].clone();
        host.give(&host.asked("http")[0], render);
        pool.run_until_stalled();
        // The render's source read and the guard timers are out at once; the read answers first.
        let reads = host.asked("http");
        assert_eq!(reads.len(), 2);
        assert!(host.asked("timer").len() >= 2);
        host.give(&reads[1], fixture["steps"][3]["input"]["result"].clone());
        pool.run_until_stalled();
        let tree = core.tree("s1".into()).expect("tree").expect("a tree");
        assert!(tree.contains("First"), "{tree}");
        assert!(sink.0.lock().expect("lock").len() >= 2);
        session.close().expect("closed");
        core.stop().expect("stopped");
        pool.run_until_stalled();
    }

    #[test]
    fn cancel_drops_the_foreign_future() {
        let fixture: Value = serde_json::from_str(FIXTURE).expect("fixture");
        let (core, host, _sink) = core();
        let mut pool = LocalPool::new();
        let runner = Arc::clone(&core);
        pool.spawner()
            .spawn_local(async move { runner.run().await.expect("ran") })
            .expect("spawned");
        let session = Arc::clone(&core)
            .open(
                json!({"target": fixture["steps"][0]["input"]["target"], "sizeClass": "regular"})
                    .to_string(),
            )
            .expect("opened");
        core.send(ack()).expect("ack");
        pool.run_until_stalled();
        assert_eq!(host.asked("http").len(), 1);
        // The render read's guard fires first: the core cancels the read, and its call is dropped.
        let guard = host.asked("timer").last().cloned().expect("a guard");
        host.give(&guard, json!({"fired": true}));
        pool.run_until_stalled();
        assert_eq!(host.dropped.load(Ordering::SeqCst), 1);
        session.close().expect("closed");
        core.stop().expect("stopped");
        pool.run_until_stalled();
    }

    #[test]
    fn inputs_need_a_host() {
        let core = Arc::new(
            UiCore::new(
                "[]".into(),
                "{}".into(),
                r#"{"now":"2026-11-28T00:00:00Z","timeZone":"UTC","locale":"en","renderer":"apple"}"#.into(),
                None,
            )
            .expect("a core"),
        );
        assert!(matches!(core.send(ack()), Err(CoreError::NotAttached)));
        assert!(matches!(
            futures::executor::block_on(core.run()),
            Err(CoreError::NotAttached)
        ));
    }
}
