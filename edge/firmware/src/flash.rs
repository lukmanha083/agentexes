//! The flash partition of the image store (contract C4 §2.1) as the store
//! of `edge-core` uses it.

use edge_core::store::{Flash, FlashError, PAGE};
use esp_idf_svc::sys;

/// Partition type of the image store: the first of the types ESP-IDF
/// leaves to applications.
const TYPE: sys::esp_partition_type_t = 0x40;

/// The partition `images` of partitions.csv.
pub struct PartitionFlash(*const sys::esp_partition_t);

// SAFETY: the pointer is to an entry of ESP-IDF's partition table, which
// lives as long as the program and is never changed; the partition calls
// may come from any task.
unsafe impl Send for PartitionFlash {}

impl PartitionFlash {
    /// The partition, if the flash has one whose erase unit is a page.
    pub fn find() -> Option<PartitionFlash> {
        // SAFETY: the label is NUL-terminated; a pointer that is not null
        // is to an entry of the partition table, which is never freed.
        let fits = unsafe {
            let partition = sys::esp_partition_find_first(
                TYPE,
                sys::esp_partition_subtype_t_ESP_PARTITION_SUBTYPE_ANY,
                c"images".as_ptr(),
            );
            (!partition.is_null() && (*partition).erase_size == PAGE).then_some(partition)
        };
        fits.map(PartitionFlash)
    }
}

fn done(code: sys::esp_err_t) -> Result<(), FlashError> {
    if code == sys::ESP_OK {
        Ok(())
    } else {
        log::error!("[store] flash error {code}");
        Err(FlashError)
    }
}

impl Flash for PartitionFlash {
    fn pages(&self) -> u32 {
        // SAFETY: see `find`.
        unsafe { (*self.0).size / PAGE }
    }

    fn read(&self, offset: u32, buf: &mut [u8]) -> Result<(), FlashError> {
        // SAFETY: `buf` is valid for the bytes written to it; ESP-IDF
        // refuses a range outside the partition.
        done(unsafe {
            sys::esp_partition_read(self.0, offset as usize, buf.as_mut_ptr().cast(), buf.len())
        })
    }

    fn write(&mut self, offset: u32, data: &[u8]) -> Result<(), FlashError> {
        // SAFETY: `data` is valid for the bytes read from it; ESP-IDF
        // refuses a range outside the partition.
        done(unsafe {
            sys::esp_partition_write(self.0, offset as usize, data.as_ptr().cast(), data.len())
        })
    }

    fn erase(&mut self, page: u32) -> Result<(), FlashError> {
        // SAFETY: ESP-IDF refuses a range outside the partition.
        done(unsafe {
            sys::esp_partition_erase_range(self.0, (page * PAGE) as usize, PAGE as usize)
        })
    }
}
