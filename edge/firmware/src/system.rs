//! The containers of the device: the ones installed in the image store
//! (contract C4 §2) and the ones that run, and what the development channel
//! may do with them (C5 §8.3). Until the supervisor of C4 decides, every
//! installed container is started at boot and after its install.

use edge_core::instance::StopReason;
use edge_core::store::{self, Image, Kind, Spec, Store};
use edge_proto::TRANSIENT;

use crate::container::{Runner, Status};
use crate::flash::PartitionFlash;

/// An HTTP status and a line for the one who asked.
pub type Refusal = (u16, String);

pub struct System {
    runner: Runner,
    /// `None` on a device whose flash has no partition for it.
    store: Option<Store<PartitionFlash>>,
}

fn refuse<T>(status: u16, why: impl Into<String>) -> Result<T, Refusal> {
    Err((status, why.into()))
}

fn store_failed(e: store::Error) -> Refusal {
    let status = match e {
        store::Error::NoSpace { .. } => 507,
        store::Error::NotFound => 404,
        _ => 500,
    };
    (status, format!("the image store: {e}"))
}

/// The name of the container an image belongs to.
fn name_of(store: &Store<PartitionFlash>, image: &Image) -> Option<String> {
    let manifest = store.manifest(image).ok()?;
    edge_proto::dev_manifest_name(&manifest).map(str::to_string)
}

/// The module of an image, read into memory.
fn module_of(store: &Store<PartitionFlash>, image: &Image) -> Result<Vec<u8>, Refusal> {
    let mut module = Vec::new();
    if module.try_reserve_exact(image.len as usize).is_err() {
        return refuse(507, "no memory for the module");
    }
    module.resize(image.len as usize, 0);
    store.read(image, 0, &mut module).map_err(store_failed)?;
    Ok(module)
}

impl System {
    /// Opens the image store, puts right what a power cut left in it, and
    /// starts the installed containers.
    pub fn boot(runner: Runner) -> System {
        let store = PartitionFlash::find().and_then(|flash| {
            Store::open(flash)
                .map_err(|e| log::error!("[store] not opened: {e}"))
                .ok()
        });
        let Some((mut store, repairs)) = store else {
            log::warn!("[store] no image store: containers cannot be installed");
            return System {
                runner,
                store: None,
            };
        };
        // No swap is ever in progress across a restart yet (C5 §6.3): a
        // staged image beside an installed one is a swap that did not happen.
        let staged: Vec<_> = store
            .images()
            .iter()
            .filter(|i| i.staged)
            .map(|i| i.id)
            .collect();
        for id in &staged {
            if let Err(e) = store.delete(id, true) {
                log::error!("[store] a staged image not deleted: {e}");
            }
        }
        let (free, largest) = store.free();
        log::info!(
            "[store] {} images, {free} of {} pages free ({largest} in a row); erased {} pages, dropped {} corrupt, promoted {}",
            store.images().len(),
            store.pages(),
            repairs.erased,
            repairs.corrupt + staged.len() as u32,
            repairs.promoted,
        );
        let modules: Vec<(u32, Option<String>)> = store
            .images()
            .iter()
            .filter(|i| i.kind == Kind::Module)
            .map(|image| (image.page, name_of(&store, image)))
            .collect();
        let mut system = System {
            runner,
            store: Some(store),
        };
        for (page, name) in modules {
            let Some(name) = name else {
                log::warn!("[store] the image at page {page} has no name");
                continue;
            };
            if let Err((_, why)) = system.start(&name) {
                log::error!("[{name}] not started: {why}");
            }
        }
        system
    }

    fn store(&mut self) -> Result<&mut Store<PartitionFlash>, Refusal> {
        match self.store.as_mut() {
            Some(store) => Ok(store),
            None => refuse(503, "this device has no image store"),
        }
    }

    /// Runs `module` as the transient container, in place of the last.
    pub fn run(&mut self, module: Vec<u8>) -> Result<u32, Refusal> {
        self.runner
            .run(TRANSIENT, module, StopReason::Update)
            .map_err(|why| (400, why))
    }

    /// Installs `module` as the container `name` and starts it. A container
    /// of that name keeps running its version until the new one is stored,
    /// and gets it back if the new one does not start.
    pub fn install(&mut self, name: &str, module: Vec<u8>) -> Result<u32, Refusal> {
        if !edge_proto::valid_name(name) {
            return refuse(400, "not a container name: a lower-case letter, then letters, digits and hyphens, 31 at most, and not `run`");
        }
        if let Some(why) = edge_proto::module_refusal(&module) {
            return refuse(400, format!("the module is not taken: {why}"));
        }
        let id = edge_proto::dev_id(name);
        let digest = store::digest(&module);
        let store = self.store()?;
        let old = store.find(&id, false).cloned();
        if old.as_ref().is_some_and(|old| old.digest == digest) {
            // The module that is installed: the flash is spared the write.
            return self
                .runner
                .run(name, module, StopReason::Operator)
                .map_err(|why| (400, why));
        }
        let spec = Spec {
            kind: Kind::Module,
            staged: old.is_some(),
            id,
            digest,
            manifest: &edge_proto::dev_manifest(name),
            len: module.len() as u32,
        };
        let mut writer = store.install(&spec).map_err(store_failed)?;
        writer.write(&module).map_err(store_failed)?;
        writer.commit().map_err(store_failed)?;

        match self.runner.run(name, module, StopReason::Update) {
            Ok(run) => {
                if old.is_some() {
                    self.store()?.promote(&id).map_err(store_failed)?;
                }
                Ok(run)
            }
            Err(why) => {
                // Not kept: a module that does not start. The version
                // before it, if there was one, runs again, also when the
                // flash refuses the deletion: the next boot deletes a
                // staged image.
                if let Err(e) = self.store()?.delete(&id, old.is_some()) {
                    log::error!("[{name}] the image that did not start not deleted: {e}");
                }
                if old.is_none() {
                    self.runner.forget(name, StopReason::Operator);
                }
                // Unless it still runs: a module refused for memory never
                // stopped it.
                if old.is_some() && !self.runner.runs(name) {
                    if let Err((_, old_why)) = self.start(name) {
                        log::error!("[{name}] the version before not started: {old_why}");
                    }
                }
                refuse(400, why)
            }
        }
    }

    /// Stops the container `name` and deletes its image.
    pub fn uninstall(&mut self, name: &str) -> Result<(), Refusal> {
        let id = edge_proto::dev_id(name);
        if self.store()?.find(&id, false).is_none() {
            return refuse(404, format!("no container `{name}` is installed"));
        }
        self.runner.forget(name, StopReason::Uninstall);
        self.store()?.delete(&id, false).map_err(store_failed)
    }

    /// Starts the installed container `name`, which must not be running.
    pub fn start(&mut self, name: &str) -> Result<u32, Refusal> {
        if self.runner.runs(name) {
            return refuse(409, format!("`{name}` is running"));
        }
        let id = edge_proto::dev_id(name);
        let store = self.store()?;
        let Some(image) = store.find(&id, false).cloned() else {
            return refuse(404, format!("no container `{name}` is installed"));
        };
        let module = module_of(store, &image)?;
        self.runner
            .run(name, module, StopReason::Operator)
            .map_err(|why| (500, why))
    }

    /// Stops the container `name` if it runs.
    pub fn stop(&mut self, name: &str) {
        self.runner.stop(name, StopReason::Operator);
    }

    /// One line for each container that is installed or has run.
    pub fn containers(&self) -> String {
        let ran = self.runner.list();
        let state = |name: &str| {
            let status = ran.iter().find(|(known, _)| *known == name);
            match status.map_or(Status::Idle, |(_, status)| *status) {
                Status::Idle => "state=idle".to_string(),
                Status::Running { run } => format!("state=running run={run}"),
                Status::Exited { run, code } => format!("state=exited run={run} code={code}"),
            }
        };
        let mut text = String::new();
        let mut installed = Vec::new();
        if let Some(store) = &self.store {
            for image in store.images() {
                let Some(name) = name_of(store, image) else {
                    continue;
                };
                text += &format!(
                    "name={name} {} installed=yes size={} pages={} digest={}\n",
                    state(&name),
                    image.len,
                    image.pages,
                    edge_proto::hex(&image.digest[..6]),
                );
                installed.push(name);
            }
        }
        for (name, _) in ran
            .iter()
            .filter(|(name, _)| !installed.iter().any(|i| i == name))
        {
            text += &format!("name={name} {} installed=no\n", state(name));
        }
        text
    }

    /// Lines for `/v1/info` about the image store.
    pub fn store_info(&self) -> String {
        self.store.as_ref().map_or(String::new(), |store| {
            let (free, largest) = store.free();
            format!(
                "store_pages={}\nstore_free_pages={free}\nstore_largest_run={largest}\n",
                store.pages()
            )
        })
    }
}
