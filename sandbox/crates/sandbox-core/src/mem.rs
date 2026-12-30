//! The guest's address space: 4 KiB pages in a two-level table, copied on write.
//!
//! Pages and the second-level tables are reference-counted, so `fork` copies a
//! table of 1024 pointers and nothing else; a page is copied when one side
//! first writes to it. A page inside a mapped region is created, zeroed, on
//! first use. Every live page is counted against one budget shared by all the
//! address spaces of a sandbox.
//!
//! Page protections are not enforced: a mapped page can be read, written and
//! executed. A guest can therefore damage only itself.

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::rc::{Rc, Weak};
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};

/// Size of a page in bytes.
pub const PAGE_SIZE: u64 = 4096;
const PAGE_MASK: u64 = PAGE_SIZE - 1;
const LEAF_LEN: usize = 1024;
const ROOT_LEN: usize = 1024;
/// Addresses at or above this are never mapped (4 GiB).
pub const ADDR_LIMIT: u64 = 1 << 32;

/// Why a memory access failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// The address is not inside a mapped region.
    Unmapped(u64),
    /// The page budget of the sandbox is used up.
    OutOfMemory,
}

/// The count of live pages of a sandbox, and its ceiling.
#[derive(Clone, Debug)]
pub struct PageBudget {
    used: Rc<Cell<usize>>,
    peak: Rc<Cell<usize>>,
    limit: usize,
    caches: Caches,
}

/// The decoded forms of pages (`CodeCache`) that a sandbox keeps, and how
/// many it may. One is four times the page it is of, so they are bounded
/// apart from the pages: they are held here, the oldest first, and a page
/// knows its own only as long as it is. When there is one too many the
/// oldest goes, and its page is decoded anew when the run next comes to
/// it, which costs time and nothing else.
#[derive(Clone)]
struct Caches {
    kept: Rc<RefCell<VecDeque<Rc<CodeCache>>>>,
    limit: usize,
}

impl core::fmt::Debug for Caches {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Caches({} of {})", self.kept.borrow().len(), self.limit)
    }
}

impl Caches {
    /// A new decoded form, kept in the place of the oldest if there are
    /// as many as may be.
    fn make(&self) -> Rc<CodeCache> {
        let code = Rc::new(CodeCache {
            slots: Box::new([const { Cell::new(0) }; PAGE_SIZE as usize / 2]),
        });
        let mut kept = self.kept.borrow_mut();
        kept.push_back(code.clone());
        while kept.len() > self.limit {
            kept.pop_front();
        }
        code
    }
}

impl PageBudget {
    /// A budget of `limit` pages, of which `code` keep their decoded form.
    pub fn new(limit: usize, code: usize) -> Self {
        Self {
            used: Rc::new(Cell::new(0)),
            peak: Rc::new(Cell::new(0)),
            limit,
            caches: Caches {
                kept: Rc::new(RefCell::new(VecDeque::new())),
                limit: code,
            },
        }
    }

    /// Decoded forms of pages that are kept now.
    pub fn code_kept(&self) -> usize {
        self.caches.kept.borrow().len()
    }

    /// Lets go of every decoded form: the pages they were of are gone or
    /// are decoded anew.
    pub fn forget_code(&self) {
        self.caches.kept.borrow_mut().clear();
    }

    /// Pages alive now.
    pub fn used(&self) -> usize {
        self.used.get()
    }

    /// The largest number of pages alive at once since the last `reset_peak`.
    pub fn peak(&self) -> usize {
        self.peak.get()
    }

    /// Starts a new measurement of the peak.
    pub fn reset_peak(&self) {
        self.peak.set(self.used.get());
    }

    fn full(&self) -> bool {
        self.used.get() >= self.limit
    }
}

/// The decoded form of the instructions of one page, filled in as they are
/// first run: one slot for each even address, zero while not decoded. What a
/// slot holds is the interpreter's business.
pub struct CodeCache {
    /// The slots, in a room of their own: a page that still knows of a
    /// form that is no longer kept holds the room of this struct, and
    /// must not hold theirs.
    pub slots: Box<[Cell<u64>; PAGE_SIZE as usize / 2]>,
}

/// One page of guest memory.
pub struct Page {
    data: [u8; PAGE_SIZE as usize],
    /// Forgotten whenever the page is written to, and gone when the
    /// sandbox no longer keeps it (`Caches`).
    code: RefCell<Weak<CodeCache>>,
    used: Rc<Cell<usize>>,
    peak: Rc<Cell<usize>>,
    caches: Caches,
}

impl Page {
    fn new(budget: &PageBudget) -> Self {
        let page = Self {
            data: [0; PAGE_SIZE as usize],
            code: RefCell::new(Weak::new()),
            used: budget.used.clone(),
            peak: budget.peak.clone(),
            caches: budget.caches.clone(),
        };
        page.count();
        page
    }

    fn count(&self) {
        let used = self.used.get() + 1;
        self.used.set(used);
        if used > self.peak.get() {
            self.peak.set(used);
        }
    }

    /// The bytes of the page.
    pub fn bytes(&self) -> &[u8; PAGE_SIZE as usize] {
        &self.data
    }

    /// The decoded instructions of the page.
    pub fn code(&self) -> Rc<CodeCache> {
        if let Some(code) = self.code.borrow().upgrade() {
            return code;
        }
        let code = self.caches.make();
        *self.code.borrow_mut() = Rc::downgrade(&code);
        code
    }

    /// The bytes of the page, to change them.
    #[inline]
    fn bytes_mut(&mut self) -> &mut [u8; PAGE_SIZE as usize] {
        *self.code.get_mut() = Weak::new();
        &mut self.data
    }
}

impl Clone for Page {
    fn clone(&self) -> Self {
        let page = Self {
            data: self.data,
            code: self.code.clone(),
            used: self.used.clone(),
            peak: self.peak.clone(),
            caches: self.caches.clone(),
        };
        page.count();
        page
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        self.used.set(self.used.get().saturating_sub(1));
    }
}

#[derive(Clone)]
struct Leaf {
    pages: [Option<Rc<Page>>; LEAF_LEN],
}

/// The memory of one process.
#[derive(Clone)]
pub struct AddressSpace {
    root: Vec<Option<Rc<Leaf>>>,
    /// Mapped regions: start to end (exclusive), both page-aligned.
    regions: BTreeMap<u64, u64>,
    budget: PageBudget,
}

/// Rounds up to a page boundary.
pub fn page_up(addr: u64) -> u64 {
    addr.saturating_add(PAGE_MASK) & !PAGE_MASK
}

/// Rounds down to a page boundary.
pub fn page_down(addr: u64) -> u64 {
    addr & !PAGE_MASK
}

fn split(addr: u64) -> (usize, usize, usize) {
    (
        (addr >> 22) as usize,
        ((addr >> 12) & 1023) as usize,
        (addr & PAGE_MASK) as usize,
    )
}

impl AddressSpace {
    /// An empty address space that takes its pages from `budget`.
    pub fn new(budget: PageBudget) -> Self {
        Self {
            root: alloc::vec![None; ROOT_LEN],
            regions: BTreeMap::new(),
            budget,
        }
    }

    /// Whether `addr` is inside a mapped region.
    pub fn is_mapped(&self, addr: u64) -> bool {
        self.regions
            .range(..=addr)
            .next_back()
            .is_some_and(|(_, &end)| addr < end)
    }

    /// Maps `[start, start + len)`, replacing what was there. Both are rounded
    /// to pages. The new pages read as zero.
    pub fn map(&mut self, start: u64, len: u64) -> Result<(), Fault> {
        // The end is that of the bytes asked for, not of as many from the
        // start of the first page: `map(0x1fff, 2)` is two pages.
        let end = page_up(start.saturating_add(len));
        let start = page_down(start);
        if end > ADDR_LIMIT || start >= end || len == 0 {
            return Err(Fault::Unmapped(start));
        }
        self.unmap(start, end - start);
        self.regions.insert(start, end);
        Ok(())
    }

    /// Unmaps `[start, start + len)` and frees its pages.
    pub fn unmap(&mut self, start: u64, len: u64) {
        let end = page_up(start.saturating_add(len)).min(ADDR_LIMIT);
        let start = page_down(start);
        if start >= end || len == 0 {
            return;
        }
        let hit: Vec<(u64, u64)> = self
            .regions
            .range(..end)
            .filter(|&(_, &e)| e > start)
            .map(|(&s, &e)| (s, e))
            .collect();
        for (s, e) in hit {
            self.regions.remove(&s);
            if s < start {
                self.regions.insert(s, start);
            }
            if e > end {
                self.regions.insert(end, e);
            }
        }
        self.drop_pages(start, end);
    }

    fn drop_pages(&mut self, start: u64, end: u64) {
        let mut pn = start >> 12;
        let last = end >> 12;
        while pn < last {
            let i1 = (pn >> 10) as usize;
            let leaf_end = ((pn >> 10) + 1) << 10;
            let stop = leaf_end.min(last);
            let whole = pn & 1023 == 0 && stop == leaf_end;
            if whole {
                self.root[i1] = None;
            } else if let Some(leaf_rc) = &mut self.root[i1] {
                let any = (pn..stop).any(|q| leaf_rc.pages[(q & 1023) as usize].is_some());
                if any {
                    let leaf = Rc::make_mut(leaf_rc);
                    for q in pn..stop {
                        leaf.pages[(q & 1023) as usize] = None;
                    }
                }
            }
            pn = stop;
        }
    }

    /// The lowest free range of `len` bytes between `base` and `limit`.
    pub fn find_free(&self, len: u64, base: u64, limit: u64) -> Option<u64> {
        let len = page_up(len);
        let mut candidate = base;
        for (&s, &e) in &self.regions {
            if e <= candidate {
                continue;
            }
            if s >= candidate.saturating_add(len) {
                break;
            }
            candidate = e;
        }
        (candidate.saturating_add(len) <= limit).then_some(candidate)
    }

    /// Creates the page of `addr` if it is mapped and not yet present.
    fn fault_in(&mut self, addr: u64) -> Result<(), Fault> {
        if addr >= ADDR_LIMIT {
            return Err(Fault::Unmapped(addr));
        }
        let (i1, i2, _) = split(addr);
        if let Some(leaf) = &self.root[i1]
            && leaf.pages[i2].is_some()
        {
            return Ok(());
        }
        if !self.is_mapped(addr) {
            return Err(Fault::Unmapped(addr));
        }
        if self.budget.full() {
            return Err(Fault::OutOfMemory);
        }
        let page = Rc::new(Page::new(&self.budget));
        let leaf_rc = self.root[i1].get_or_insert_with(|| {
            Rc::new(Leaf {
                pages: [const { None }; LEAF_LEN],
            })
        });
        Rc::make_mut(leaf_rc).pages[i2] = Some(page);
        Ok(())
    }

    /// The decoded instructions of the page that holds `addr`.
    #[inline]
    pub fn code_at(&mut self, addr: u64) -> Result<Rc<CodeCache>, Fault> {
        let (i1, i2, _) = split(addr);
        if addr < ADDR_LIMIT
            && let Some(leaf) = &self.root[i1]
            && let Some(page) = &leaf.pages[i2]
        {
            return Ok(page.code());
        }
        self.page_rc(addr).map(|page| page.code())
    }

    /// The page that holds `addr`, for reading.
    pub fn page_rc(&mut self, addr: u64) -> Result<Rc<Page>, Fault> {
        self.fault_in(addr)?;
        let (i1, i2, _) = split(addr);
        self.root[i1]
            .as_ref()
            .and_then(|leaf| leaf.pages[i2].clone())
            .ok_or(Fault::Unmapped(addr))
    }

    /// Reads `N` bytes at `addr`.
    #[inline]
    pub fn read<const N: usize>(&mut self, addr: u64) -> Result<[u8; N], Fault> {
        let (i1, i2, off) = split(addr);
        if addr < ADDR_LIMIT
            && off + N <= PAGE_SIZE as usize
            && let Some(leaf) = &self.root[i1]
            && let Some(page) = &leaf.pages[i2]
        {
            let mut out = [0u8; N];
            out.copy_from_slice(&page.data[off..off + N]);
            return Ok(out);
        }
        let mut out = [0u8; N];
        self.read_bytes(addr, &mut out)?;
        Ok(out)
    }

    /// Writes `N` bytes at `addr`.
    #[inline]
    pub fn write<const N: usize>(&mut self, addr: u64, val: [u8; N]) -> Result<(), Fault> {
        let (i1, i2, off) = split(addr);
        if addr < ADDR_LIMIT
            && off + N <= PAGE_SIZE as usize
            && let Some(leaf_rc) = &mut self.root[i1]
            && leaf_rc.pages[i2].is_some()
        {
            let leaf = Rc::make_mut(leaf_rc);
            if let Some(page_rc) = &mut leaf.pages[i2] {
                if Rc::strong_count(page_rc) != 1 && self.budget.full() {
                    return Err(Fault::OutOfMemory);
                }
                Rc::make_mut(page_rc).bytes_mut()[off..off + N].copy_from_slice(&val);
                return Ok(());
            }
        }
        self.write_bytes(addr, &val)
    }

    /// Fills `buf` from memory at `addr`.
    pub fn read_bytes(&mut self, mut addr: u64, buf: &mut [u8]) -> Result<(), Fault> {
        let mut done = 0;
        while done < buf.len() {
            self.fault_in(addr)?;
            let (i1, i2, off) = split(addr);
            let n = (PAGE_SIZE as usize - off).min(buf.len() - done);
            let page = self.root[i1]
                .as_ref()
                .and_then(|leaf| leaf.pages[i2].as_ref())
                .ok_or(Fault::Unmapped(addr))?;
            buf[done..done + n].copy_from_slice(&page.data[off..off + n]);
            done += n;
            addr += n as u64;
        }
        Ok(())
    }

    /// Copies `data` into memory at `addr`.
    pub fn write_bytes(&mut self, mut addr: u64, data: &[u8]) -> Result<(), Fault> {
        let mut done = 0;
        while done < data.len() {
            self.fault_in(addr)?;
            let (i1, i2, off) = split(addr);
            let n = (PAGE_SIZE as usize - off).min(data.len() - done);
            let leaf_rc = self.root[i1].as_mut().ok_or(Fault::Unmapped(addr))?;
            let leaf = Rc::make_mut(leaf_rc);
            let page_rc = leaf.pages[i2].as_mut().ok_or(Fault::Unmapped(addr))?;
            if Rc::strong_count(page_rc) != 1 && self.budget.full() {
                return Err(Fault::OutOfMemory);
            }
            Rc::make_mut(page_rc).bytes_mut()[off..off + n].copy_from_slice(&data[done..done + n]);
            done += n;
            addr += n as u64;
        }
        Ok(())
    }

    /// Reads a NUL-terminated string of at most `max` bytes (without the NUL).
    /// `None` if no NUL is found within `max` bytes.
    pub fn read_cstr(&mut self, mut addr: u64, max: usize) -> Result<Option<Vec<u8>>, Fault> {
        let mut out = Vec::new();
        loop {
            self.fault_in(addr)?;
            let (i1, i2, off) = split(addr);
            let page = self.root[i1]
                .as_ref()
                .and_then(|leaf| leaf.pages[i2].as_ref())
                .ok_or(Fault::Unmapped(addr))?;
            let chunk = &page.data[off..];
            if let Some(pos) = chunk.iter().position(|&b| b == 0) {
                out.extend_from_slice(&chunk[..pos]);
                return Ok((out.len() <= max).then_some(out));
            }
            out.extend_from_slice(chunk);
            if out.len() > max {
                return Ok(None);
            }
            addr += chunk.len() as u64;
        }
    }

    /// Reads a little-endian `u64`.
    pub fn read_u64(&mut self, addr: u64) -> Result<u64, Fault> {
        self.read::<8>(addr).map(u64::from_le_bytes)
    }

    /// Reads a little-endian `u32`.
    pub fn read_u32(&mut self, addr: u64) -> Result<u32, Fault> {
        self.read::<4>(addr).map(u32::from_le_bytes)
    }

    /// Writes a little-endian `u64`.
    pub fn write_u64(&mut self, addr: u64, val: u64) -> Result<(), Fault> {
        self.write(addr, val.to_le_bytes())
    }

    /// Writes a little-endian `u32`.
    pub fn write_u32(&mut self, addr: u64, val: u32) -> Result<(), Fault> {
        self.write(addr, val.to_le_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_covers_every_page_its_bytes_are_in() {
        let mut mem = AddressSpace::new(PageBudget::new(64, 64));
        // Two bytes over the end of a page are two pages.
        mem.map(0x1fff, 2).expect("map");
        assert!(mem.is_mapped(0x1000) && mem.is_mapped(0x2fff));
        assert!(!mem.is_mapped(0x3000) && !mem.is_mapped(0xfff));
        mem.write(0x1fff, [1u8, 2]).expect("write");
        mem.map(0x4000, 0x3000).expect("map");
        mem.unmap(0x4fff, 2);
        assert!(!mem.is_mapped(0x4000) && !mem.is_mapped(0x5fff));
        assert!(mem.is_mapped(0x6000));
        // No bytes are no page, wherever they are not.
        assert_eq!(mem.map(0x1000, 0), Err(Fault::Unmapped(0x1000)));
        assert_eq!(mem.map(0x6fff, 0), Err(Fault::Unmapped(0x6000)));
        mem.unmap(0x6fff, 0);
        assert!(mem.is_mapped(0x6000));
        assert!(mem.map(ADDR_LIMIT - 1, 2).is_err());
    }

    #[test]
    fn decoded_pages_are_kept_to_their_number() {
        let budget = PageBudget::new(64, 2);
        let mut mem = AddressSpace::new(budget.clone());
        mem.map(0x1000, 0x4000).expect("map");
        let a = mem.code_at(0x1000).expect("code");
        let b = mem.code_at(0x2000).expect("code");
        assert_eq!(budget.code_kept(), 2);
        // Kept: the same again.
        assert!(Rc::ptr_eq(&a, &mem.code_at(0x1000).expect("code")));
        // One more, and the oldest is kept no longer: its page has it as
        // long as it runs, and another afterwards.
        let c = mem.code_at(0x3000).expect("code");
        assert_eq!(budget.code_kept(), 2);
        assert!(Rc::ptr_eq(&a, &mem.code_at(0x1000).expect("code")));
        assert!(Rc::ptr_eq(&b, &mem.code_at(0x2000).expect("code")));
        assert!(Rc::ptr_eq(&c, &mem.code_at(0x3000).expect("code")));
        a.slots[0].set(7);
        drop(a);
        let a = mem.code_at(0x1000).expect("code");
        assert_eq!(a.slots[0].get(), 0);
        assert_eq!(budget.code_kept(), 2);
        // A page that is written to is decoded anew.
        c.slots[0].set(7);
        drop(c);
        mem.write(0x3000, [0u8; 4]).expect("write");
        assert_eq!(mem.code_at(0x3000).expect("code").slots[0].get(), 0);
        // A copy of the memory shares what was decoded.
        let mut copy = mem.clone();
        assert!(Rc::ptr_eq(
            &mem.code_at(0x3000).expect("code"),
            &copy.code_at(0x3000).expect("code")
        ));
        assert_eq!(budget.code_kept(), 2);
        // Never more, with no page at all to keep one for.
        drop((a, b));
        let none = PageBudget::new(64, 0);
        let mut mem = AddressSpace::new(none.clone());
        mem.map(0x1000, 0x1000).expect("map");
        let a = mem.code_at(0x1000).expect("code");
        assert!(Rc::ptr_eq(&a, &mem.code_at(0x1000).expect("code")));
        assert_eq!(none.code_kept(), 0);
    }
}
