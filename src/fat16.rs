//! Read-only FAT16 with 512-byte sectors and ASCII 8.3 paths. Mount a volume
//! directly or supply its partition's starting LBA. No partition parser or LFN.

use crate::block::BlockRead;

#[derive(Debug, PartialEq, Eq)]
pub enum Error<E> {
    Disk(E),
    NotFat16,
    Corrupt,
    NotFound,
    InvalidPath,
    NotDirectory,
    IsDirectory,
}

pub struct Fat16<D> {
    disk: D,
    scratch: [u8; 512],
    start: u64,
    fat: u32,
    root: u32,
    root_entries: u32,
    data: u32,
    per_cluster: u32,
    clusters: u32,
    validated_file: Option<(u16, u32)>,
}

#[derive(Debug, Clone, Copy)]
pub struct Entry {
    /// Space-padded 8-byte base followed by a space-padded 3-byte extension.
    pub short_name: [u8; 11],
    pub len: u32,
    pub is_dir: bool,
    cluster: u16,
}

pub struct Directory {
    cluster: u16,
    slot: u32,
    left: u32,
    done: bool,
}

impl<D: BlockRead> Fat16<D> {
    /// Mount a volume whose filesystem contents remain unchanged while mounted.
    pub fn mount(mut disk: D, start: u64) -> Result<Self, Error<D::Error>> {
        let mut scratch = [0; 512];
        if disk.block_size() != 512 || start >= disk.block_count() {
            return Err(Error::NotFat16);
        }
        disk.read_block(start, &mut scratch).map_err(Error::Disk)?;
        let b = &scratch;
        let per_cluster = u32::from(b[13]);
        let fat = u32::from(word(b, 14));
        let fat_len = u32::from(word(b, 22));
        let root_entries = u32::from(word(b, 17));
        let short_total = u32::from(word(b, 19));
        let total = if short_total == 0 {
            dword(b, 32)
        } else {
            short_total
        };
        let root = fat + u32::from(b[16]) * fat_len;
        let data = root + root_entries.div_ceil(16);
        if word(b, 510) != 0xaa55
            || word(b, 11) != 512
            || !per_cluster.is_power_of_two()
            || per_cluster > 128
            || fat == 0
            || fat_len == 0
            || b[16] == 0
            || root_entries == 0
            || data >= total
            || u64::from(total) > disk.block_count() - start
        {
            return Err(Error::NotFat16);
        }
        let clusters = (total - data) / per_cluster;
        if !(4085..65525).contains(&clusters) || clusters + 2 > fat_len * 256 {
            return Err(Error::NotFat16);
        }
        Ok(Self {
            disk,
            scratch,
            start,
            fat,
            root,
            root_entries,
            data,
            per_cluster,
            clusters,
            validated_file: None,
        })
    }

    fn sector(&mut self, sector: u32) -> Result<&[u8; 512], Error<D::Error>> {
        self.disk
            .read_block(self.start + u64::from(sector), &mut self.scratch)
            .map_err(Error::Disk)?;
        Ok(&self.scratch)
    }

    fn cluster_sector(&self, cluster: u16) -> Result<u32, Error<D::Error>> {
        let n = u32::from(cluster);
        if n < 2 || n >= self.clusters + 2 || n >= 0xfff0 {
            return Err(Error::Corrupt);
        }
        Ok(self.data + (n - 2) * self.per_cluster)
    }

    fn next_cluster(&mut self, cluster: u16) -> Result<Option<u16>, Error<D::Error>> {
        self.cluster_sector(cluster)?;
        let n = usize::from(cluster) * 2;
        let fat = self.fat + (n / 512) as u32;
        let next = word(self.sector(fat)?, n % 512);
        if next >= 0xfff8 {
            return Ok(None);
        }
        self.cluster_sector(next)?;
        Ok(Some(next))
    }

    fn validate_file_chain(&mut self, first: u16, count: u32) -> Result<(), Error<D::Error>> {
        if count > self.clusters {
            return Err(Error::Corrupt);
        }
        if self.validated_file == Some((first, count)) {
            return Ok(());
        }

        let mut cluster = first;
        // A chain with a repeated cluster cannot reach an end marker. Requiring
        // the marker at the exact length detects cycles without a visited set.
        for remaining in (0..count).rev() {
            match (remaining, self.next_cluster(cluster)?) {
                (0, None) => {
                    self.validated_file = Some((first, count));
                    return Ok(());
                }
                (1.., Some(next)) => cluster = next,
                _ => return Err(Error::Corrupt),
            }
        }
        Err(Error::Corrupt)
    }

    pub fn root_dir(&self) -> Directory {
        Directory {
            cluster: 0,
            slot: 0,
            left: self.clusters,
            done: false,
        }
    }

    /// Use entries and cursors with the same mounted volume that produced them.
    pub fn open_dir(&self, entry: Entry) -> Result<Directory, Error<D::Error>> {
        if !entry.is_dir {
            return Err(Error::NotDirectory);
        }
        self.cluster_sector(entry.cluster)?;
        Ok(Directory {
            cluster: entry.cluster,
            ..self.root_dir()
        })
    }

    pub fn next_entry(&mut self, dir: &mut Directory) -> Result<Option<Entry>, Error<D::Error>> {
        while !dir.done {
            let cluster_slots = self.per_cluster * 16;
            let first = if dir.cluster == 0 {
                if dir.slot >= self.root_entries {
                    break;
                }
                self.root
            } else {
                if dir.slot >= cluster_slots {
                    let Some(next) = self.next_cluster(dir.cluster)? else {
                        break;
                    };
                    dir.left = dir
                        .left
                        .checked_sub(1)
                        .filter(|&n| n != 0)
                        .ok_or(Error::Corrupt)?;
                    dir.cluster = next;
                    dir.slot = 0;
                }
                self.cluster_sector(dir.cluster)?
            };
            let start = (dir.slot % 16) as usize * 32;
            let raw = &self.sector(first + dir.slot / 16)?[start..start + 32];
            dir.slot += 1;
            if raw[0] == 0 {
                break;
            }
            if raw[0] == 0xe5 || raw[0] == b'.' || raw[11] & 8 != 0 {
                continue;
            }
            return Ok(Some(Entry {
                short_name: raw[..11].try_into().unwrap(),
                is_dir: raw[11] & 16 != 0,
                cluster: word(raw, 26),
                len: dword(raw, 28),
            }));
        }
        dir.done = true;
        Ok(None)
    }

    pub fn lookup(&mut self, path: &[u8]) -> Result<Entry, Error<D::Error>> {
        let mut parts = path
            .strip_prefix(b"/")
            .unwrap_or(path)
            .split(|&c| c == b'/')
            .peekable();
        let mut dir = self.root_dir();
        while let Some(part) = parts.next() {
            let name = short_name(part).ok_or(Error::InvalidPath)?;
            let entry = loop {
                let entry = self.next_entry(&mut dir)?.ok_or(Error::NotFound)?;
                if entry.short_name == name {
                    break entry;
                }
            };
            if parts.peek().is_none() {
                return Ok(entry);
            }
            dir = self.open_dir(entry)?;
        }
        Err(Error::InvalidPath)
    }

    /// Read at most `out.len()` bytes, returning zero at EOF. For nonempty
    /// reads, validate the file's entire cluster chain before copying data.
    pub fn read_at(
        &mut self,
        entry: Entry,
        offset: u32,
        out: &mut [u8],
    ) -> Result<usize, Error<D::Error>> {
        if entry.is_dir {
            return Err(Error::IsDirectory);
        }
        let available = usize::try_from(entry.len.saturating_sub(offset)).unwrap_or(usize::MAX);
        let len = out.len().min(available);
        if len == 0 {
            return Ok(0);
        }
        let cluster_bytes = self.per_cluster * 512;
        self.validate_file_chain(entry.cluster, entry.len.div_ceil(cluster_bytes))?;
        let mut cluster = entry.cluster;
        for _ in 0..offset / cluster_bytes {
            cluster = self.next_cluster(cluster)?.ok_or(Error::Corrupt)?;
        }
        let mut within = offset % cluster_bytes;
        let mut copied = 0;
        while copied < len {
            let sector = self.cluster_sector(cluster)? + within / 512;
            let start = within as usize % 512;
            let n = (len - copied).min(512 - start);
            out[copied..copied + n].copy_from_slice(&self.sector(sector)?[start..start + n]);
            copied += n;
            within += n as u32;
            if within == cluster_bytes && copied < len {
                cluster = self.next_cluster(cluster)?.ok_or(Error::Corrupt)?;
                within = 0;
            }
        }
        Ok(copied)
    }
}

fn short_name(part: &[u8]) -> Option<[u8; 11]> {
    let mut parts = part.split(|&b| b == b'.');
    let base = parts.next()?;
    let ext = match parts.next() {
        Some([]) => return None,
        Some(ext) => ext,
        None => b"",
    };
    if base.is_empty() || base.len() > 8 || ext.len() > 3 || parts.next().is_some() {
        return None;
    }
    let mut name = [b' '; 11];
    let (prefix, suffix) = name.split_at_mut(8);
    for (out, b) in prefix
        .iter_mut()
        .zip(base)
        .chain(suffix.iter_mut().zip(ext))
    {
        if !b.is_ascii_alphanumeric() && !b"!#$%&'()-@^_`{}~".contains(b) {
            return None;
        }
        *out = b.to_ascii_uppercase();
    }
    Some(name)
}

fn word(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes(b[i..i + 2].try_into().unwrap())
}
fn dword(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}
