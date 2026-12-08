use anyhow::{anyhow, bail, Context, Result};
use d_remote_protocol::VirtualFileEntry;
use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Maximum bytes returned in a single on-demand file chunk read (512 KiB).
pub const MAX_READ_CHUNK_LEN: usize = 512 * 1024;
/// Maximum number of entries in a single clipboard offer to prevent accidental whole-drive copies.
pub const MAX_OFFER_ENTRIES: usize = 50_000;

struct StoredOffer {
    offer_id: u64,
    paths: Vec<PathBuf>,
}

/// Holds local file paths offered to the remote peer via Ctrl+C so we can serve
/// on-demand `FileReadRequest` chunks when the remote peer presses Ctrl+V.
pub struct LocalOfferStore {
    next_offer_id: u64,
    offers: VecDeque<StoredOffer>,
}

impl Default for LocalOfferStore {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalOfferStore {
    pub fn new() -> Self {
        Self {
            next_offer_id: 1,
            offers: VecDeque::new(),
        }
    }

    /// Scan local files/folders and register an offer. Returns `(offer_id, entries)`.
    pub fn register_paths(&mut self, root_paths: &[PathBuf]) -> Result<(u64, Vec<VirtualFileEntry>)> {
        let mut entries = Vec::new();
        let mut real_paths = Vec::new();

        for root in root_paths {
            let Some(name) = root.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            collect_recursive(root, name, &mut entries, &mut real_paths)?;
        }

        if entries.is_empty() {
            bail!("no readable files or directories found");
        }

        let offer_id = self.next_offer_id;
        self.next_offer_id += 1;

        self.offers.push_back(StoredOffer {
            offer_id,
            paths: real_paths,
        });
        // Keep only the 4 most recent clipboard offers in memory.
        while self.offers.len() > 4 {
            self.offers.pop_front();
        }

        Ok((offer_id, entries))
    }

    /// Read a chunk of bytes from a previously offered local file.
    pub fn read_chunk(
        &self,
        offer_id: u64,
        file_index: u32,
        offset: u64,
        length: u32,
    ) -> Result<(Vec<u8>, bool)> {
        let offer = self
            .offers
            .iter()
            .find(|o| o.offer_id == offer_id)
            .ok_or_else(|| anyhow!("clipboard offer {} expired or not found", offer_id))?;

        let path = offer
            .paths
            .get(file_index as usize)
            .ok_or_else(|| anyhow!("file index {} out of range", file_index))?;

        let mut file =
            File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
        let file_len = file.metadata()?.len();

        if offset >= file_len {
            return Ok((Vec::new(), true));
        }

        let to_read = (length as usize)
            .min(MAX_READ_CHUNK_LEN)
            .min((file_len - offset) as usize);

        file.seek(SeekFrom::Start(offset))?;
        let mut buf = vec![0u8; to_read];
        let mut filled = 0usize;
        while filled < to_read {
            let n = file.read(&mut buf[filled..])?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        buf.truncate(filled);
        let eof = offset + (filled as u64) >= file_len || filled == 0;
        Ok((buf, eof))
    }
}

fn collect_recursive(
    real_path: &Path,
    rel_path: &str,
    entries: &mut Vec<VirtualFileEntry>,
    real_paths: &mut Vec<PathBuf>,
) -> Result<()> {
    if entries.len() >= MAX_OFFER_ENTRIES {
        return Ok(());
    }

    let meta = match fs::metadata(real_path) {
        Ok(m) => m,
        Err(_) => return Ok(()),
    };

    let modified_unix_secs = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    let index = entries.len() as u32;
    let is_dir = meta.is_dir();

    entries.push(VirtualFileEntry {
        index,
        relative_path: rel_path.to_string(),
        size: if is_dir { 0 } else { meta.len() },
        is_dir,
        modified_unix_secs,
    });
    real_paths.push(real_path.to_path_buf());

    if is_dir {
        if let Ok(read_dir) = fs::read_dir(real_path) {
            let mut children: Vec<_> = read_dir.filter_map(|e| e.ok()).collect();
            children.sort_by_key(|e| e.file_name());
            for child in children {
                let child_path = child.path();
                if let Some(child_name) = child.file_name().to_str() {
                    // Windows FILEDESCRIPTORW expects backslash-separated relative paths.
                    let child_rel = format!("{}\\{}", rel_path, child_name);
                    collect_recursive(&child_path, &child_rel, entries, real_paths)?;
                }
            }
        }
    }

    Ok(())
}

/// Default destination folder on Host when Viewer drops files onto the remote canvas.
pub fn default_drop_destination_dir() -> PathBuf {
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let desktop = PathBuf::from(&profile).join("Desktop");
        if desktop.is_dir() {
            return desktop;
        }
        let downloads = PathBuf::from(&profile).join("Downloads");
        if downloads.is_dir() {
            return downloads;
        }
    }
    std::env::temp_dir()
}

/// Sanitize a relative path received over the network to prevent directory traversal (`..`, root, drive prefix).
pub fn sanitize_relative_path(rel: &str) -> Option<PathBuf> {
    let mut clean = PathBuf::new();
    for part in rel.split(['\\', '/']) {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || part.contains(':') {
            return None;
        }
        clean.push(part);
    }
    if clean.as_os_str().is_empty() {
        None
    } else {
        Some(clean)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_scan_and_read_chunks() {
        let tmp = std::env::temp_dir().join(format!("d_remote_test_{}", std::process::id()));
        let sub = tmp.join("nested");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&sub).unwrap();

        let file_a = tmp.join("hello.txt");
        let file_b = sub.join("data.bin");
        fs::write(&file_a, b"Hello RDP clipboard!").unwrap();
        let big_payload: Vec<u8> = (0..10_000).map(|i| (i % 251) as u8).collect();
        fs::write(&file_b, &big_payload).unwrap();

        let mut store = LocalOfferStore::new();
        let (offer_id, entries) = store.register_paths(&[tmp.clone()]).unwrap();
        assert_eq!(entries.len(), 4); // root dir, hello.txt, nested dir, nested\data.bin
        assert!(entries[0].is_dir);

        let bin_entry = entries
            .iter()
            .find(|e| e.relative_path.ends_with("nested\\data.bin"))
            .unwrap();
        assert_eq!(bin_entry.size, 10_000);

        let (c1, eof1) = store.read_chunk(offer_id, bin_entry.index, 0, 4096).unwrap();
        assert_eq!(c1.len(), 4096);
        assert!(!eof1);
        assert_eq!(&c1[..], &big_payload[0..4096]);

        let (c2, eof2) = store.read_chunk(offer_id, bin_entry.index, 4096, 8192).unwrap();
        assert_eq!(c2.len(), 10_000 - 4096);
        assert!(eof2);
        assert_eq!(&c2[..], &big_payload[4096..]);

        let _ = fs::remove_dir_all(&tmp);
    }
}
