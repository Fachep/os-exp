use std::collections::VecDeque;
use std::io::{stdin, BufReader, BufRead};
use bitflags::bitflags;
use std::num::{NonZeroU16, NonZeroUsize};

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

#[repr(C)]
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

// Every bit pattern is valid, including a zero block ID for the empty free list.
#[derive(Copy, Clone)]
#[repr(C)]
struct DirEntry {
    name: [u8; 30],
    block_id: u16,
}

impl FileBlock {
    const ENTRY_COUNT: usize = Self::DATA_SIZE / size_of::<DirEntry>();

    fn entry_count(&self) -> usize {
        self.metadata().get_size() as usize / size_of::<DirEntry>()
    }

    fn entries(&self) -> &[DirEntry; Self::ENTRY_COUNT] {
        // The data starts at a two-byte aligned offset and fits ENTRY_COUNT whole records.
        unsafe { &*self.raw_data().as_ptr().cast() }
    }

    fn entries_mut(&mut self) -> &mut [DirEntry; Self::ENTRY_COUNT] {
        unsafe { &mut *self.raw_data_mut().as_mut_ptr().cast() }
    }

    fn set_entry_count(&mut self, count: usize) {
        self.metadata_mut()
            .set_size((count * size_of::<DirEntry>()) as u16);
    }
}

#[derive(Copy, Clone)]
struct PathEntry {
    dir_block_id: u16,
    entry_id: u16,
}

impl PathEntry {
    fn new(dir_block_id: u16, entry_id: u16) -> Self {
        Self {
            dir_block_id,
            entry_id,
        }
    }
}

struct FileSystemCore {
    blocks: Box<[FileBlock]>,
}

impl FileSystemCore {
    const BLOCK_COUNT: usize = 4096;
    const ROOT_DIR: u16 = 0;
    const FREE_ENTRY_NAME: [u8; 30] = [0; 30];

    fn new() -> Self {
        let mut blocks = vec![FileBlock([0; BLOCK_SIZE]); Self::BLOCK_COUNT].into_boxed_slice();
        for id in 1..Self::BLOCK_COUNT - 1 {
            blocks[id]
                .metadata_mut()
                .set_next_block(NonZeroU16::new((id + 1) as u16));
        }
        let root = &mut blocks[Self::ROOT_DIR as usize];
        root.metadata_mut()
            .set_mode(FileMode::DIRECTORY | FileMode::READABLE | FileMode::WRITABLE);
        root.set_entry_count(1);
        root.entries_mut()[0] = DirEntry {
            name: Self::FREE_ENTRY_NAME,
            block_id: 1,
        };
        Self { blocks }
    }

    // The reserved empty name sorts first in the root directory.
    fn allocate(&mut self, count: NonZeroUsize) -> Option<NonZeroU16> {
        let start = NonZeroU16::new(self.blocks[Self::ROOT_DIR as usize].entries()[0].block_id)?;
        let mut last = start;
        for _ in 1..count.get() {
            last = self.blocks[last.get() as usize]
                .metadata()
                .get_next_block()?;
        }
        let tail = self.blocks[last.get() as usize].metadata_mut();
        let next = tail.get_next_block();
        tail.set_next_block(None);
        self.blocks[Self::ROOT_DIR as usize].entries_mut()[0].block_id =
            next.map_or(0, NonZeroU16::get);
        Some(start)
    }

    fn deallocate(&mut self, start: NonZeroU16) {
        let mut last = start;
        while let Some(next) = self.blocks[last.get() as usize].metadata().get_next_block() {
            last = next;
        }
        let head = &mut self.blocks[Self::ROOT_DIR as usize].entries_mut()[0].block_id;
        let old_head = NonZeroU16::new(*head);
        *head = start.get();
        self.blocks[last.get() as usize]
            .metadata_mut()
            .set_next_block(old_head);
    }

    // Return the matching slot, or the position where the name would be inserted.
    fn dir_find_path_entry(&self, mut dir: u16, name: &[u8; 30]) -> Result<PathEntry, PathEntry> {
        loop {
            let block = &self.blocks[dir as usize];
            let entries = &block.entries()[..block.entry_count()];
            match entries.binary_search_by_key(name, |entry| entry.name) {
                Ok(index) => return Ok(PathEntry::new(dir, index as u16)),
                Err(index) => {
                    if index == entries.len()
                        && let Some(next) = block.metadata().get_next_block()
                    {
                        dir = next.get();
                        continue;
                    }
                    return Err(PathEntry::new(dir, index as u16));
                }
            }
        }
    }

    fn dir_insert(&mut self, slot: PathEntry, entry: DirEntry) -> Result<(), String> {
        let dir = slot.dir_block_id as usize;
        let index = slot.entry_id as usize;
        let block = &self.blocks[dir];
        let count = block.entry_count();
        let mut shift_end = count;
        if count == FileBlock::ENTRY_COUNT {
            let next = if let Some(next) = block.metadata().get_next_block() {
                next
            } else {
                let mode = *block.metadata().get_mode();
                let next = self
                    .allocate(NonZeroUsize::MIN)
                    .ok_or("no free directory block")?;
                let tail = &mut self.blocks[next.get() as usize];
                tail.metadata_mut().set_mode(mode);
                tail.set_entry_count(0);
                self.blocks[dir].metadata_mut().set_next_block(Some(next));
                next
            };
            let front = PathEntry::new(next.get(), 0);
            if index == count {
                return self.dir_insert(front, entry);
            }
            shift_end -= 1;
            let displaced = self.blocks[dir].entries()[shift_end];
            self.dir_insert(front, displaced)?;
        } else {
            self.blocks[dir].set_entry_count(count + 1);
        }
        let entries = self.blocks[dir].entries_mut();
        entries.copy_within(index..shift_end, index + 1);
        entries[index] = entry;
        Ok(())
    }

    fn dir_deallocate_path_entry(&mut self, first: u16, slot: PathEntry) {
        let mut dir = slot.dir_block_id as usize;
        let mut index = slot.entry_id as usize;
        loop {
            let block = &mut self.blocks[dir];
            let count = block.entry_count();
            block.entries_mut().copy_within(index + 1..count, index);
            let Some(next) = block.metadata().get_next_block() else {
                block.set_entry_count(count - 1);
                if count == 1 && dir != first as usize {
                    let mut previous = first;
                    loop {
                        let block = &mut self.blocks[previous as usize];
                        let next = block.metadata().get_next_block().unwrap();
                        if next.get() as usize == dir {
                            block.set_entry_count(FileBlock::ENTRY_COUNT);
                            self.deallocate(next);
                            break;
                        }
                        previous = next.get();
                    }
                }
                return;
            };
            let tail = &self.blocks[next.get() as usize];
            self.blocks[dir].entries_mut()[count - 1] = tail.entries()[0];
            dir = next.get() as usize;
            index = 0;
        }
    }

    fn get_path_entry(&self, slot: PathEntry) -> DirEntry {
        self.blocks[slot.dir_block_id as usize].entries()[slot.entry_id as usize]
    }

    fn dir_get_entries(&self, mut dir: u16) -> Vec<String> {
        let mut names = Vec::new();
        loop {
            let block = &self.blocks[dir as usize];
            for entry in &block.entries()[..block.entry_count()] {
                if entry.name != Self::FREE_ENTRY_NAME {
                    let len = entry
                        .name
                        .iter()
                        .position(|&b| b == 0)
                        .unwrap_or(entry.name.len());
                    names.push(str::from_utf8(&entry.name[..len]).unwrap().to_owned());
                }
            }
            match block.metadata().get_next_block() {
                Some(next) => dir = next.get(),
                None => return names,
            }
        }
    }
}

struct FileSystem {
    core: FileSystemCore,
}

impl FileSystem {
    fn new() -> Self {
        Self {
            core: FileSystemCore::new(),
        }
    }

    fn components(path: &str) -> Result<Vec<[u8; 30]>, String> {
        if !path.starts_with('/') {
            return Err("expected an absolute path".into());
        }
        path.split('/')
            .filter(|part| !part.is_empty())
            .map(|part| {
                if part.len() > 30 || part.contains('\0') || matches!(part, "." | "..") {
                    return Err(format!("invalid path component: {part:?}"));
                }
                let mut name = [0; 30];
                name[..part.len()].copy_from_slice(part.as_bytes());
                Ok(name)
            })
            .collect()
    }

    fn resolve_dir(&self, parts: &[[u8; 30]]) -> Result<u16, String> {
        let mut dir = FileSystemCore::ROOT_DIR;
        for part in parts {
            let slot = self
                .core
                .dir_find_path_entry(dir, part)
                .map_err(|_| "directory not found")?;
            dir = self.core.get_path_entry(slot).block_id;
            if !self.core.blocks[dir as usize]
                .metadata()
                .get_mode()
                .contains(FileMode::DIRECTORY)
            {
                return Err("expected a directory".into());
            }
        }
        Ok(dir)
    }

    fn parent_and_name(&self, path: &str) -> Result<(u16, [u8; 30]), String> {
        let parts = Self::components(path)?;
        let (name, parent) = parts
            .split_last()
            .ok_or("cannot modify the root directory")?;
        Ok((self.resolve_dir(parent)?, *name))
    }

    fn ls(&self, path: &str) -> Result<Vec<String>, String> {
        let dir = self.resolve_dir(&Self::components(path)?)?;
        Ok(self.core.dir_get_entries(dir))
    }

    fn mkdir(&mut self, path: &str) -> Result<(), String> {
        self.create(path, 0, FileMode::DIRECTORY)
    }

    fn touch(&mut self, path: &str, size: usize) -> Result<(), String> {
        self.create(path, size, FileMode::empty())
    }

    fn create(&mut self, path: &str, size: usize, kind: FileMode) -> Result<(), String> {
        if path.ends_with('/') && !kind.contains(FileMode::DIRECTORY) {
            return Err("expected a file name".into());
        }
        let (parent, name) = self.parent_and_name(path)?;
        let slot = self
            .core
            .dir_find_path_entry(parent, &name)
            .err()
            .ok_or("entry already exists")?;
        let count = size.div_ceil(FileBlock::DATA_SIZE).max(1);
        let start = self
            .core
            .allocate(NonZeroUsize::new(count).unwrap())
            .ok_or("no free blocks")?;
        let mut id = start;
        let mut remaining = size;
        loop {
            let block = &mut self.core.blocks[id.get() as usize];
            block
                .metadata_mut()
                .set_mode(kind | FileMode::READABLE | FileMode::WRITABLE);
            unsafe { block.raw_data_mut().fill(0) };
            match block.metadata().get_next_block() {
                Some(next) => {
                    remaining -= FileBlock::DATA_SIZE;
                    id = next;
                }
                None => {
                    block.metadata_mut().set_size(remaining as u16);
                    break;
                }
            }
        }
        let result = self.core.dir_insert(
            slot,
            DirEntry {
                name,
                block_id: start.get(),
            },
        );
        if result.is_err() {
            self.core.deallocate(start);
        }
        result
    }

    fn rmdir(&mut self, path: &str) -> Result<(), String> {
        self.remove(path, true)
    }

    fn rm(&mut self, path: &str) -> Result<(), String> {
        self.remove(path, false)
    }

    fn remove(&mut self, path: &str, directory: bool) -> Result<(), String> {
        let (parent, name) = self.parent_and_name(path)?;
        let slot = self
            .core
            .dir_find_path_entry(parent, &name)
            .map_err(|_| "entry not found")?;
        let id = NonZeroU16::new(self.core.get_path_entry(slot).block_id).unwrap();
        let block = &self.core.blocks[id.get() as usize];
        if directory != block.metadata().get_mode().contains(FileMode::DIRECTORY)
            || (!directory && path.ends_with('/'))
        {
            return Err("unexpected entry type".into());
        }
        if directory && block.entry_count() != 0 {
            return Err("directory is not empty".into());
        }
        self.core.dir_deallocate_path_entry(parent, slot);
        self.core.deallocate(id);
        Ok(())
    }

    fn file_size(&self, path: &str) -> Result<usize, String> {
        let (parent, name) = self.parent_and_name(path)?;
        let slot = self
            .core
            .dir_find_path_entry(parent, &name)
            .map_err(|_| "entry not found")?;
        let id = NonZeroU16::new(self.core.get_path_entry(slot).block_id).unwrap();
        let block = &self.core.blocks[id.get() as usize];
        if block.metadata().get_mode().contains(FileMode::DIRECTORY) {
            return Err("expected a file".into());
        }
        let mut size = 0;
        let mut current_id = Some(id);
        while let Some(id) = current_id {
            let block = &self.core.blocks[id.get() as usize];
            size += block.metadata().get_size() as usize;
            current_id = block.metadata().get_next_block();
        }
        Ok(size)
    }

    fn file_mode(&self, path: &str) -> Result<FileMode, String> {
        let (parent, name) = self.parent_and_name(path)?;
        let slot = self
            .core
            .dir_find_path_entry(parent, &name)
            .map_err(|_| "entry not found")?;
        let id = NonZeroU16::new(self.core.get_path_entry(slot).block_id).unwrap();
        let block = &self.core.blocks[id.get() as usize];
        Ok(*block.metadata().get_mode())
    }
}

fn resolve_path(pwd: &str, path: Option<&str>) -> String {
    match path {
        Some(p) => {
            if p.starts_with('/') {
                p.to_string()
            } else {
                format!("{}/{}", pwd, p)
            }
        }
        None => pwd.to_string(),
    }
}

fn main() {
    let mut fs = FileSystem::new();
    let mut pwd = String::from("/");
    for line in BufReader::new(stdin()).lines().map(|l| l.unwrap()) {
        let mut part = line.split_whitespace();
        let Some(cmd) = part.next() else {
            continue;
        };
        let args: VecDeque<&str> = part.collect();
        match cmd {
            "cd" => {
                let path = resolve_path(&pwd, args.get(0).map(|s| *s));
                match fs.resolve_dir(&FileSystem::components(&path).unwrap()) {
                    Ok(_) => pwd = path,
                    Err(err) => eprintln!("cd: {err}"),
                }
            }
            "ls" => {
                let path = resolve_path(&pwd, args.get(0).map(|s| *s));
                match fs.ls(&path) {
                    Ok(entries) => {
                        for entry in entries {
                            let entry_path = format!("{}/{}", path, entry);
                            let mut mode_display = String::new();
                            let mut size = 0;
                            if let Ok(mode) = fs.file_mode(&entry_path) {
                                if mode.contains(FileMode::DIRECTORY) {
                                    mode_display.push('d');
                                } else {
                                    mode_display.push('-');
                                    size = fs.file_size(&entry_path).unwrap_or(0);
                                }
                                if mode.contains(FileMode::READABLE) {
                                    mode_display.push('r');
                                } else {
                                    mode_display.push('-');
                                }
                                if mode.contains(FileMode::WRITABLE) {
                                    mode_display.push('w');
                                } else {
                                    mode_display.push('-');
                                }
                                if mode.contains(FileMode::EXECUTABLE) {
                                    mode_display.push('x');
                                } else {
                                    mode_display.push('-');
                                }
                            };
                            println!("{mode_display} {size:>5} {entry}");
                        }
                    }
                    Err(err) => eprintln!("ls: {err}"),
                }
            },
            "mkdir" => {
                let path = resolve_path(&pwd, args.get(0).map(|s| *s));
                if let Err(err) = fs.mkdir(&path) {
                    eprintln!("mkdir: {err}");
                }
            },
            "touch" => {
                let path = resolve_path(&pwd, args.get(0).map(|s| *s));
                let size = args.get(1).map_or(0, |s| s.parse().unwrap_or(0));
                if let Err(err) = fs.touch(&path, size) {
                    eprintln!("touch: {err}");
                }
            },
            "rm" => {
                let path = resolve_path(&pwd, args.get(0).map(|s| *s));
                if let Err(err) = fs.rm(&path) {
                    eprintln!("rm: {err}");
                }
            },
            "rmdir" => {
                let path = resolve_path(&pwd, args.get(0).map(|s| *s));
                if let Err(err) = fs.rmdir(&path) {
                    eprintln!("rmdir: {err}");
                }
            },
            "pwd" => {
                println!("{pwd}");
            },
            _ => eprintln!("unknown command: {cmd}"),
        }
    }
}
