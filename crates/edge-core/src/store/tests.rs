//! The store against a flash in memory that behaves as NOR flash does, and
//! that loses power after a chosen amount of work.

use std::collections::BTreeMap;

use super::*;

/// A small deterministic generator: the tests must fail the same way twice.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn bytes(&mut self, len: usize) -> Vec<u8> {
        (0..len).map(|_| self.next() as u8).collect()
    }
}

/// NOR flash in memory. A write clears bits, an erase sets them. With a
/// budget, the power goes after that many units of work (a byte written or
/// a page erased is one): the operation it goes in is left half done, and
/// every one after it fails.
struct MemFlash {
    bytes: Vec<u8>,
    budget: Option<u64>,
    /// Whether the operation the power goes in is left half done, or not
    /// begun: the cut falls between two operations.
    torn: bool,
    /// Whether the flash only refuses the one operation the budget ends
    /// in, and then works again, where it would otherwise lose power.
    glitch: bool,
    spent: u64,
    on: bool,
    rng: Rng,
}

impl MemFlash {
    fn new(pages: u32) -> MemFlash {
        MemFlash {
            bytes: vec![0xff; (pages * PAGE) as usize],
            budget: None,
            torn: true,
            glitch: false,
            spent: 0,
            on: true,
            rng: Rng(0x9e37_79b9_7f4a_7c15),
        }
    }

    /// Whether one more unit of work is done before the power goes.
    fn work(&mut self) -> bool {
        if !self.on || self.budget == Some(self.spent) {
            self.on = self.on && self.glitch;
            self.budget = None;
            return false;
        }
        self.spent += 1;
        true
    }

    /// The same flash at the next boot.
    fn rebooted(&self) -> MemFlash {
        MemFlash {
            bytes: self.bytes.clone(),
            budget: None,
            torn: true,
            glitch: false,
            spent: 0,
            on: true,
            rng: Rng(self.rng.0),
        }
    }
}

impl Flash for MemFlash {
    fn pages(&self) -> u32 {
        self.bytes.len() as u32 / PAGE
    }

    fn read(&self, offset: u32, buf: &mut [u8]) -> Result<(), FlashError> {
        if !self.on {
            return Err(FlashError);
        }
        let from = offset as usize;
        buf.copy_from_slice(self.bytes.get(from..from + buf.len()).ok_or(FlashError)?);
        Ok(())
    }

    fn write(&mut self, offset: u32, data: &[u8]) -> Result<(), FlashError> {
        if !self.on {
            return Err(FlashError);
        }
        let from = offset as usize;
        assert!(
            from + data.len() <= self.bytes.len(),
            "a write past the end"
        );
        for (at, &byte) in data.iter().enumerate() {
            if !self.work() {
                // The byte the power went in: some of its bits are cleared.
                if self.torn {
                    self.bytes[from + at] &= byte | self.rng.next() as u8;
                }
                return Err(FlashError);
            }
            self.bytes[from + at] &= byte;
        }
        Ok(())
    }

    fn erase(&mut self, page: u32) -> Result<(), FlashError> {
        if !self.on {
            return Err(FlashError);
        }
        let from = (page * PAGE) as usize;
        if !self.work() {
            // A page whose erase was cut holds anything between what it
            // held and all ones.
            for at in from..from + PAGE as usize {
                if self.torn {
                    self.bytes[at] |= self.rng.next() as u8;
                }
            }
            return Err(FlashError);
        }
        self.bytes[from..from + PAGE as usize].fill(0xff);
        Ok(())
    }
}

fn spec<'a>(id: u8, staged: bool, manifest: &'a [u8], module: &[u8]) -> Spec<'a> {
    Spec {
        kind: Kind::Module,
        staged,
        id: [id; 16],
        digest: digest(module),
        manifest,
        len: module.len() as u32,
    }
}

/// Installs `module` in chunks of uneven size.
fn install<F: Flash>(
    store: &mut Store<F>,
    id: u8,
    staged: bool,
    manifest: &[u8],
    module: &[u8],
) -> Result<Image, Error> {
    let mut writer = store.install(&spec(id, staged, manifest, module))?;
    for chunk in module.chunks(1000) {
        writer.write(chunk)?;
    }
    writer.commit()
}

fn module_of<F: Flash>(store: &Store<F>, image: &Image) -> Vec<u8> {
    let mut module = vec![0; image.len as usize];
    store.read(image, 0, &mut module).expect("reads");
    module
}

fn opened(flash: MemFlash) -> Store<MemFlash> {
    Store::open(flash).expect("opens").0
}

/// Every page outside an image is blank, and no two images share a page.
fn assert_sound(store: &Store<MemFlash>) {
    assert!(store.dead.is_empty());
    let mut used = vec![false; store.pages() as usize];
    for image in store.images() {
        for page in image.page..image.page + image.pages {
            assert!(!used[page as usize], "two images share page {page}");
            used[page as usize] = true;
        }
    }
    for (page, used) in used.iter().enumerate() {
        let bytes = &store.flash.bytes[page * PAGE as usize..(page + 1) * PAGE as usize];
        assert!(
            *used || bytes.iter().all(|&byte| byte == 0xff),
            "page {page} is free and not blank"
        );
    }
}

#[test]
fn the_checksum_is_crc_32() {
    assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
}

#[test]
fn the_header_is_laid_out_as_the_contract_says() {
    let mut store = opened(MemFlash::new(4));
    let image = install(&mut store, 7, false, b"manifest", b"module").expect("installs");
    let flash = &store.flash.bytes;
    assert_eq!(&flash[..4], b"EDG1");
    assert_eq!(flash[8], 1, "kind");
    assert_eq!(flash[9], 0xfd, "flags of an image that is not staged");
    assert_eq!(&flash[10..12], &[8, 0], "manifest length");
    assert_eq!(&flash[12..16], &[6, 0, 0, 0], "module length");
    assert_eq!(&flash[16..32], &[7; 16]);
    assert_eq!(&flash[32..64], &digest(b"module"));
    assert_eq!(&flash[64..72], b"manifest");
    // The module starts on the next 64 bytes after the manifest.
    assert_eq!(&flash[128..134], b"module");
    assert_eq!((image.page, image.pages), (0, 1));
}

#[test]
fn an_image_is_read_back_after_a_reboot() {
    let mut rng = Rng(1);
    let module = rng.bytes(10_000);
    let mut store = opened(MemFlash::new(8));
    let image = install(&mut store, 1, false, b"m", &module).expect("installs");
    assert_eq!(image.pages, 3);
    let (store, repairs) = Store::open(store.flash.rebooted()).expect("opens");
    assert_eq!(repairs, Repairs::default());
    assert_eq!(store.images(), core::slice::from_ref(&image));
    assert_eq!(module_of(&store, &image), module);
    assert_eq!(store.manifest(&image).expect("reads"), b"m");
    assert_eq!(store.free(), (5, 5));
    let mut past = [0; 2];
    assert_eq!(store.read(&image, 9_999, &mut past), Err(Error::Mismatch));
}

#[test]
fn what_cannot_be_installed_is_refused_and_leaves_nothing() {
    let mut store = opened(MemFlash::new(4));
    let big = vec![1; 4 * PAGE as usize];
    assert_eq!(
        install(&mut store, 1, false, b"", &big),
        Err(Error::NoSpace {
            pages: 5,
            largest: 4
        })
    );
    let long = vec![0; MAX_MANIFEST + 1];
    assert_eq!(
        install(&mut store, 1, false, &long, b"x"),
        Err(Error::Manifest)
    );

    // Fewer bytes than announced, more, and other bytes of the same length.
    let mut writer = store.install(&spec(1, false, b"", b"abcd")).expect("opens");
    writer.write(b"abc").expect("writes");
    assert_eq!(writer.commit().map(|_| ()), Err(Error::Mismatch));
    let mut writer = store.install(&spec(1, false, b"", b"abcd")).expect("opens");
    assert_eq!(writer.write(b"abcde"), Err(Error::Mismatch));
    drop(writer);
    let mut writer = store.install(&spec(1, false, b"", b"abcd")).expect("opens");
    writer.write(b"abcx").expect("writes");
    assert_eq!(writer.commit().map(|_| ()), Err(Error::Mismatch));

    assert!(store.images().is_empty());
    assert_sound(&store);
    assert_eq!(store.free(), (4, 4));

    install(&mut store, 1, false, b"", b"abcd").expect("installs");
    assert_eq!(
        install(&mut store, 1, false, b"", b"efgh"),
        Err(Error::Exists)
    );
    assert_eq!(store.delete(&[2; 16], false), Err(Error::NotFound));
    assert_eq!(store.promote(&[1; 16]), Err(Error::NotFound));
}

#[test]
fn a_deleted_image_frees_its_pages_for_the_next() {
    let mut store = opened(MemFlash::new(6));
    let page = vec![5; PAGE as usize];
    install(&mut store, 1, false, b"", &page).expect("installs");
    install(&mut store, 2, false, b"", &page).expect("installs");
    install(&mut store, 3, false, b"", &page).expect("installs");
    assert_eq!(store.free(), (0, 0));
    store.delete(&[1; 16], false).expect("deletes");
    store.delete(&[3; 16], false).expect("deletes");
    // Four pages are free, in two runs of two: three in a row are not.
    assert_eq!(store.free(), (4, 2));
    let three = vec![6; 2 * PAGE as usize];
    assert_eq!(
        install(&mut store, 4, false, b"", &three),
        Err(Error::NoSpace {
            pages: 3,
            largest: 2
        })
    );
    let image = install(&mut store, 4, false, b"", &page).expect("installs");
    assert_eq!(image.page, 0);
    assert_sound(&store);
}

#[test]
fn a_staged_image_replaces_the_installed_one_when_promoted() {
    let mut store = opened(MemFlash::new(4));
    install(&mut store, 1, false, b"v1", b"old").expect("installs");
    let staged = install(&mut store, 1, true, b"v2", b"new").expect("stages");
    assert!(staged.staged);
    assert_eq!(
        install(&mut store, 1, true, b"v3", b"newer"),
        Err(Error::Exists)
    );
    assert_eq!(store.images().len(), 2);
    store.promote(&[1; 16]).expect("promotes");
    let store = opened(store.flash.rebooted());
    let [image] = store.images() else {
        panic!("one image is left");
    };
    assert!(!image.staged);
    assert_eq!(module_of(&store, image), b"new");
    assert_sound(&store);

    // Rolled back instead: the staged one is deleted.
    let mut store = opened(MemFlash::new(4));
    install(&mut store, 1, false, b"v1", b"old").expect("installs");
    install(&mut store, 1, true, b"v2", b"new").expect("stages");
    store.delete(&[1; 16], true).expect("deletes");
    let [image] = store.images() else {
        panic!("one image is left");
    };
    assert_eq!(module_of(&store, image), b"old");
}

#[test]
fn an_image_whose_bytes_changed_is_dropped_at_the_next_boot() {
    let mut store = opened(MemFlash::new(4));
    install(&mut store, 1, false, b"", b"good").expect("installs");
    let bad = install(&mut store, 2, false, b"", &[0xff; 5000]).expect("installs");
    let mut flash = store.flash.rebooted();
    // One bit of the module, in its second page.
    flash.bytes[(bad.page * PAGE + PAGE + 10) as usize] &= 0xfe;
    let (store, repairs) = Store::open(flash).expect("opens");
    assert_eq!(repairs.corrupt, 1);
    assert_eq!(repairs.erased, 2);
    assert_eq!(store.images().len(), 1);
    assert_eq!(store.images()[0].id, [1; 16]);
    assert_sound(&store);
}

/// A module of four pages whose second page begins with a valid header of
/// a committed image, of container 66, that nobody checked.
fn module_with_a_header_inside() -> Vec<u8> {
    let inner = b"not checked by anyone";
    let mut fake = header(&spec(66, false, b"", inner), 0).to_vec();
    fake[..4].copy_from_slice(&MAGIC);
    fake.extend_from_slice(inner);
    let mut module = vec![0xaa; (PAGE - HEADER) as usize];
    module.extend_from_slice(&fake);
    module.resize(3 * PAGE as usize, 0xaa);
    module
}

/// A module may hold, on a page of its own, bytes that are a valid header.
/// If the install is cut before the commit, the scan must not take them
/// for an image: nothing checked that image.
#[test]
fn a_header_inside_a_module_is_never_taken_for_an_image() {
    let module = module_with_a_header_inside();
    let mut store = opened(MemFlash::new(8));
    let mut writer = store.install(&spec(1, false, b"", &module)).expect("opens");
    writer.write(&module).expect("writes");
    // The power goes before the commit: the writer never runs its cleanup.
    core::mem::forget(writer);
    let flash = store.flash.rebooted();
    assert_eq!(&flash.bytes[PAGE as usize..PAGE as usize + 4], b"EDG1");

    let (store, repairs) = Store::open(flash).expect("opens");
    assert!(store.images().is_empty());
    assert_eq!(repairs.erased, 4);
    assert_sound(&store);
}

/// The same module, installed, then deleted with the power going at every
/// point of the deletion: the header inside it must not come to stand
/// alone when the pages before it are erased.
#[test]
fn a_header_inside_a_deleted_image_is_never_taken_for_an_image() {
    let module = module_with_a_header_inside();
    for cut in 0..12 {
        for torn in [false, true] {
            let mut store = opened(MemFlash::new(8));
            install(&mut store, 1, false, b"", &module).expect("installs");
            store.flash.budget = Some(store.flash.spent + cut);
            store.flash.torn = torn;
            let cut_short = store.delete(&[1; 16], false).is_err();
            assert_eq!(cut_short, cut < 8, "four bytes of magic, four pages");
            let store = opened(store.flash.rebooted());
            assert!(
                store.images().iter().all(|image| image.id == [1; 16]),
                "cut {cut}: the header inside the module became an image"
            );
            assert_sound(&store);
        }
    }
}

/// A flash that refuses one write and then works again.
fn glitching(store: &mut Store<MemFlash>) {
    store.flash.budget = Some(store.flash.spent);
    store.flash.glitch = true;
    store.flash.torn = false;
}

#[test]
fn an_image_the_flash_refused_to_delete_is_still_there() {
    let mut store = opened(MemFlash::new(4));
    install(&mut store, 1, false, b"", b"kept").expect("installs");
    glitching(&mut store);
    assert_eq!(store.delete(&[1; 16], false), Err(Error::Flash));
    // Still listed, so that no other image of the container is installed
    // beside the one that is still valid on flash.
    assert_eq!(
        install(&mut store, 1, false, b"", b"other"),
        Err(Error::Exists)
    );
    let store = opened(store.flash.rebooted());
    let [image] = store.images() else {
        panic!("one image is left");
    };
    assert_eq!(module_of(&store, image), b"kept");
}

#[test]
fn a_writer_the_flash_refused_writes_and_commits_nothing_more() {
    let mut store = opened(MemFlash::new(4));
    let mut writer = store.install(&spec(1, false, b"", b"abcd")).expect("opens");
    writer.write(b"ab").expect("writes");
    writer.store.flash.budget = Some(writer.store.flash.spent);
    writer.store.flash.glitch = true;
    assert_eq!(writer.write(b"cd"), Err(Error::Flash));
    // The flash works again, but what it holds of `cd` is not known.
    assert_eq!(writer.write(b"cd"), Err(Error::Flash));
    assert_eq!(writer.commit().map(|_| ()), Err(Error::Flash));
    assert!(store.images().is_empty());
    assert_sound(&store);
}

#[test]
fn a_page_of_rubbish_is_erased() {
    let mut flash = MemFlash::new(4);
    flash.bytes[2 * PAGE as usize + 100] = 0;
    let (store, repairs) = Store::open(flash).expect("opens");
    assert_eq!(repairs.erased, 1);
    assert_sound(&store);
}

/// What the store should hold: the module of each (container, staged).
type Model = BTreeMap<(u8, bool), Vec<u8>>;

#[derive(Clone)]
enum Op {
    Install(u8, bool, Vec<u8>),
    Delete(u8, bool),
    Promote(u8),
}

impl Op {
    fn on_model(&self, model: &mut Model) {
        match self {
            Op::Install(id, staged, module) => {
                model.insert((*id, *staged), module.clone());
            }
            Op::Delete(id, staged) => {
                model.remove(&(*id, *staged));
            }
            Op::Promote(id) => {
                let module = model.remove(&(*id, true)).expect("a staged image");
                model.insert((*id, false), module);
            }
        }
    }

    fn on_store(&self, store: &mut Store<MemFlash>) -> Result<(), Error> {
        match self {
            Op::Install(id, staged, module) => {
                install(store, *id, *staged, b"a manifest", module).map(|_| ())
            }
            Op::Delete(id, staged) => store.delete(&[*id; 16], *staged),
            Op::Promote(id) => store.promote(&[*id; 16]),
        }
    }
}

fn model_of(store: &Store<MemFlash>) -> Model {
    store
        .images()
        .iter()
        .map(|image| ((image.id[0], image.staged), module_of(store, image)))
        .collect()
}

/// Runs `ops` with the power going after `cut` units of work, in the middle
/// of an operation on the flash (`torn`) or just before it, reboots, and
/// checks that the store holds what it held before the operation that was
/// cut or what it holds after it, never anything else; then runs the rest
/// and checks the end. Returns whether the power went at all.
fn cut_and_check(pages: u32, ops: &[Op], cut: u64, torn: bool, seed: u64) -> bool {
    let mut flash = MemFlash::new(pages);
    flash.budget = Some(cut);
    flash.torn = torn;
    flash.rng = Rng(seed | 1);
    let mut store = opened(flash);
    let mut model = Model::new();
    let mut next = 0;
    let mut went = false;
    while next < ops.len() {
        let mut after = model.clone();
        ops[next].on_model(&mut after);
        match ops[next].on_store(&mut store) {
            Ok(()) => model = after,
            Err(Error::Flash) => {
                went = true;
                store = opened(store.flash.rebooted());
                assert_sound(&store);
                let found = model_of(&store);
                if found == after {
                    model = after;
                } else {
                    assert!(
                        found == model,
                        "cut {cut} in operation {next}: neither before nor after"
                    );
                    continue;
                }
            }
            Err(e) => panic!("operation {next}: {e}"),
        }
        next += 1;
    }
    assert_eq!(model_of(&store), model);
    assert_sound(&store);
    went
}

/// Installs, deletions and swaps that leave and fill holes.
fn scenario(rng: &mut Rng, scale: usize) -> Vec<Op> {
    let mut module = |len: usize| rng.bytes(len * scale);
    vec![
        Op::Install(1, false, module(90)),
        Op::Install(2, false, module(5)),
        Op::Install(3, false, module(200)),
        Op::Delete(2, false),
        Op::Install(4, false, module(30)),
        Op::Install(1, true, module(120)),
        Op::Promote(1),
        Op::Delete(3, false),
        Op::Install(5, false, module(300)),
        Op::Install(4, true, module(1)),
        Op::Delete(4, true),
        Op::Install(3, true, module(40)),
        Op::Promote(3),
    ]
}

/// Units of work the whole of `ops` takes.
fn work_of(pages: u32, ops: &[Op]) -> u64 {
    let mut store = opened(MemFlash::new(pages));
    for op in ops {
        op.on_store(&mut store).expect("runs without a cut");
    }
    store.flash.spent
}

#[test]
fn a_power_cut_at_every_byte_of_small_images_leaves_before_or_after() {
    let ops = scenario(&mut Rng(7), 1);
    let work = work_of(8, &ops);
    for cut in 0..work {
        for torn in [false, true] {
            assert!(
                cut_and_check(8, &ops, cut, torn, cut),
                "the power went at {cut}"
            );
        }
    }
    assert!(!cut_and_check(8, &ops, work, true, 0));
}

#[test]
fn two_thousand_random_power_cuts_leave_before_or_after() {
    let mut rng = Rng(42);
    let ops = scenario(&mut rng, 40);
    let work = work_of(16, &ops);
    for _ in 0..2000 {
        let cut = rng.below(work);
        cut_and_check(16, &ops, cut, rng.next().is_multiple_of(2), rng.next());
    }
}
