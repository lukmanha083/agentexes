//! The containers of the device: the ones installed in the image store
//! (contract C4 §2) and the ones that run, and what the development channel
//! may do with them (C5 §8.3). A container is what its manifest says (C1):
//! its name and identity, its limits, and whether a boot or its install
//! starts it. Until the supervisor of C4 there is nothing else that starts
//! one, and nothing that starts one again.

use edge_core::cbor;
use edge_core::instance::StopReason;
use edge_core::manifest::{self, Host, Manifest, Trigger};
use edge_core::store::{self, Image, Kind, Spec, Store};
use edge_proto::{MAX_MODULE, TRANSIENT};

use crate::container::{Runner, Start, Status};
use crate::flash::PartitionFlash;
use crate::{kv, logbuf};

/// An HTTP status and a line for the one who asked.
pub type Refusal = (u16, String);

/// What this firmware runs (C1 §3): runtime ABI 1.0, bytecode only.
const HOST: Host<'static> = Host {
    abi: (1, 0),
    aot: None,
    // The goal will say which (C6 §4.2); until it does, none.
    untrusted_pins: Some(&[]),
};

pub struct System {
    runner: Runner,
    /// `None` on a device whose flash has no partition for it.
    store: Option<Store<PartitionFlash>>,
    /// The identity of the container that was last run and not installed.
    transient: Option<[u8; 16]>,
    /// Whether it is known which containers are installed: not when the
    /// image store is there and did not open, and then no key-value
    /// store is deleted for being nobody's.
    known: bool,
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

/// An installed container: its image, and what the image's manifest says.
struct Installed {
    image: Image,
    /// The name it is known by: its manifest's, or the one an earlier
    /// firmware stored for it.
    name: String,
    /// `None` for an image whose manifest this firmware does not read: it
    /// is listed and can be uninstalled, and does not run.
    manifest: Option<Manifest>,
}

/// The installed containers, as the store has them now.
fn installed(store: &Store<PartitionFlash>) -> Vec<Installed> {
    store
        .images()
        .iter()
        .filter(|image| image.kind == Kind::Module && !image.staged)
        .filter_map(|image| {
            let bytes = store.manifest(image).ok()?;
            let manifest = Manifest::decode(&bytes).ok();
            let name = match &manifest {
                Some(manifest) => manifest.name.clone(),
                None => edge_proto::dev_manifest_name(&bytes)?.to_string(),
            };
            Some(Installed {
                image: image.clone(),
                name,
                manifest,
            })
        })
        .collect()
}

/// What a `PUT` of the development channel carries: a manifest, then the
/// module it names (C5 §8.3). Checks what can be checked without the
/// store: V1 to V9, and V10 as far as it goes without signatures.
fn unpack(mut body: Vec<u8>) -> Result<(Manifest, Vec<u8>, Vec<u8>), Refusal> {
    // Where the manifest ends is where its one CBOR value ends. No more
    // is read for it than a manifest may be: what follows is the module's.
    let most = &body[..body.len().min(manifest::MAX_BYTES)];
    let len = match cbor::decode_within(most, true, manifest::MAX_VALUES) {
        Ok((_, len)) => len,
        Err(e) => {
            return refuse(
                400,
                format!("V1: the request does not begin with a manifest: {e}"),
            );
        }
    };
    let bytes = body[..len].to_vec();
    body.drain(..len);
    let module = body;
    if module.len() > MAX_MODULE {
        return refuse(413, format!("a module is at most {MAX_MODULE} bytes"));
    }
    let manifest = Manifest::decode(&bytes)
        .and_then(|manifest| {
            manifest.check_host(HOST)?;
            manifest.check_module(&module)?;
            manifest.check_imports(edge_proto::module_capabilities(&module))?;
            manifest.check_unsigned()?;
            Ok(manifest)
        })
        .map_err(|refusal| (400, refusal.to_string()))?;
    if let Some(why) = edge_proto::module_refusal(&module) {
        return refuse(400, format!("the module is not taken: {why}"));
    }
    Ok((manifest, bytes, module))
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
        let flash = PartitionFlash::find();
        // Without a partition for it, no container is installed.
        let known = flash.is_none();
        let store = flash.and_then(|flash| {
            Store::open(flash)
                .map_err(|e| log::error!("[store] not opened: {e}"))
                .ok()
        });
        let Some((mut store, repairs)) = store else {
            log::warn!("[store] no image store: containers cannot be installed");
            let mut system = System {
                runner,
                store: None,
                transient: None,
                known,
            };
            system.sweep(None);
            return system;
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
        let found = installed(&store);
        let mut system = System {
            runner,
            store: Some(store),
            transient: None,
            known: true,
        };
        system.sweep(None);
        for container in found {
            let name = &container.name;
            match container.manifest {
                None => log::warn!(
                    "[{name}] not started: its manifest is not one this firmware reads; install it again"
                ),
                Some(manifest) if !manifest.start.at_boot() => {
                    log::info!("[{name}] not started: no trigger of it is a boot");
                }
                Some(_) => {
                    if let Err((_, why)) = system.start(name) {
                        log::error!("[{name}] not started: {why}");
                    }
                }
            }
        }
        system
    }

    /// The installed container `name`.
    fn installed(&mut self, name: &str) -> Result<Installed, Refusal> {
        let found = installed(self.store()?);
        match found.into_iter().find(|container| container.name == name) {
            Some(container) => Ok(container),
            None => refuse(404, format!("no container `{name}` is installed")),
        }
    }

    fn store(&mut self) -> Result<&mut Store<PartitionFlash>, Refusal> {
        match self.store.as_mut() {
            Some(store) => Ok(store),
            None => refuse(503, "this device has no image store"),
        }
    }

    /// Runs the module of `body` as the transient container, in place of
    /// the last, under the limits of its manifest.
    pub fn run(&mut self, body: Vec<u8>) -> Result<u32, Refusal> {
        let (manifest, _, module) = unpack(body)?;
        let start = Start::of(&manifest);
        let run = self
            .runner
            .run(TRANSIENT, module, start, StopReason::Update);
        // The store of what ran before, unless it is installed too, is
        // nobody's now.
        if run.is_ok() {
            self.transient = Some(manifest.id);
            self.sweep(Some(manifest.id));
        }
        run.map_err(|why| (400, why))
    }

    /// Installs the container of `body`, which must be `name`, and starts
    /// it if its manifest has the `install` trigger; run 0 says that it
    /// has not. The version before it keeps running until the new one is
    /// stored, and runs again if the new one does not start.
    pub fn install(&mut self, name: &str, body: Vec<u8>) -> Result<u32, Refusal> {
        let (manifest, bytes, module) = unpack(body)?;
        if manifest.name != name {
            return refuse(
                400,
                format!("the manifest is of `{}`, not of `{name}`", manifest.name),
            );
        }
        if name == TRANSIENT {
            return refuse(
                400,
                format!("`{TRANSIENT}` names what is run and not installed"),
            );
        }
        let (id, start) = (manifest.id, Start::of(&manifest));
        let found = installed(self.store()?);
        // V11 and V12. An image whose manifest is not read has no `seq`,
        // and the identity the store knows it by.
        let beside = found.iter().map(|other| {
            let seq = other.manifest.as_ref().map_or(0, |manifest| manifest.seq);
            (other.name.as_str(), other.image.id, seq)
        });
        manifest
            .check_installed(beside, false)
            .map_err(|refusal| (409, refusal.to_string()))?;
        let old = found.into_iter().find(|other| other.image.id == id);

        let digest = store::digest(&module);
        let store = self.store()?;
        // What is installed already spares the flash the write.
        let same = old.as_ref().is_some_and(|old| {
            old.image.digest == digest && store.manifest(&old.image).is_ok_and(|had| had == bytes)
        });
        let staged = !same && old.is_some();
        if !same {
            let spec = Spec {
                kind: Kind::Module,
                staged,
                id,
                digest,
                manifest: &bytes,
                len: module.len() as u32,
            };
            let mut writer = store.install(&spec).map_err(store_failed)?;
            writer.write(&module).map_err(store_failed)?;
            writer.commit().map_err(store_failed)?;
        }
        // A container that nothing starts now is only stored.
        if !manifest.start.at_install() {
            self.runner.stop(name, StopReason::Update);
            if staged {
                self.store()?.promote(&id).map_err(store_failed)?;
            }
            return Ok(0);
        }
        match self.runner.run(name, module, start, StopReason::Update) {
            Ok(run) => {
                if staged {
                    self.store()?.promote(&id).map_err(store_failed)?;
                }
                Ok(run)
            }
            Err(why) if same => refuse(400, why),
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
        let container = self.installed(name)?;
        self.runner.forget(name, StopReason::Uninstall);
        // Also what was run with its identity, and has its store.
        if self.transient == Some(container.image.id) {
            self.runner.stop(TRANSIENT, StopReason::Uninstall);
        }
        self.store()?
            .delete(&container.image.id, false)
            .map_err(store_failed)?;
        // Its key-value store goes with it (C2 §6.6).
        kv::Store::delete(&container.image.id);
        Ok(())
    }

    /// Deletes the key-value stores that are no installed container's,
    /// nor that of the container `running`.
    fn sweep(&mut self, running: Option<[u8; 16]>) {
        if !self.known {
            return;
        }
        // By the images, not by their manifests: one that does not read
        // now is installed all the same.
        let images = self.store.as_ref().map_or(&[][..], |store| store.images());
        let mut kept: Vec<[u8; 16]> = images
            .iter()
            .filter(|image| image.kind == Kind::Module)
            .map(|image| image.id)
            .collect();
        kept.extend(running);
        kv::Store::sweep(&kept);
    }

    /// Starts the installed container `name`, which must not be running.
    pub fn start(&mut self, name: &str) -> Result<u32, Refusal> {
        if self.runner.runs(name) {
            return refuse(409, format!("`{name}` is running"));
        }
        let container = self.installed(name)?;
        let Some(manifest) = container.manifest else {
            return refuse(
                409,
                format!(
                    "the manifest of `{name}` is not one this firmware reads; install it again"
                ),
            );
        };
        let module = module_of(self.store()?, &container.image)?;
        self.runner
            .run(name, module, Start::of(&manifest), StopReason::Operator)
            .map_err(|why| (500, why))
    }

    /// Starts the installed containers that do not run and have a trigger
    /// for the service `uuid`, which someone looked for (C3 §6.4).
    pub fn demand(&mut self, uuid: &[u8; 16]) {
        let wanted = Trigger::Service { uuid: *uuid };
        let found = self.store.as_ref().map_or(Vec::new(), installed);
        for container in found {
            let starts = container.manifest.as_ref().is_some_and(|manifest| {
                manifest.start.triggers.contains(&wanted)
                    && manifest.provides.iter().any(|p| p.uuid == *uuid)
            });
            if !starts || self.runner.runs(&container.name) {
                continue;
            }
            let name = &container.name;
            match self.start(name) {
                Ok(run) => logbuf::push("event", &format!("demanded run={run} name={name}")),
                Err((_, why)) => logbuf::push("event", &format!("not-started name={name} {why}")),
            }
        }
    }

    /// Each container that is installed or has run: its name, its state,
    /// and whether it is installed.
    pub fn states(&self) -> Vec<(String, Status, bool)> {
        let ran = self.runner.list();
        let found = self.store.as_ref().map_or(Vec::new(), installed);
        let status = |name: &str| {
            let known = ran.iter().find(|(known, _)| *known == name);
            known.map_or(Status::Idle, |(_, status)| *status)
        };
        let installed = found
            .iter()
            .map(|c| (c.name.clone(), status(&c.name), true));
        let others = ran
            .iter()
            .filter(|(name, _)| !found.iter().any(|c| c.name == *name))
            .map(|(name, status)| (name.to_string(), *status, false));
        installed.chain(others).collect()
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
        let found = self.store.as_ref().map_or(Vec::new(), installed);
        for container in &found {
            let (name, image) = (&container.name, &container.image);
            let says = match &container.manifest {
                Some(manifest) => format!(
                    "version={} seq={} trust={}",
                    manifest.version,
                    manifest.seq,
                    manifest.trust.name()
                ),
                None => "manifest=unread".to_string(),
            };
            text += &format!(
                "name={name} {} installed=yes {says} size={} pages={} digest={}\n",
                state(name),
                image.len,
                image.pages,
                edge_proto::hex(&image.digest[..6]),
            );
        }
        for (name, _) in ran
            .iter()
            .filter(|(name, _)| !found.iter().any(|container| container.name == *name))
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
