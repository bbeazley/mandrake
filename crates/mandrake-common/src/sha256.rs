#[cfg(not(target_arch = "wasm32"))]
use std::collections::{HashMap, VecDeque};
#[cfg(not(target_arch = "wasm32"))]
use std::fs::File;
#[cfg(not(target_arch = "wasm32"))]
use std::io::{self, Read};
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Mutex;
#[cfg(not(target_arch = "wasm32"))]
use std::time::SystemTime;

const SHA256_INIT: [u32; 8] = [
    0x6a09_e667,
    0xbb67_ae85,
    0x3c6e_f372,
    0xa54f_f53a,
    0x510e_527f,
    0x9b05_688c,
    0x1f83_d9ab,
    0x5be0_cd19,
];

const SHA256_K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

#[derive(Clone)]
pub struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256 {
    pub const fn new() -> Self {
        Self {
            state: SHA256_INIT,
            buf: [0u8; 64],
            buf_len: 0,
            total_len: 0,
        }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);

        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                compress(&mut self.state, &block);
                self.buf_len = 0;
            }
        }

        while data.len() >= 64 {
            let block: &[u8; 64] = data[..64].try_into().expect("64 bytes");
            compress(&mut self.state, block);
            data = &data[64..];
        }

        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    pub fn finalize(mut self) -> [u8; 32] {
        let bit_len = self.total_len.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;

        if self.buf_len > 56 {
            self.buf[self.buf_len..64].fill(0);
            let block = self.buf;
            compress(&mut self.state, &block);
            self.buf_len = 0;
        }

        self.buf[self.buf_len..56].fill(0);
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buf;
        compress(&mut self.state, &block);

        let mut out = [0u8; 32];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    pub fn finalize_hex(self) -> String {
        hex_encode(&self.finalize())
    }

    pub fn finalize_prefix(self) -> String {
        let digest = self.finalize();
        hex_encode(&digest[..8])
    }
}

fn compress(state: &mut [u32; 8], block: &[u8; 64]) {
    let mut w = [0u32; 64];
    for i in 0..16 {
        w[i] = u32::from_be_bytes([
            block[i * 4],
            block[i * 4 + 1],
            block[i * 4 + 2],
            block[i * 4 + 3],
        ]);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }

    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;

    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ ((!e) & g);
        let temp1 = h
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(SHA256_K[i])
            .wrapping_add(w[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let temp2 = s0.wrapping_add(maj);

        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(temp1);
        d = c;
        c = b;
        b = a;
        a = temp1.wrapping_add(temp2);
    }

    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
    state[4] = state[4].wrapping_add(e);
    state[5] = state[5].wrapping_add(f);
    state[6] = state[6].wrapping_add(g);
    state[7] = state[7].wrapping_add(h);
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize()
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(TABLE[(b >> 4) as usize] as char);
        out.push(TABLE[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex_encode(&sha256(data))
}

pub fn sha256_prefix(data: &[u8]) -> String {
    let digest = sha256(data);
    hex_encode(&digest[..8])
}

#[cfg(not(target_arch = "wasm32"))]
type FileCacheKey = (PathBuf, u64);
#[cfg(not(target_arch = "wasm32"))]
type FileCacheEntry = (Option<SystemTime>, [u8; 32]);

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Default)]
struct FileSha256CacheInner {
    map: HashMap<FileCacheKey, FileCacheEntry>,
    order: VecDeque<FileCacheKey>,
}

/// Thread-safe FIFO-bounded cache of file SHA-256 digests keyed by `(path, size)` and
/// validated against the file's modification timestamp.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
pub struct FileSha256Cache {
    max_entries: usize,
    inner: Mutex<FileSha256CacheInner>,
}

#[cfg(not(target_arch = "wasm32"))]
impl FileSha256Cache {
    pub fn new(max_entries: usize) -> Self {
        Self {
            max_entries: max_entries.max(1),
            inner: Mutex::new(FileSha256CacheInner::default()),
        }
    }

    pub fn len(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .map
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, path: &Path, size: u64, modified: Option<SystemTime>) -> Option<[u8; 32]> {
        let key = (path.to_path_buf(), size);
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let &(cached_mod, digest) = guard.map.get(&key)?;
        if cached_mod == modified {
            Some(digest)
        } else {
            None
        }
    }

    pub fn insert(&self, path: PathBuf, size: u64, modified: Option<SystemTime>, digest: [u8; 32]) {
        let key = (path, size);
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let std::collections::hash_map::Entry::Occupied(mut slot) = inner.map.entry(key.clone())
        {
            slot.insert((modified, digest));
        } else {
            while inner.map.len() >= self.max_entries {
                let Some(oldest) = inner.order.pop_front() else {
                    inner.map.clear();
                    break;
                };
                inner.map.remove(&oldest);
            }
            inner.order.push_back(key.clone());
            inner.map.insert(key, (modified, digest));
        }
    }

    /// Returns a cached SHA-256 digest for `(path, size, modified)`, or streams the file to
    /// compute and cache it. Returns `Ok(None)` if the file's byte count no longer matches `size`.
    pub fn get_or_hash(
        &self,
        path: &Path,
        size: u64,
        modified: Option<SystemTime>,
    ) -> io::Result<Option<[u8; 32]>> {
        if let Some(digest) = self.get(path, size, modified) {
            return Ok(Some(digest));
        }
        let mut file = File::open(path)?;
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 32 * 1024];
        let mut read_total = 0u64;
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            read_total = read_total.saturating_add(n as u64);
            if read_total > size {
                return Ok(None);
            }
            hasher.update(&buf[..n]);
        }
        if read_total != size {
            return Ok(None);
        }
        let digest = hasher.finalize();
        self.insert(path.to_path_buf(), size, modified, digest);
        Ok(Some(digest))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_standard_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(sha256_prefix(b"abc"), "ba7816bf8f01cfea");
        assert_eq!(sha256_prefix(&[b'a'; 1000]), "41edece42d63e8d9");
    }

    #[test]
    fn sha256_streaming_matches_oneshot() {
        let payload = b"the quick brown fox jumps over the lazy dog 0123456789 repeated";
        let mut hasher = Sha256::new();
        for chunk in payload.chunks(7) {
            hasher.update(chunk);
        }
        assert_eq!(hasher.clone().finalize_hex(), sha256_hex(payload));
        assert_eq!(hasher.finalize_prefix(), sha256_prefix(payload));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn file_sha256_cache_fifo_eviction_and_mtime_check() {
        use std::time::{Duration, UNIX_EPOCH};

        let cache = FileSha256Cache::new(2);
        let t1 = Some(UNIX_EPOCH + Duration::from_secs(100));
        let t2 = Some(UNIX_EPOCH + Duration::from_secs(200));
        let d1 = sha256(b"one");
        let d2 = sha256(b"two");
        let d3 = sha256(b"three");

        cache.insert(PathBuf::from("a"), 3, t1, d1);
        cache.insert(PathBuf::from("b"), 3, t1, d2);
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.get(Path::new("a"), 3, t1), Some(d1));
        assert_eq!(cache.get(Path::new("a"), 3, t2), None);

        // Updating an existing key refreshes its value without growing or evicting.
        cache.insert(PathBuf::from("a"), 3, t2, d2);
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.get(Path::new("a"), 3, t2), Some(d2));

        // Inserting a third distinct key evicts the oldest ("a") in FIFO order.
        cache.insert(PathBuf::from("c"), 5, t1, d3);
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.get(Path::new("a"), 3, t2), None);
        assert_eq!(cache.get(Path::new("b"), 3, t1), Some(d2));
        assert_eq!(cache.get(Path::new("c"), 5, t1), Some(d3));
    }
}
