use std::num::{NonZeroU16, NonZeroUsize};
use bitflags::bitflags;

bitflags! {
    #[derive(Copy, Clone)]
    struct FileMode: u16 {
        const EXECUTABLE = 1 << 0;
        const READABLE   = 1 << 1;
        const WRITABLE   = 1 << 2;
        const DIRECTORY  = 1 << 3;
    }
}

const BLOCK_SIZE: usize = 4096;

#[repr(C, align(2))]
struct FileBlockMetadata {
    mode: FileMode,
    size_hint: i16,
}

impl FileBlockMetadata {
    const METADATA_SIZE: usize = size_of::<Self>();

    fn get_mode(&self) -> &FileMode {
        &self.mode
    }

    fn set_mode(&mut self, mode: FileMode) {
        self.mode = mode;
    }

    fn get_size(&self) -> u16 {
        if self.size_hint > 0 {
            FileBlock::DATA_SIZE as u16
        } else {
            (FileBlock::DATA_SIZE as i16 + self.size_hint) as u16
        }
    }

    fn set_size(&mut self, size: u16) {
        assert!(size <= FileBlock::DATA_SIZE as u16);
        self.size_hint = (size as i16) - (FileBlock::DATA_SIZE as i16);
    }

    fn get_next_block(&self) -> Option<NonZeroU16> {
        if self.size_hint > 0 {
            Some(unsafe { NonZeroU16::new_unchecked(self.size_hint as u16) })
        } else {
            None
        }
    }

    fn set_next_block(&mut self, next: Option<NonZeroU16>) {
        self.size_hint = match next {
            Some(next) => next.get() as i16,
            None => 0,
        };
    }
}

#[derive(Copy, Clone)]
#[repr(C, align(2))]
struct FileBlock([u8; BLOCK_SIZE]);

impl FileBlock {
    const DATA_SIZE: usize = BLOCK_SIZE - FileBlockMetadata::METADATA_SIZE;

    fn metadata(&self) -> &FileBlockMetadata {
        unsafe {
            let ptr = self.0.as_ptr();
            &*(ptr.cast())
        }
    }

    fn metadata_mut(&mut self) -> &mut FileBlockMetadata {
        unsafe {
            let ptr = self.0.as_mut_ptr();
            &mut *(ptr.cast())
        }
    }

    unsafe fn raw_data(&self) -> &[u8; Self::DATA_SIZE] {
        unsafe {
            let ptr = self.0.as_ptr().add(FileBlockMetadata::METADATA_SIZE);
            &*(ptr.cast())
        }
    }

    unsafe fn raw_data_mut(&mut self) -> &mut [u8; Self::DATA_SIZE] {
        unsafe {
            let ptr = self.0.as_mut_ptr().add(FileBlockMetadata::METADATA_SIZE);
            &mut *(ptr.cast())
        }
    }
}

#[derive(Copy, Clone)]
struct PathEntry {
    dir_block_id: u16,
    entry_id: u16,
}

impl PathEntry {
    fn new(dir_block_id: u16, entry_id: u16) -> Self {
        Self { dir_block_id, entry_id }
    }
}

struct FileSystemCore {
    blocks: [FileBlock; Self::BLOCK_COUNT],
}

impl FileSystemCore {
    const BLOCK_COUNT: usize = 4096;
    const ROOT_DIR: u16 = 0;
    const FREE_ENTRY_NAME: &[u8; 30] = &[0; 30];

    fn new() -> Self {
        let mut blocks = [FileBlock([0; BLOCK_SIZE]); Self::BLOCK_COUNT];
        blocks[Self::ROOT_DIR as usize].metadata_mut().set_mode(FileMode::DIRECTORY | FileMode::READABLE | FileMode::WRITABLE);
        blocks[Self::ROOT_DIR as usize].metadata_mut().set_size(0);
        Self { blocks }
    }

    fn root_dir(&self) -> &FileBlock {
        &self.blocks[Self::ROOT_DIR as usize]
    }

    fn allocate(&mut self, count: NonZeroUsize) -> Option<NonZeroU16> {
        let free = self.dir_find_path_entry(Self::ROOT_DIR, Self::FREE_ENTRY_NAME)?;
        let allocated_id = self.get_path_entry(&free).unwrap().1;
        let mut current_id = allocated_id;
        for _ in 0..count.get() {
            let current_block = &self.blocks[current_id.get() as usize];
            if let Some(next) = current_block.metadata().get_next_block() {
                current_id = next;
            } else {
                return None;
            }
        }
        self.get_path_entry_mut(&free).unwrap().1 = current_id;
        Some(allocated_id)
    }

    fn deallocate(&mut self, start: NonZeroU16, count: NonZeroUsize) {
        let free = self.dir_find_path_entry(Self::ROOT_DIR, Self::FREE_ENTRY_NAME).unwrap();
        let free_block_id = self.get_path_entry(&free).unwrap().1;
        self.get_path_entry_mut(&free).unwrap().1 = start;
        let mut current_block = &mut self.blocks[start.get() as usize];
        for _ in 0..count.get() - 1 {
            if let Some(next) = current_block.metadata().get_next_block() {
                current_block = &mut self.blocks[next.get() as usize];
            } else {
                break;
            }
        }
        current_block.metadata_mut().set_next_block(Some(free_block_id));
    }

    fn dir_allocate_path_entry(&mut self, entry: &PathEntry) -> bool {
        let metadata = self.blocks[entry.dir_block_id as usize].metadata();
        let mut end_index = (metadata.get_size() / 32) as usize;
        if metadata.get_size() == FileBlock::DATA_SIZE as u16 {
            let last_entry_item = *self.get_path_entry(
                &PathEntry::new(entry.dir_block_id, (FileBlock::DATA_SIZE / 32 - 1) as u16)
            ).unwrap();
            if let Some(next_block) = metadata.get_next_block() {
                let next_entry = PathEntry::new(next_block.get(), 0);
                if !self.dir_allocate_path_entry(&next_entry) {
                    return false;
                }
                *self.get_path_entry_mut(&next_entry).unwrap() = last_entry_item;
                end_index -= 1;
            } else {
                let new_block_metadata = FileBlockMetadata {
                    mode: metadata.mode,
                    size_hint: 32,
                };
                let new_block_id = match self.allocate(NonZeroUsize::MIN) {
                    Some(id) => id,
                    None => return false,
                };
                self.blocks[entry.dir_block_id as usize].metadata_mut().set_next_block(Some(new_block_id));
                *self.blocks[new_block_id.get() as usize].metadata_mut() = new_block_metadata;
                let new_entry = PathEntry::new(new_block_id.get(), 0);
                *self.get_path_entry_mut(&new_entry).unwrap() = last_entry_item;
            }
        }
        let entries: &mut [([u8; 30], NonZeroU16); FileBlock::DATA_SIZE / 32] = unsafe {
            &mut *self.blocks[entry.dir_block_id as usize].raw_data_mut().as_mut_ptr().cast()
        };
        entries.copy_within(entry.entry_id as usize..end_index, entry.entry_id as usize + 1);
        true
    }

    fn dir_deallocate_path_entry(&mut self, entry: &PathEntry) -> bool {
        let metadata = self.blocks[entry.dir_block_id as usize].metadata();
        let size = metadata.get_size();
        if size == 32 {
            assert_eq!(entry.entry_id, 0);
            self.deallocate(NonZeroU16::new(entry.dir_block_id).unwrap(), NonZeroUsize::MIN);
            return true;
        }
        let mut next_entry_item = None;
        if size == FileBlock::DATA_SIZE as u16 {
            if let Some(next_block) = metadata.get_next_block() {
                let next_entry = PathEntry::new(next_block.get(), 0);
                next_entry_item = self.get_path_entry(&next_entry).cloned();
                if !self.dir_deallocate_path_entry(&next_entry) {
                    self.blocks[entry.dir_block_id as usize].metadata_mut().set_next_block(None);
                }
            } else {
                self.blocks[entry.dir_block_id as usize].metadata_mut().set_size(FileBlock::DATA_SIZE as u16 - 32);
            }
        } else {
            self.blocks[entry.dir_block_id as usize].metadata_mut().set_size(size - 32);
        }
        let end_index = (size / 32) as usize;
        let entries: &mut [([u8; 30], NonZeroU16); FileBlock::DATA_SIZE / 32] = unsafe {
            &mut *self.blocks[entry.dir_block_id as usize].raw_data_mut().as_mut_ptr().cast()
        };
        entries.copy_within(entry.entry_id as usize + 1..end_index, entry.entry_id as usize);
        if let Some(next_entry_item) = next_entry_item {
            *self.get_path_entry_mut(entry).unwrap() = next_entry_item;
        }
        false
    }

    fn dir_try_create_path_entry(&mut self, mut dir_block_id: u16, name: &[u8; 30], entry_id: NonZeroU16) -> Result<PathEntry, Option<PathEntry>> {
        let insert_index = loop {
            let current_block = &mut self.blocks[dir_block_id as usize];
            let current_items = (current_block.metadata().get_size() / 32) as usize;
            let entries: &[([u8; 30], NonZeroU16); FileBlock::DATA_SIZE / 32] = unsafe {
                &*current_block.raw_data().as_ptr().cast()
            };
            let entries = &entries[..current_items];
            let maybe_entry = entries.binary_search_by_key(name, |&(name, _)| name);
            match maybe_entry {
                Ok(index) => return Err(Some(PathEntry::new(dir_block_id, index as u16))),
                Err(insert_index) => {
                    if insert_index < current_items {
                        break insert_index as u16;
                    }
                }
            }
            if let Some(next_block) = current_block.metadata().get_next_block() {
                dir_block_id = next_block.get();
            } else {
                let Some(new_block_id) = self.allocate(NonZeroUsize::MIN) else {
                    return Err(None);
                };
                let current_block = &mut self.blocks[dir_block_id as usize];
                current_block.metadata_mut().set_next_block(Some(new_block_id));
                dir_block_id = new_block_id.get();
                *self.blocks[dir_block_id as usize].metadata_mut() = FileBlockMetadata {
                    mode: *current_block.metadata().get_mode(),
                    size_hint: 32,
                };
                break 0;
            }
        };
        let result = PathEntry::new(dir_block_id, insert_index);
        if insert_index != 0 {
            self.dir_allocate_path_entry(&result);
        }
        Ok(result)
    }

    fn dir_find_path_entry(&self, mut dir_block_id: u16, name: &[u8; 30]) -> Option<PathEntry> {
        loop {
            let current_block = &self.blocks[dir_block_id as usize];
            let current_items = (current_block.metadata().get_size() / 32) as usize;
            let entries: &[([u8; 30], NonZeroU16); FileBlock::DATA_SIZE / 32] = unsafe {
                &*current_block.raw_data().as_ptr().cast()
            };
            let entries = &entries[..current_items];
            let maybe_entry = entries.binary_search_by_key(name, |&(name, _)| name);
            if let Ok(index) = maybe_entry {
                break Some(PathEntry::new(dir_block_id, index as u16));
            }
            if let Some(next_block) = current_block.metadata().get_next_block() {
                dir_block_id = next_block.get();
            } else {
                break None;
            }
        }
    }

    fn dir_get_entries(&self, dir_block_id: u16) -> Option<Vec<([u8; 30], NonZeroU16)>> {
        let mut entries = Vec::new();
        let mut current_block_id = dir_block_id;
        loop {
            if current_block_id as usize >= Self::BLOCK_COUNT {
                return None;
            }
            let current_block = &self.blocks[current_block_id as usize];
            let current_items = (current_block.metadata().get_size() / 32) as usize;
            let block_entries: &[([u8; 30], NonZeroU16); FileBlock::DATA_SIZE / 32] = unsafe {
                &*current_block.raw_data().as_ptr().cast()
            };
            entries.extend_from_slice(&block_entries[..current_items]);
            if let Some(next_block) = current_block.metadata().get_next_block() {
                current_block_id = next_block.get();
            } else {
                break;
            }
        }
        Some(entries)
    }

    fn get_path_entry(&self, entry: &PathEntry) -> Option<&([u8; 30], NonZeroU16)> {
        if entry.dir_block_id as usize >= Self::BLOCK_COUNT {
            return None;
        }
        let block = &self.blocks[entry.dir_block_id as usize];
        let current_items = (block.metadata().get_size() / 32) as usize;
        if entry.entry_id as usize >= current_items {
            return None;
        }
        let entries: &[([u8; 30], NonZeroU16); FileBlock::DATA_SIZE / 32] = unsafe {
            &*block.raw_data().as_ptr().cast()
        };
        Some(&entries[entry.entry_id as usize])
    }

    fn get_path_entry_mut(&mut self, entry: &PathEntry) -> Option<&mut ([u8; 30], NonZeroU16)> {
        if entry.dir_block_id as usize >= Self::BLOCK_COUNT {
            return None;
        }
        let block = &mut self.blocks[entry.dir_block_id as usize];
        let current_items = (block.metadata().get_size() / 32) as usize;
        if entry.entry_id as usize >= current_items {
            return None;
        }
        let entries: &mut [([u8; 30], NonZeroU16); FileBlock::DATA_SIZE / 32] = unsafe {
            &mut *block.raw_data_mut().as_mut_ptr().cast()
        };
        Some(&mut entries[entry.entry_id as usize])
    }
}

struct FileSystem {
    core: FileSystemCore,
}

impl FileSystem {
    fn new() -> Self {
        Self { core: FileSystemCore::new() }
    }

    fn ls(&self, path: &str) -> Result<Vec<String>, String> {
        todo!()
    }

    fn mkdir(&mut self, path: &str) -> Result<(), String> {
        todo!()
    }

    fn rmdir(&mut self, path: &str) -> Result<(), String> {
        todo!()
    }

    fn touch(&mut self, path: &str, size: usize) -> Result<(), String> {
        todo!()
    }

    fn rm(&mut self, path: &str) -> Result<(), String> {
        todo!()
    }
}

fn main() {
    let mut fs = FileSystem::new();
    fs.mkdir("/test").unwrap();
    fs.touch("/test/file.txt", 2000).unwrap();
    for e in fs.ls("/test").unwrap() {
        println!("{}", e);
    }
    fs.rm("/test/file.txt").unwrap();
    for e in fs.ls("/test").unwrap() {
        println!("{}", e);
    }
    fs.rmdir("/test").unwrap();
}
