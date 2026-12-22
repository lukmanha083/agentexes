//! The key-value stores of the containers (contract C2 §6.6), in the NVS
//! partition of the firmware: each container has a namespace of its own,
//! `kv<n>`, and the namespace `edge-kv` says which container has which
//! `n`. A container names no namespace: the host finds its own by its id.
//!
//! An NVS key has 15 characters, a container's key up to 31 bytes: an
//! entry is stored under the first 60 bits of its key's SHA-256, and
//! holds the length of the key, the key and the value.

use core::ffi::CStr;
use std::ffi::CString;
use std::sync::Mutex;

use edge_core::store::digest;
use edge_core::Errno;
use esp_idf_svc::sys;

use crate::lock;

/// Longest key, and longest value (C2 §6.6).
pub const MAX_KEY: usize = 31;
pub const MAX_VALUE: usize = 1024;

/// Which container has which namespace: `n<number>` to its id.
const INDEX: &CStr = c"edge-kv";
/// Namespaces there may be: NVS has room for 254 names, and the firmware
/// uses some.
const MOST: u8 = 200;

/// Held for every change of the index, and for a `set`, whose quota is
/// counted before it is written.
static CHANGES: Mutex<()> = Mutex::new(());

/// The store of one container.
#[derive(Clone, Copy)]
pub struct Store(u8);

fn checked(code: sys::esp_err_t) -> Result<(), Errno> {
    match code {
        sys::ESP_OK => Ok(()),
        sys::ESP_ERR_NVS_NOT_FOUND => Err(Errno::NoSuchResource),
        sys::ESP_ERR_NVS_NOT_ENOUGH_SPACE | sys::ESP_ERR_NVS_PAGE_FULL => Err(Errno::NoSpace),
        _ => Err(Errno::IoError),
    }
}

/// An open namespace, closed when dropped.
struct Space(sys::nvs_handle_t);

impl Space {
    fn open(name: &CStr) -> Result<Space, Errno> {
        let mut handle = 0;
        // SAFETY: the name is NUL-terminated, and the handle is written
        // before the call returns.
        let code = unsafe {
            sys::nvs_open(
                name.as_ptr(),
                sys::nvs_open_mode_t_NVS_READWRITE,
                &mut handle,
            )
        };
        checked(code).map(|()| Space(handle))
    }

    /// The blob at `key`.
    fn get(&self, key: &CStr) -> Result<Vec<u8>, Errno> {
        let mut len = 0;
        // SAFETY: with no buffer the call writes the length only; then
        // the buffer has that length.
        unsafe {
            checked(sys::nvs_get_blob(
                self.0,
                key.as_ptr(),
                core::ptr::null_mut(),
                &mut len,
            ))?;
            let mut blob = vec![0u8; len];
            checked(sys::nvs_get_blob(
                self.0,
                key.as_ptr(),
                blob.as_mut_ptr().cast(),
                &mut len,
            ))?;
            // Shorter, if it was set again between the two calls.
            blob.truncate(len);
            Ok(blob)
        }
    }

    /// Writes `blob` at `key`: after a power cut the old or the new one is
    /// there, which is what NVS does for one blob.
    fn set(&self, key: &CStr, blob: &[u8]) -> Result<(), Errno> {
        // SAFETY: the key is NUL-terminated and the blob is read for its
        // length.
        let code = unsafe {
            match sys::nvs_set_blob(self.0, key.as_ptr(), blob.as_ptr().cast(), blob.len()) {
                sys::ESP_OK => sys::nvs_commit(self.0),
                code => code,
            }
        };
        checked(code)
    }

    fn erase(&self, key: &CStr) -> Result<(), Errno> {
        // SAFETY: the key is NUL-terminated.
        let code = unsafe {
            match sys::nvs_erase_key(self.0, key.as_ptr()) {
                sys::ESP_OK => sys::nvs_commit(self.0),
                code => code,
            }
        };
        checked(code)
    }

    fn erase_all(&self) -> Result<(), Errno> {
        // SAFETY: the handle is open.
        let code = unsafe {
            match sys::nvs_erase_all(self.0) {
                sys::ESP_OK => sys::nvs_commit(self.0),
                code => code,
            }
        };
        checked(code)
    }
}

impl Drop for Space {
    fn drop(&mut self) {
        // SAFETY: the handle is open, and closed once.
        unsafe { sys::nvs_close(self.0) };
    }
}

/// The NVS keys of the blobs in `namespace`: all of them, or an error.
/// What is done with a part of them would be done to the wrong store.
fn entries(namespace: &CStr) -> Result<Vec<CString>, Errno> {
    let mut found = Vec::new();
    let mut at: sys::nvs_iterator_t = core::ptr::null_mut();
    // SAFETY: the names are NUL-terminated; the iterator is the one the
    // calls made, and is released once, also when it is null.
    unsafe {
        let mut code = sys::nvs_entry_find(
            c"nvs".as_ptr(),
            namespace.as_ptr(),
            sys::nvs_type_t_NVS_TYPE_BLOB,
            &mut at,
        );
        while code == sys::ESP_OK {
            let mut info = sys::nvs_entry_info_t::default();
            code = sys::nvs_entry_info(at, &mut info);
            if code == sys::ESP_OK {
                found.push(CStr::from_ptr(info.key.as_ptr()).to_owned());
                code = sys::nvs_entry_next(&mut at);
            }
        }
        sys::nvs_release_iterator(at);
        // Not found: there are none, or no more.
        match code {
            sys::ESP_ERR_NVS_NOT_FOUND => Ok(found),
            _ => Err(Errno::IoError),
        }
    }
}

fn name(prefix: char, number: u8) -> CString {
    CString::new(format!("{prefix}{number}")).unwrap_or_default()
}

/// The number of the namespace whose owner the index has at `key`.
fn number(key: &CStr) -> Option<u8> {
    key.to_str().ok()?.strip_prefix('n')?.parse().ok()
}

/// The number of the namespace of container `id` in the index, if it has
/// one, and the numbers that are taken. An owner that cannot be read is
/// an error: it may be `id`.
fn numbered(index: &Space, id: &[u8; 16]) -> Result<(Option<u8>, Vec<u8>), Errno> {
    let mut taken = Vec::new();
    let mut ours = None;
    for key in entries(INDEX)? {
        let Some(number) = number(&key) else { continue };
        taken.push(number);
        if index.get(&key)? == id {
            ours = Some(number);
        }
    }
    Ok((ours, taken))
}

/// The NVS key of a container's key.
fn hashed(key: &[u8]) -> CString {
    let text = edge_proto::hex(&digest(key)[..8]);
    CString::new(&text[..15]).unwrap_or_default()
}

/// The key and the value of an entry.
fn split(blob: &[u8]) -> Option<(&[u8], &[u8])> {
    let (&len, rest) = blob.split_first()?;
    rest.split_at_checked(len as usize)
}

/// Erases the namespace `number` and then its entry `key` of the index:
/// the number is not another container's before what was stored under it
/// is gone.
fn give_back(index: &Space, key: &CStr, number: u8) {
    let erased = Space::open(&name('k', number))
        .and_then(|space| space.erase_all())
        .and_then(|()| index.erase(key));
    if let Err(e) = erased {
        log::error!("[kv] store {number} not given back: {e:?}");
    }
}

impl Store {
    /// The store of container `id`, made if it has none yet.
    pub fn open(id: &[u8; 16]) -> Result<Store, Errno> {
        let _changes = lock(&CHANGES);
        let index = Space::open(INDEX)?;
        let (ours, taken) = numbered(&index, id)?;
        if let Some(number) = ours {
            return Ok(Store(number));
        }
        let number = (0..MOST)
            .find(|n| !taken.contains(n))
            .ok_or(Errno::NoSpace)?;
        // What an owner before it left there, if its erasing was cut
        // short: not another's before it is gone.
        Space::open(&name('k', number))?.erase_all()?;
        index.set(&name('n', number), id)?;
        Ok(Store(number))
    }

    /// Deletes the store of container `id`, if it has one.
    pub fn delete(id: &[u8; 16]) {
        let _changes = lock(&CHANGES);
        let Ok(index) = Space::open(INDEX) else {
            return;
        };
        match numbered(&index, id) {
            Ok((Some(number), _)) => give_back(&index, &name('n', number), number),
            Ok((None, _)) => {}
            Err(e) => {
                log::error!("[kv] the store of an uninstalled container not looked for: {e:?}")
            }
        }
    }

    /// Deletes every store but those of the containers `kept`: what a
    /// container that was run and not installed left behind.
    pub fn sweep(kept: &[[u8; 16]]) {
        let _changes = lock(&CHANGES);
        let Ok(index) = Space::open(INDEX) else {
            return;
        };
        let Ok(keys) = entries(INDEX) else {
            return;
        };
        for key in keys {
            // An owner that cannot be read may be one that is kept.
            let (Ok(owner), Some(number)) = (index.get(&key), number(&key)) else {
                continue;
            };
            if !kept.iter().any(|id| id[..] == owner[..]) {
                give_back(&index, &key, number);
            }
        }
    }

    fn space(&self) -> Result<Space, Errno> {
        Space::open(&name('k', self.0))
    }

    /// The value of `key`.
    pub fn get(&self, key: &[u8]) -> Result<Vec<u8>, Errno> {
        let blob = self.space()?.get(&hashed(key))?;
        match split(&blob) {
            Some((stored, value)) if stored == key => Ok(value.to_vec()),
            _ => Err(Errno::NoSuchResource),
        }
    }

    /// The keys of the store, and the bytes each takes with its value:
    /// all of them, or an error.
    fn all(&self, space: &Space) -> Result<Vec<(Vec<u8>, usize)>, Errno> {
        entries(&name('k', self.0))?
            .iter()
            .map(|entry| {
                let blob = space.get(entry)?;
                let (key, value) = split(&blob).ok_or(Errno::IoError)?;
                Ok((key.to_vec(), key.len() + value.len()))
            })
            .collect()
    }

    /// Sets `key` to `value`, unless the store would then hold more than
    /// `quota` bytes of keys and values.
    pub fn set(&self, key: &[u8], value: &[u8], quota: u64) -> Result<(), Errno> {
        let _changes = lock(&CHANGES);
        let space = self.space()?;
        let entry = hashed(key);
        let all = self.all(&space)?;
        // Two keys of one hash: 60 bits of SHA-256, so not by chance.
        if space.get(&entry).is_ok() && !all.iter().any(|(stored, _)| stored == key) {
            return Err(Errno::IoError);
        }
        let others: usize = all
            .iter()
            .filter(|(stored, _)| stored != key)
            .map(|(_, n)| n)
            .sum();
        if (others + key.len() + value.len()) as u64 > quota {
            return Err(Errno::QuotaExceeded);
        }
        let mut blob = Vec::with_capacity(1 + key.len() + value.len());
        blob.push(key.len() as u8);
        blob.extend_from_slice(key);
        blob.extend_from_slice(value);
        space.set(&entry, &blob)
    }

    /// Deletes `key`.
    pub fn remove(&self, key: &[u8]) -> Result<(), Errno> {
        self.get(key)?;
        self.space()?.erase(&hashed(key))
    }

    /// The keys of the store.
    pub fn keys(&self) -> Result<Vec<Vec<u8>>, Errno> {
        let space = self.space()?;
        Ok(self.all(&space)?.into_iter().map(|(key, _)| key).collect())
    }
}
