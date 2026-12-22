//! The handle table of an instance (contract C2 §3): a handle names a
//! resource of the instance that got it, and a handle that was closed never
//! names a newer one.

use crate::Errno;

/// Bits of a handle that are the slot's index.
const INDEX_BITS: u32 = 12;
/// The highest generation a slot reaches. A slot freed at it is retired.
const MAX_GENERATION: u32 = (1 << 19) - 1;
/// Slots a table may have: an index has twelve bits.
const MAX_SLOTS: usize = 1 << INDEX_BITS;

/// A handle as a guest holds it: bits 0 to 11 the slot, bits 12 to 30 the
/// slot's generation. Never 0.
pub type Handle = u32;

#[derive(Debug)]
struct Slot<T> {
    /// From 1, so that the handle of slot 0 is not 0.
    generation: u32,
    /// When it was opened, among all the opens of the table.
    opened: u64,
    resource: Option<T>,
}

/// The open handles of one instance.
#[derive(Debug)]
pub struct HandleTable<T> {
    slots: Vec<Slot<T>>,
    limit: usize,
    open: usize,
    opens: u64,
}

impl<T> HandleTable<T> {
    /// A table that holds at most `limit` open handles (`limits.handles`).
    pub fn new(limit: usize) -> HandleTable<T> {
        HandleTable {
            slots: Vec::new(),
            limit: limit.min(MAX_SLOTS),
            open: 0,
            opens: 0,
        }
    }

    /// Open handles.
    pub fn len(&self) -> usize {
        self.open
    }

    /// Whether no handle is open.
    pub fn is_empty(&self) -> bool {
        self.open == 0
    }

    /// Opens a handle for `resource`, or refuses with `QUOTA_EXCEEDED` at
    /// the limit, or when every slot is in use or retired.
    pub fn open(&mut self, resource: T) -> Result<Handle, Errno> {
        if self.open >= self.limit {
            return Err(Errno::QuotaExceeded);
        }
        let free = |slot: &Slot<T>| slot.resource.is_none() && slot.generation <= MAX_GENERATION;
        let index = match self.slots.iter().position(free) {
            Some(index) => index,
            None if self.slots.len() < MAX_SLOTS => {
                self.slots.push(Slot {
                    generation: 1,
                    opened: 0,
                    resource: None,
                });
                self.slots.len() - 1
            }
            None => return Err(Errno::QuotaExceeded),
        };
        self.opens += 1;
        let slot = &mut self.slots[index];
        slot.resource = Some(resource);
        slot.opened = self.opens;
        self.open += 1;
        Ok(slot.generation << INDEX_BITS | index as u32)
    }

    fn slot(&mut self, handle: Handle) -> Result<&mut Slot<T>, Errno> {
        let index = (handle & (MAX_SLOTS as u32 - 1)) as usize;
        self.slots
            .get_mut(index)
            .filter(|slot| slot.generation == handle >> INDEX_BITS && slot.resource.is_some())
            .ok_or(Errno::NoSuchResource)
    }

    /// The resource `handle` names.
    pub fn get_mut(&mut self, handle: Handle) -> Result<&mut T, Errno> {
        self.slot(handle)?
            .resource
            .as_mut()
            .ok_or(Errno::NoSuchResource)
    }

    /// Closes `handle` and gives its resource back. The handle, and every
    /// copy of it, names nothing from then on.
    pub fn close(&mut self, handle: Handle) -> Result<T, Errno> {
        let slot = self.slot(handle)?;
        let resource = slot.resource.take().ok_or(Errno::NoSuchResource)?;
        // Past the maximum the slot is retired: `open` does not take it.
        slot.generation += 1;
        self.open -= 1;
        Ok(resource)
    }

    /// The resources of the open handles, in no order.
    pub fn resources(&self) -> impl Iterator<Item = &T> {
        self.slots.iter().filter_map(|slot| slot.resource.as_ref())
    }

    /// The open handles with their resources, in no order.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (Handle, &mut T)> {
        self.slots
            .iter_mut()
            .enumerate()
            .filter_map(|(index, slot)| {
                let handle = slot.generation << INDEX_BITS | index as u32;
                slot.resource.as_mut().map(|resource| (handle, resource))
            })
    }

    /// Closes every handle, as when the instance ends: the resources, the
    /// one opened last first.
    pub fn close_all(&mut self) -> Vec<T> {
        let mut open: Vec<(u64, T)> = self
            .slots
            .iter_mut()
            .filter_map(|slot| {
                let resource = slot.resource.take()?;
                slot.generation += 1;
                Some((slot.opened, resource))
            })
            .collect();
        self.open = 0;
        open.sort_unstable_by_key(|&(opened, _)| core::cmp::Reverse(opened));
        open.into_iter().map(|(_, resource)| resource).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_handle_names_its_resource_until_it_is_closed() {
        let mut table = HandleTable::new(4);
        let a = table.open("a").expect("opens");
        let b = table.open("b").expect("opens");
        assert!(a != 0 && b != 0 && a != b);
        assert_eq!(table.get_mut(a), Ok(&mut "a"));
        assert_eq!(table.close(a), Ok("a"));
        assert_eq!(table.get_mut(a), Err(Errno::NoSuchResource));
        assert_eq!(table.close(a), Err(Errno::NoSuchResource));
        assert_eq!(table.get_mut(b), Ok(&mut "b"));
        assert_eq!(table.len(), 1);
    }

    #[test]
    fn a_stale_handle_never_names_the_next_resource_of_its_slot() {
        let mut table = HandleTable::new(1);
        let old = table.open(1).expect("opens");
        table.close(old).expect("closes");
        let new = table.open(2).expect("opens");
        // The same slot, another generation.
        assert_eq!(old & 0xfff, new & 0xfff);
        assert_ne!(old, new);
        assert_eq!(table.get_mut(old), Err(Errno::NoSuchResource));
        assert_eq!(table.get_mut(new), Ok(&mut 2));
    }

    #[test]
    fn what_is_not_a_handle_names_nothing() {
        let mut table = HandleTable::new(2);
        let h = table.open(()).expect("opens");
        for bad in [0, h + 1, h ^ 0x1000, h | 0x8000_0000, u32::MAX, 0xfff] {
            assert_eq!(table.get_mut(bad), Err(Errno::NoSuchResource), "{bad:#x}");
        }
    }

    #[test]
    fn one_more_than_the_limit_is_refused() {
        let mut table = HandleTable::new(2);
        let a = table.open(1).expect("opens");
        table.open(2).expect("opens");
        assert_eq!(table.open(3), Err(Errno::QuotaExceeded));
        table.close(a).expect("closes");
        table.open(3).expect("opens again");
    }

    #[test]
    fn a_slot_whose_generations_are_used_up_is_retired() {
        let mut table = HandleTable::new(1);
        let first = table.open(()).expect("opens");
        table.close(first).expect("closes");
        // As if the slot had been opened and closed until its last generation.
        table.slots[0].generation = MAX_GENERATION;
        let last = table.open(()).expect("opens");
        assert_eq!(last >> INDEX_BITS, MAX_GENERATION);
        assert_eq!(last >> 31, 0, "bit 31 stays zero");
        table.close(last).expect("closes");
        // The next open takes a new slot, and the old handles stay dead.
        let next = table.open(()).expect("opens");
        assert_eq!(next & 0xfff, 1);
        assert_eq!(table.get_mut(last), Err(Errno::NoSuchResource));
        assert_eq!(table.get_mut(first), Err(Errno::NoSuchResource));
    }

    #[test]
    fn the_end_of_an_instance_closes_all_the_last_opened_first() {
        let mut table = HandleTable::new(8);
        let a = table.open("a").expect("opens");
        table.open("b").expect("opens");
        table.close(a).expect("closes");
        table.open("c").expect("opens, in the slot of a");
        table.open("d").expect("opens");
        assert_eq!(table.close_all(), ["d", "c", "b"]);
        assert!(table.is_empty());
        assert!(table.iter_mut().next().is_none());
        assert_eq!(table.close_all(), [""; 0]);
    }
}
