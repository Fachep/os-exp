enum MemoryState {
    Free,
    Allocated(u32),
}

struct MemoryBlock {
    start: usize,
    size: usize,
    state: MemoryState,
}

enum MemoryOperation {
    Request { job_id: u32, size: usize },
    Release { job_id: u32 },
}

impl MemoryOperation {
    fn request(job_id: u32, size: usize) -> MemoryOperation {
        MemoryOperation::Request { job_id, size }
    }

    fn release(job_id: u32) -> MemoryOperation {
        MemoryOperation::Release { job_id }
    }
}

struct MemoryManager {
    memory: Vec<MemoryBlock>,
}

impl MemoryManager {
    fn new(total_size: usize) -> MemoryManager {
        let mut memory = Vec::new();
        memory.push(MemoryBlock {
            start: 0,
            size: total_size,
            state: MemoryState::Free,
        });
        MemoryManager { memory }
    }

    fn request(&mut self, job_id: u32, size: usize) -> bool {
        let choice = self
            .memory
            .iter()
            .position(|block| matches!(block.state, MemoryState::Free) && block.size >= size);
        if let Some(index) = choice {
            let mut block = self.memory.remove(index);
            if block.size > size {
                let new_block = MemoryBlock {
                    start: block.start + size,
                    size: block.size - size,
                    state: MemoryState::Free,
                };
                self.memory.insert(index, new_block);
            }
            block.size = size;
            block.state = MemoryState::Allocated(job_id);
            self.memory.insert(index, block);
            return true;
        }
        false
    }

    fn release(&mut self, job_id: u32) -> Option<usize> {
        let mut i = self
            .memory
            .iter()
            .position(|block| matches!(block.state, MemoryState::Allocated(id) if id == job_id))?;
        self.memory[i].state = MemoryState::Free;
        let size = self.memory[i].size;
        if i > 0 {
            if matches!(self.memory[i - 1].state, MemoryState::Free) {
                i -= 1;
                let prev_block = self.memory.remove(i);
                self.memory[i].start = prev_block.start;
                self.memory[i].size += prev_block.size;
            }
        }
        if i + 1 < self.memory.len() {
            if matches!(self.memory[i + 1].state, MemoryState::Free) {
                let next_block = self.memory.remove(i + 1);
                self.memory[i].size += next_block.size;
            }
        }
        Some(size)
    }

    fn operate(&mut self, operation: MemoryOperation) {
        match operation {
            MemoryOperation::Request { job_id, size } => {
                if self.request(job_id, size) {
                    println!("作业{}请求内存{}KB成功", job_id, size);
                } else {
                    println!("作业{}请求内存{}KB失败", job_id, size);
                }
            }
            MemoryOperation::Release { job_id } => {
                if let Some(size) = self.release(job_id) {
                    println!("作业{}释放内存{}KB成功", job_id, size);
                } else {
                    println!("作业{}释放内存失败: 未找到分配的内存块", job_id);
                }
            }
        }
    }

    fn print_state(&self) {
        println!("===============================");
        println!("当前内存状态:");
        for block in &self.memory {
            match block.state {
                MemoryState::Free => {
                    println!("空闲块: 起始地址={}KB, 大小={}KB", block.start, block.size)
                }

                MemoryState::Allocated(id) => println!(
                    "作业{}已分配块: 起始地址={}KB, 大小={}KB
",
                    id, block.start, block.size
                ),
            }
        }
        println!("===============================");
    }
}

fn main() {
    let operations = vec![
        MemoryOperation::request(1, 130),
        MemoryOperation::request(2, 60),
        MemoryOperation::request(3, 100),
        MemoryOperation::release(2),
        MemoryOperation::request(4, 200),
        MemoryOperation::release(3),
        MemoryOperation::release(1),
        MemoryOperation::request(5, 140),
        MemoryOperation::request(6, 60),
        MemoryOperation::request(7, 50),
        MemoryOperation::release(6),
    ];
    let mut manager = MemoryManager::new(640);
    manager.print_state();
    for operation in operations {
        manager.operate(operation);
        manager.print_state();
    }
}
