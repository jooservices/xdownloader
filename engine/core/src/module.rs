//! How a part joins the engine, fails alone and leaves again.
use crate::{
    control::{Downloads, Events, Gate, LanePolicy, New, Secrets, Snapshot, Target},
    files::Files,
    lane::Lane,
    source::{Fit, Item, Request, Resolver, Source},
    step::Step,
};
use async_trait::async_trait;
use std::{sync::Arc, time::Duration};
use tokio::{sync::watch, task::JoinHandle};

/// What a module says about itself.
#[derive(Clone, Copy, Debug)]
pub struct Manifest {
    /// Stable id, unique in the engine; also the prefix of its tables.
    pub id: &'static str,
    /// Ids of modules that must run first.
    pub requires: &'static [&'static str],
    /// Names clients can ask for, for example `torrent.create`.
    pub capabilities: &'static [&'static str],
    /// JSON Schema of its settings.
    pub settings_schema: &'static str,
}
/// Why a module did not start.
#[derive(Debug)]
pub struct ModuleError(pub String);
/// What a module adds. Kept apart until it started, so a failed module leaves nothing behind.
#[derive(Default)]
pub struct Contributions {
    /// Ways to get data.
    pub sources: Vec<Arc<dyn Source>>,
    /// Ways to find links.
    pub resolvers: Vec<Arc<dyn Resolver>>,
    /// Ways through the network.
    pub lanes: Vec<Arc<dyn Lane>>,
    /// Things to do afterwards.
    pub steps: Vec<Arc<dyn Step>>,
    /// Questions before a start.
    pub gates: Vec<Arc<dyn Gate>>,
    /// Rules for lanes.
    pub lane_policies: Vec<Arc<dyn LanePolicy>>,
    /// Rules for the place of a file.
    pub placers: Vec<Arc<dyn Placer>>,
    /// The long-running tasks the module spawned. The runtime watches each one: when it panics the
    /// module is marked failed and started again. A task that ends or is aborted is no crash.
    pub tasks: Vec<JoinHandle<()>>,
}
/// Chooses the folder when the user did not. Asked once, after the source told the name and before the first byte is written.
#[async_trait]
pub trait Placer: Send + Sync {
    /// `None`: no opinion. The first answer wins; without one the default folder is used.
    async fn place(&self, new: &New, item: &Item) -> Option<Target>;
}
/// What the engine lends to a module.
#[derive(Clone)]
pub struct Context {
    /// To listen and to tell.
    pub events: Events,
    /// To command the core.
    pub downloads: Arc<dyn Downloads>,
    /// Passwords.
    pub secrets: Arc<dyn Secrets>,
    /// The disk.
    pub files: Arc<dyn Files>,
    /// Settings of this module; changes arrive without a restart.
    pub settings: watch::Receiver<serde_json::Value>,
}
/// One replaceable part of the engine.
#[async_trait]
pub trait Module: Send + Sync {
    /// Same answer every time.
    fn manifest(&self) -> Manifest;
    /// Starts and returns what it adds.
    async fn start(&self, cx: Context) -> Result<Contributions, ModuleError>;
    /// Ends its tasks within [`STOP_LIMIT`].
    async fn stop(&self) {}
}
/// A module that needs longer is left behind.
pub const STOP_LIMIT: Duration = Duration::from_secs(5);
/// Why no source was chosen.
#[derive(Debug, PartialEq, Eq)]
pub enum Choice {
    /// Nothing can load this link: `source.unsupported`.
    Nothing,
    /// Several fit equally well: `source.ambiguous`. A fault of the modules, found by a test and never guessed.
    Ambiguous(Vec<String>),
}
struct Running {
    man: Manifest,
    module: Arc<dyn Module>,
    adds: Contributions,
}
/// Each module keeps its own part, so one can be switched off without touching the rest.
#[derive(Default)]
pub struct Registry {
    up: Vec<Running>,
    /// Modules that did not start, with the reason.
    pub failed: Vec<(&'static str, String)>,
}
impl Registry {
    /// Starts all modules, whatever their order: first those that need nothing. Equal ids and circles are refused.
    pub async fn start(modules: Vec<Arc<dyn Module>>, cx: Context) -> Self {
        let mut r = Self::default();
        let mut wait = modules;
        loop {
            let known: Vec<_> = r.up.iter().map(|u| u.man.id).collect();
            let (ready, rest): (Vec<_>, Vec<_>) = wait
                .into_iter()
                .partition(|m| m.manifest().requires.iter().all(|n| known.contains(n)));
            if ready.is_empty() {
                wait = rest;
                break;
            }
            for m in ready {
                r.add(m, cx.clone()).await;
            }
            wait = rest;
        }
        for m in wait {
            r.add(m, cx.clone()).await;
        }
        r
    }
    /// Starts one module while the engine runs.
    pub async fn add(&mut self, module: Arc<dyn Module>, cx: Context) {
        let man = module.manifest();
        self.failed.retain(|f| f.0 != man.id);
        if self.up.iter().any(|u| u.man.id == man.id) {
            self.failed.push((man.id, "id is taken".into()));
            return;
        }
        if let Some(n) = man
            .requires
            .iter()
            .find(|n| !self.up.iter().any(|u| u.man.id == **n))
        {
            self.failed.push((man.id, format!("needs {n}")));
            return;
        }
        let m = module.clone();
        match tokio::spawn(async move { m.start(cx).await }).await {
            Ok(Ok(adds)) => self.up.push(Running { man, module, adds }),
            Ok(Err(e)) => self.failed.push((man.id, e.0)),
            Err(e) => self.failed.push((man.id, format!("crashed: {e}"))),
        }
    }
    /// Stops a module after the ones that need it, and returns what stopped. A module that hangs or panics is dropped all the same.
    pub async fn stop(&mut self, id: &str) -> Vec<&'static str> {
        let mut gone = vec![id.to_owned()];
        while let Some(u) = self.up.iter().find(|u| {
            !gone.iter().any(|g| g == u.man.id)
                && u.man.requires.iter().any(|r| gone.iter().any(|g| g == r))
        }) {
            gone.push(u.man.id.to_owned());
        }
        let mut out = vec![];
        for g in gone.iter().rev() {
            if let Some(i) = self.up.iter().position(|u| u.man.id == g) {
                let u = self.up.remove(i);
                let module = u.module.clone();
                let _ = tokio::time::timeout(
                    STOP_LIMIT,
                    tokio::spawn(async move { module.stop().await }),
                )
                .await;
                out.push(u.man.id);
            }
        }
        out
    }
    /// Hands over the tasks that the running modules declared in [`Contributions::tasks`], each
    /// with the id of its module. Every task is handed over once.
    pub fn take_tasks(&mut self) -> Vec<(&'static str, JoinHandle<()>)> {
        let mut taken = Vec::new();
        for running in &mut self.up {
            let id = running.man.id;
            taken.extend(running.adds.tasks.drain(..).map(|task| (id, task)));
        }
        taken
    }
    /// What the running modules say about themselves, in the order they started.
    pub fn manifests(&self) -> impl Iterator<Item = Manifest> + '_ {
        self.up.iter().map(|u| u.man)
    }
    /// Contributions of all running modules.
    pub fn adds(&self) -> impl Iterator<Item = &Contributions> {
        self.up.iter().map(|u| &u.adds)
    }
    /// Folder for a download whose user did not choose one; the first answer in the order of the modules.
    pub async fn place(&self, new: &New, item: &Item) -> Option<Target> {
        for placer in self.adds().flat_map(|a| &a.placers) {
            if let Some(target) = placer.place(new, item).await {
                return Some(target);
            }
        }
        None
    }
    /// The one source for a link.
    pub fn source(&self, req: &Request) -> Result<&Arc<dyn Source>, Choice> {
        let fits: Vec<_> = self
            .adds()
            .flat_map(|a| &a.sources)
            .map(|s| (s.fit(req), s))
            .filter(|(f, _)| *f != Fit::No)
            .collect();
        let best = fits.iter().map(|(f, _)| *f).max().ok_or(Choice::Nothing)?;
        let top: Vec<_> = fits
            .into_iter()
            .filter(|(f, _)| *f == best)
            .map(|(_, s)| s)
            .collect();
        if let [one] = top[..] {
            return Ok(one);
        }
        let mut ids: Vec<_> = top.iter().map(|s| s.id().to_owned()).collect();
        ids.sort();
        Err(Choice::Ambiguous(ids))
    }
    /// Lanes this download may use. Every policy must agree; a lane that one of them leaves out is not used.
    pub async fn lanes(&self, d: &Snapshot) -> Vec<&Arc<dyn Lane>> {
        let mut ok: Vec<_> = self.adds().flat_map(|a| &a.lanes).collect();
        for p in self.adds().flat_map(|a| &a.lane_policies) {
            if let Some(only) = p.allowed(d).await {
                ok.retain(|l| only.iter().any(|o| o == l.id()));
            }
        }
        ok
    }
}
