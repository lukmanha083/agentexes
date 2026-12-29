//! Modules made ready to run.
//!
//! A validated [`Module`] is turned into a [`LoadedModule`] once, when a
//! shard loads it: its atoms become indices into the shard's atom table,
//! its constants become terms in an arena of their own, and its code is
//! decoded into a sequence of instructions whose labels are positions in
//! that sequence. Nothing is checked again when the code runs; validation
//! (contract 04 §3) has already shown that every index is in range.
//!
//! A [`Release`] holds the modules of a shard, each under its identity,
//! and the releases an actor's calls are resolved through (contract 05
//! §10; specification §11): the base release, which has every module
//! that was added to it under its name, and those that were declared,
//! each a number and the modules it has, one for a name.

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use ravm_format::instr::{Args, Instr, Layout, Opcode};
use ravm_format::module::{Module, ModuleParts};
use ravm_format::term::HASH_BYTES;
use ravm_format::validate::stack_heights;
use ravm_format::wire::Reader;

use crate::arena::Arena;
use crate::atoms::AtomTable;
use crate::host;
use crate::word::Word;

/// Why a module could not be made ready.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LoadError {
    /// The shard's atom table cannot take the module's atoms.
    #[error("atom_limit")]
    AtomLimit,
    /// The module's constants could not be built.
    #[error("bad_constant")]
    Constant,
    /// The code does not decode. Cannot happen for a validated module.
    #[error("bad_code")]
    Code,
    /// The release already has a module of this name.
    #[error("duplicate_module")]
    Duplicate,
    /// The module was built for a host ABI this shard has not (contract
    /// 03 §5.2).
    #[error("unsupported_abi")]
    UnsupportedAbi,
    /// The module names a host function this shard has not, or calls one
    /// with a number of arguments it does not take (contract 09 §3.1).
    #[error("unknown_host_call")]
    UnknownHostCall,
}

/// The operands of an instruction, with labels as instruction positions and
/// atoms as indices into the shard's table.
#[derive(Debug, Clone)]
pub(crate) enum Operands {
    None,
    One(u32),
    Two(u32, u32),
    Int(i64),
    /// Entries ascending by the shard's atom index, and the default.
    SwitchAtom(Box<[(u32, u32)]>, u32),
    /// Entries ascending by value, and the default.
    SwitchInt(Box<[(i64, u32)]>, u32),
}

/// One instruction.
#[derive(Debug, Clone)]
pub(crate) struct Op {
    pub(crate) opcode: Opcode,
    pub(crate) operands: Operands,
}

/// A handler, in instruction positions.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Handler {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) target: usize,
}

/// A function ready to run.
#[derive(Debug, Clone)]
pub(crate) struct Function {
    pub(crate) arity: usize,
    pub(crate) locals: usize,
    pub(crate) max_stack: usize,
    pub(crate) ops: Vec<Op>,
    /// For each instruction, its byte offset in the module's code: what a
    /// stored continuation names it by (contract 06 §4.2).
    pub(crate) offsets: Vec<u32>,
    /// For each instruction, the height of the operand stack under its
    /// operands (contract 04 §3).
    pub(crate) under: Vec<u32>,
    /// Innermost first, as in the module.
    pub(crate) handlers: Vec<Handler>,
}

/// An import: module name and function name as atoms of the shard, and the
/// arity.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Import {
    pub(crate) module: u32,
    pub(crate) function: u32,
    pub(crate) arity: u8,
}

/// A module ready to run in one shard.
#[derive(Debug, Clone)]
pub struct LoadedModule {
    name: u32,
    hash: [u8; HASH_BYTES],
    constants: Arena,
    constant_terms: Vec<Word>,
    imports: Vec<Import>,
    functions: Vec<Function>,
    /// The host functions of the module's table, in its order.
    hosts: Vec<host::Function>,
    /// Every function by name and arity, and whether it is exported.
    by_name: BTreeMap<(u32, u8), (u32, bool)>,
}

impl LoadedModule {
    /// Makes `module` ready to run in shard `shard`, adding its atoms to
    /// `atoms`.
    pub fn load(module: &Module, shard: u32, atoms: &mut AtomTable) -> Result<Self, LoadError> {
        let parts = module.parts();
        if parts.abi_version != host::ABI {
            return Err(LoadError::UnsupportedAbi);
        }
        let mut hosts = Vec::with_capacity(parts.host_calls.len());
        for name in &parts.host_calls {
            let function = usize::try_from(*name)
                .ok()
                .and_then(|index| parts.atoms.get(index))
                .and_then(|atom| host::Function::named(atom.as_str()))
                .ok_or(LoadError::UnknownHostCall)?;
            hosts.push(function);
        }
        // The module's atom indices, as indices of the shard's table.
        let mut atom_map = Vec::with_capacity(parts.atoms.len());
        for atom in &parts.atoms {
            atom_map.push(
                atoms
                    .intern(atom.as_str())
                    .map_err(|_| LoadError::AtomLimit)?,
            );
        }
        let atom = |index: u32| {
            usize::try_from(index)
                .ok()
                .and_then(|i| atom_map.get(i))
                .copied()
                .ok_or(LoadError::Code)
        };

        // Constants are bounded by the module's size, so no other limit is
        // set on their arena.
        let mut constants = Arena::new(shard, usize::MAX);
        let mut constant_terms = Vec::with_capacity(parts.constants.len());
        for constant in &parts.constants {
            let term = constants
                .import(constant, atoms)
                .map_err(|_| LoadError::Constant)?;
            constant_terms.push(term);
        }

        let mut imports = Vec::with_capacity(parts.imports.len());
        for import in &parts.imports {
            imports.push(Import {
                module: atom(import.module)?,
                function: atom(import.function)?,
                arity: import.arity,
            });
        }

        let mut functions = Vec::with_capacity(parts.functions.len());
        let mut by_name = BTreeMap::new();
        for (index, function) in (0u32..).zip(&parts.functions) {
            by_name.insert(
                (atom(function.name)?, function.arity),
                (index, function.exported),
            );
            functions.push(decode(parts, function, &atom, &hosts)?);
        }
        Ok(Self {
            name: atom(parts.name)?,
            hash: *module.hash(),
            constants,
            constant_terms,
            imports,
            functions,
            hosts,
            by_name,
        })
    }

    /// The module's name, as an atom of the shard.
    #[must_use]
    pub fn name(&self) -> u32 {
        self.name
    }

    /// The module's identity.
    #[must_use]
    pub fn hash(&self) -> &[u8; HASH_BYTES] {
        &self.hash
    }

    /// The index of the function with this name (an atom of the shard) and
    /// arity, exported or not.
    #[must_use]
    pub fn function(&self, name: u32, arity: u8) -> Option<u32> {
        self.by_name.get(&(name, arity)).map(|(index, _)| *index)
    }

    /// The index of the exported function with this name and arity.
    #[must_use]
    pub fn exported(&self, name: u32, arity: u8) -> Option<u32> {
        self.by_name
            .get(&(name, arity))
            .filter(|(_, exported)| *exported)
            .map(|(index, _)| *index)
    }

    pub(crate) fn code(&self, function: u32) -> Option<&Function> {
        self.functions.get(usize::try_from(function).ok()?)
    }

    /// The host function at `index` of the module's table.
    pub(crate) fn host(&self, index: u32) -> Option<host::Function> {
        self.hosts.get(usize::try_from(index).ok()?).copied()
    }

    pub(crate) fn import(&self, index: u32) -> Option<Import> {
        self.imports.get(usize::try_from(index).ok()?).copied()
    }

    /// The arena holding the constants, and the constant with this index.
    pub(crate) fn constant(&self, index: u32) -> Option<(&Arena, Word)> {
        let term = self.constant_terms.get(usize::try_from(index).ok()?)?;
        Some((&self.constants, *term))
    }
}

/// Decodes one function body into instructions.
fn decode(
    parts: &ModuleParts,
    function: &ravm_format::module::Function,
    atom: &impl Fn(u32) -> Result<u32, LoadError>,
    hosts: &[host::Function],
) -> Result<Function, LoadError> {
    let under = stack_heights(parts, function).map_err(|_| LoadError::Code)?;
    let mut reader = Reader::new(&function.code);
    let mut offsets = Vec::new();
    let mut instrs = Vec::new();
    while reader.remaining() > 0 {
        offsets.push(reader.position());
        instrs.push(Instr::decode(&mut reader).map_err(|_| LoadError::Code)?);
    }
    // A label is the byte offset of an instruction; the end of the code is
    // allowed where a handler's range ends.
    let position = |offset: u32| -> Result<u32, LoadError> {
        let offset = usize::try_from(offset).map_err(|_| LoadError::Code)?;
        let index = match offsets.binary_search(&offset) {
            Ok(index) => index,
            Err(_) if offset == function.code.len() => offsets.len(),
            Err(_) => return Err(LoadError::Code),
        };
        u32::try_from(index).map_err(|_| LoadError::Code)
    };
    let mut ops = Vec::with_capacity(instrs.len());
    for instr in &instrs {
        let opcode = instr.opcode();
        let operands = match (opcode.layout(), instr.args()) {
            (_, Args::None) => Operands::None,
            (Layout::Atom, Args::One(index)) => Operands::One(atom(*index)?),
            (Layout::Label, Args::One(label)) => Operands::One(position(*label)?),
            (_, Args::One(value)) => Operands::One(*value),
            (Layout::CountLabel, Args::Two(count, label)) => {
                Operands::Two(*count, position(*label)?)
            }
            (Layout::HostCount, Args::Two(index, count)) => {
                // A call passes what its function takes (contract 09 §3.1).
                let function = usize::try_from(*index)
                    .ok()
                    .and_then(|index| hosts.get(index))
                    .ok_or(LoadError::Code)?;
                if function.arity() != *count {
                    return Err(LoadError::UnknownHostCall);
                }
                Operands::Two(*index, *count)
            }
            (_, Args::Two(first, second)) => Operands::Two(*first, *second),
            (_, Args::Int(value)) => Operands::Int(*value),
            (_, Args::Class(class)) => Operands::One(u32::from(*class)),
            (_, Args::SwitchAtom(cases, default)) => {
                let mut entries = Vec::with_capacity(cases.len());
                for (index, label) in cases {
                    entries.push((atom(*index)?, position(*label)?));
                }
                // The module orders entries by its own atom indices; the
                // search at run time is by the shard's.
                entries.sort_unstable_by_key(|entry| entry.0);
                Operands::SwitchAtom(entries.into(), position(*default)?)
            }
            (_, Args::SwitchInt(cases, default)) => {
                let mut entries = Vec::with_capacity(cases.len());
                for (value, label) in cases {
                    entries.push((*value, position(*label)?));
                }
                Operands::SwitchInt(entries.into(), position(*default)?)
            }
        };
        ops.push(Op { opcode, operands });
    }
    let index = |offset: u32| {
        position(offset).and_then(|p| usize::try_from(p).map_err(|_| LoadError::Code))
    };
    let mut handlers = Vec::with_capacity(function.handlers.len());
    for handler in &function.handlers {
        handlers.push(Handler {
            start: index(handler.start)?,
            end: index(handler.end)?,
            target: index(handler.target)?,
        });
    }
    let size = |value: u32| usize::try_from(value).map_err(|_| LoadError::Code);
    Ok(Function {
        arity: usize::from(function.arity),
        locals: size(function.locals)?,
        max_stack: size(function.max_stack)?,
        ops,
        offsets: offsets
            .iter()
            .map(|offset| u32::try_from(*offset).map_err(|_| LoadError::Code))
            .collect::<Result<_, _>>()?,
        under,
        handlers,
    })
}

/// Why a release could not be declared (contract 07 §3.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ReleaseError {
    /// The number is 0, which is the base release, or one that was
    /// declared with other modules.
    #[error("bad_release")]
    Number,
    /// The shard holds no module of an identity the release names.
    #[error("no_module")]
    Missing,
    /// Two of its modules have one name.
    #[error("duplicate_module")]
    Duplicate,
    /// The shard has as many releases as it may.
    #[error("system_limit")]
    Limit,
}

/// The number of the base release: the modules that were added under
/// their names, as a shard had them before releases.
pub const BASE: u32 = 0;

/// How many releases a shard may be declared. One is some tens of bytes
/// for each of its modules, and none is dropped while the shard runs.
pub const MAX_RELEASES: usize = 1024;

/// How many identities a shard remembers that its host has no module
/// of. One more forgets them all, and they are asked for again.
pub const MAX_ABSENT: usize = 1024;

/// The modules a shard holds, and the releases an actor's calls are
/// resolved through.
#[derive(Debug, Clone, Default)]
pub struct Release {
    modules: Vec<LoadedModule>,
    /// The identities the host said it has no module of (contract 05
    /// §10): a closure of one is `undef`, and is not asked for again.
    absent: Vec<[u8; HASH_BYTES]>,
    /// Where the modules are that were forgotten ([`Release::forget`]):
    /// they stay, for the frames that stand in them, and are found by
    /// no identity until they are held again.
    forgotten: Vec<usize>,
    /// The base release.
    by_name: BTreeMap<u32, usize>,
    by_hash: BTreeMap<[u8; HASH_BYTES], usize>,
    /// The releases that were declared: for each its modules by their
    /// names.
    declared: BTreeMap<u32, BTreeMap<u32, usize>>,
}

impl Release {
    /// A release with no modules.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a module to the base release and returns its index.
    ///
    /// # Errors
    ///
    /// [`LoadError::Duplicate`] if the base release has a module of its
    /// name.
    pub fn add(&mut self, module: LoadedModule) -> Result<usize, LoadError> {
        if self.by_name.contains_key(&module.name) {
            return Err(LoadError::Duplicate);
        }
        let name = module.name;
        let index = self.hold(module);
        self.by_name.insert(name, index);
        Ok(index)
    }

    /// Holds a module under its identity, in no release, and returns its
    /// index: that of the module the shard has, if it has one of this
    /// identity.
    pub fn hold(&mut self, module: LoadedModule) -> usize {
        self.absent.retain(|absent| *absent != module.hash);
        if let Some(index) = self.by_hash.get(&module.hash) {
            self.forgotten.retain(|forgotten| forgotten != index);
            return *index;
        }
        let index = self.modules.len();
        self.by_hash.insert(module.hash, index);
        self.modules.push(module);
        index
    }

    /// Declares the release `number` as the modules of the identities
    /// `hashes`, which the shard holds. A release that was declared is
    /// not changed: the same modules again are the same release.
    ///
    /// # Errors
    ///
    /// See [`ReleaseError`]. A release that is refused changes nothing.
    pub fn declare(
        &mut self,
        number: u32,
        hashes: &[[u8; HASH_BYTES]],
    ) -> Result<(), ReleaseError> {
        if number == BASE {
            return Err(ReleaseError::Number);
        }
        let mut names = BTreeMap::new();
        for hash in hashes {
            let index = self.by_hash(hash).ok_or(ReleaseError::Missing)?;
            let name = self.modules.get(index).ok_or(ReleaseError::Missing)?.name;
            if names.insert(name, index).is_some() {
                return Err(ReleaseError::Duplicate);
            }
        }
        match self.declared.get(&number) {
            Some(before) if *before == names => Ok(()),
            Some(_) => Err(ReleaseError::Number),
            None if self.declared.len() >= MAX_RELEASES => Err(ReleaseError::Limit),
            None => {
                self.declared.insert(number, names);
                Ok(())
            }
        }
    }

    /// Takes the releases `gone` away: their names mean nothing any
    /// more. The modules they named are held as before.
    pub(crate) fn retire(&mut self, gone: &[u32]) {
        if gone.is_empty() {
            return;
        }
        // Made again, and not taken from: a removal of this map would
        // be code that nothing else needs.
        let mut kept = BTreeMap::new();
        for (number, names) in core::mem::take(&mut self.declared) {
            if !gone.contains(&number) {
                kept.insert(number, names);
            }
        }
        self.declared = kept;
    }

    /// For every module the shard has, by where it is, whether a
    /// release names it, the base release too.
    pub(crate) fn named(&self) -> Vec<bool> {
        let mut named = alloc::vec![false; self.modules.len()];
        let tables = self
            .declared
            .values()
            .chain(core::iter::once(&self.by_name));
        for index in tables.flat_map(BTreeMap::values) {
            if let Some(named) = named.get_mut(*index) {
                *named = true;
            }
        }
        named
    }

    /// The identity of the module at `index`, if the shard holds one
    /// there that is not forgotten.
    pub(crate) fn held(&self, index: usize) -> Option<[u8; HASH_BYTES]> {
        let module = self.modules.get(index)?;
        (!self.forgotten.contains(&index)).then_some(module.hash)
    }

    /// Forgets the module at `index`: a closure of it is one of a
    /// module the shard does not hold, until it is held again.
    pub(crate) fn forget(&mut self, index: usize) {
        if !self.forgotten.contains(&index) {
            self.forgotten.push(index);
        }
    }

    /// The numbers of the releases that were declared, in their order.
    pub fn declared(&self) -> impl Iterator<Item = u32> + '_ {
        self.declared.keys().copied()
    }

    /// Notes that the host has no module of the identity `hash`. One
    /// that the shard holds is not absent.
    pub fn absent(&mut self, hash: [u8; HASH_BYTES]) {
        if self.by_hash(&hash).is_some() || self.is_absent(&hash) {
            return;
        }
        if self.absent.len() >= MAX_ABSENT {
            self.absent.clear();
        }
        self.absent.push(hash);
    }

    /// Whether the host said it has no module of this identity.
    #[must_use]
    pub fn is_absent(&self, hash: &[u8; HASH_BYTES]) -> bool {
        self.absent.contains(hash)
    }

    /// The release a new root actor is bound to: the one of the greatest
    /// number that was declared, or the base release.
    #[must_use]
    pub fn current(&self) -> u32 {
        self.declared.keys().next_back().copied().unwrap_or(BASE)
    }

    /// Whether the shard has the release `number`.
    #[must_use]
    pub fn has(&self, number: u32) -> bool {
        number == BASE || self.declared.contains_key(&number)
    }

    /// The index of the module the release `number` has under `name` (an
    /// atom of the shard): none for a release the shard has not.
    #[must_use]
    pub fn resolve(&self, number: u32, name: u32) -> Option<usize> {
        if number == BASE {
            return self.by_name(name);
        }
        self.declared.get(&number)?.get(&name).copied()
    }

    /// The module with this index.
    #[must_use]
    pub fn module(&self, index: usize) -> Option<&LoadedModule> {
        self.modules.get(index)
    }

    /// The index of the module the base release has under this name (an
    /// atom of the shard).
    #[must_use]
    pub fn by_name(&self, name: u32) -> Option<usize> {
        self.by_name.get(&name).copied()
    }

    /// The index of the module with this identity.
    #[must_use]
    pub fn by_hash(&self, hash: &[u8; HASH_BYTES]) -> Option<usize> {
        let index = self.by_hash.get(hash).copied()?;
        (!self.forgotten.contains(&index)).then_some(index)
    }
}
