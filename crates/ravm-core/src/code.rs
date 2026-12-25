//! Modules made ready to run.
//!
//! A validated [`Module`] is turned into a [`LoadedModule`] once, when a
//! shard loads it: its atoms become indices into the shard's atom table,
//! its constants become terms in an arena of their own, and its code is
//! decoded into a sequence of instructions whose labels are positions in
//! that sequence. Nothing is checked again when the code runs; validation
//! (contract 04 §3) has already shown that every index is in range.
//!
//! A [`Release`] is the set of modules an actor's calls are resolved
//! against (contract 05 §10).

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

/// The modules an actor's calls are resolved against.
#[derive(Debug, Clone, Default)]
pub struct Release {
    modules: Vec<LoadedModule>,
    by_name: BTreeMap<u32, usize>,
    by_hash: BTreeMap<[u8; HASH_BYTES], usize>,
}

impl Release {
    /// A release with no modules.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a module and returns its index in the release.
    pub fn add(&mut self, module: LoadedModule) -> Result<usize, LoadError> {
        if self.by_name.contains_key(&module.name) {
            return Err(LoadError::Duplicate);
        }
        let index = self.modules.len();
        self.by_name.insert(module.name, index);
        self.by_hash.insert(module.hash, index);
        self.modules.push(module);
        Ok(index)
    }

    /// The module with this index.
    #[must_use]
    pub fn module(&self, index: usize) -> Option<&LoadedModule> {
        self.modules.get(index)
    }

    /// The index of the module with this name (an atom of the shard).
    #[must_use]
    pub fn by_name(&self, name: u32) -> Option<usize> {
        self.by_name.get(&name).copied()
    }

    /// The index of the module with this identity.
    #[must_use]
    pub fn by_hash(&self, hash: &[u8; HASH_BYTES]) -> Option<usize> {
        self.by_hash.get(hash).copied()
    }
}
