use std::collections::VecDeque;

enum ProcessState {
    Waiting,
    Running { since: u32 },
    Blocking { since: u32, till: u32 },
}

impl ProcessState {
    fn running_since(&self) -> u32 {
        match self {
            ProcessState::Running { since } => *since,
            _ => unreachable!(),
        }
    }

    fn blocking_till(&self) -> u32 {
        match self {
            ProcessState::Blocking { till, .. } => *till,
            _ => unreachable!(),
        }
    }
}

struct ProcessIo {
    start: u32,
    duration: u32,
}

struct ProcessConfig {
    identity: String,
    arriving_time: u32,
    service_time: u32,
    io: VecDeque<ProcessIo>,
}

struct Config {
    processes: Vec<ProcessConfig>,
    slice_time: u32,
}

struct ProcessControlBlock {
    config: ProcessConfig,
    state: ProcessState,
    served_time: u32,
    scheduler_count: u32,
}

impl ProcessControlBlock {
    fn new(config: ProcessConfig) -> ProcessControlBlock {
        ProcessControlBlock {
            config,
            state: ProcessState::Waiting,
            served_time: 0,
            scheduler_count: 0,
        }
    }

    fn will_block(&self) -> bool {
        if let Some(io) = self.config.io.front() {
            self.served_time >= io.start
        } else {
            false
        }
    }

    fn print_state(&self, slice_time: u32) {
        let identity = &self.config.identity;
        let arriving_time = self.config.arriving_time;
        let service_time = self.config.service_time.div_ceil(slice_time);
        let served_time = self.served_time.div_ceil(slice_time);
        let state = match self.state {
            ProcessState::Waiting => "就绪".to_string(),
            ProcessState::Running { since } => {
                format!("自{}刻开始运行", since)
            }
            ProcessState::Blocking { since, .. } => {
                format!("自{}刻开始阻塞", since)
            }
        };
        println!(
            "进程名: {}, 到达时间: {}, 需要运行时间片: {}, 已用CPU时间片: {}, 已调度次数: {}, 
进程状态: {}",
            identity, arriving_time, service_time, served_time, self.scheduler_count, state
        );
    }
}

struct Scheduler {
    slice_time: u32,
    current_time: u32,
    running_process: Option<ProcessControlBlock>,
    ready_queue: VecDeque<ProcessControlBlock>,
    blocking_queue: Vec<ProcessControlBlock>,
    arriving_queue: VecDeque<ProcessControlBlock>,
}

impl Scheduler {
    fn new(mut config: Config) -> Scheduler {
        assert!(config.slice_time > 0, "时间片长度必须大于 0");
        let mut arriving_queue = VecDeque::new();
        config.processes.sort_by_key(|p| p.arriving_time);
        for process_config in config.processes {
            let pcb = ProcessControlBlock::new(process_config);
            arriving_queue.push_back(pcb);
        }
        Scheduler {
            slice_time: config.slice_time,
            current_time: 0,
            running_process: None,
            ready_queue: VecDeque::new(),
            blocking_queue: Vec::new(),
            arriving_queue,
        }
    }

    fn is_empty(&self) -> bool {
        self.arriving_queue.is_empty()
            && self.ready_queue.is_empty()
            && self.blocking_queue.is_empty()
            && self.running_process.is_none()
    }

    fn print_state(&self) {
        println!("==============================");
        println!("当前时间: {}", self.current_time);
        println!("正在运行的进程:");
        if let Some(pcb) = &self.running_process {
            pcb.print_state(self.slice_time);
        } else {
            println!("无正在运行的进程");
        }
        println!("就绪队列:");
        for pcb in &self.ready_queue {
            pcb.print_state(self.slice_time);
        }
        println!("阻塞队列:");
        for pcb in &self.blocking_queue {
            pcb.print_state(self.slice_time);
        }
    }

    fn update_ready_queue(&mut self) {
        while let Some(pcb) = self.arriving_queue.front() {
            if pcb.config.arriving_time > self.current_time {
                break;
            }
            self.ready_queue
                .push_back(self.arriving_queue.pop_front().unwrap());
        }
        let io_resolved = self
            .blocking_queue
            .extract_if(.., |pcb| pcb.state.blocking_till() <= self.current_time);
        for mut pcb in io_resolved {
            pcb.state = ProcessState::Waiting;
            self.ready_queue.push_back(pcb);
        }
    }

    fn block_if_due(&mut self, mut pcb: ProcessControlBlock) -> Option<ProcessControlBlock> {
        while pcb.will_block() {
            let io = pcb.config.io.pop_front().unwrap();
            if io.duration == 0 {
                continue;
            }
            pcb.state = ProcessState::Blocking {
                since: self.current_time,
                till: self.current_time + io.duration,
            };
            self.blocking_queue.push(pcb);
            return None;
        }
        Some(pcb)
    }

    fn dispatch(&mut self) {
        while self.running_process.is_none() {
            let Some(pcb) = self.ready_queue.pop_front() else {
                break;
            };
            if pcb.served_time >= pcb.config.service_time {
                continue;
            }
            let Some(mut pcb) = self.block_if_due(pcb) else {
                continue;
            };
            pcb.state = ProcessState::Running {
                since: self.current_time,
            };
            pcb.scheduler_count += 1;
            self.running_process = Some(pcb);
        }
    }

    fn step(&mut self) -> bool {
        self.update_ready_queue();
        self.dispatch();
        if self.is_empty() {
            return false;
        }
        self.current_time += 1;

        if let Some(mut pcb) = self.running_process.take() {
            pcb.served_time += 1;
            if pcb.served_time < pcb.config.service_time {
                self.running_process = self.block_if_due(pcb);
            }
        }
        let mut expired_process = None;
        if self
            .running_process
            .as_ref()
            .is_some_and(|pcb| self.current_time - pcb.state.running_since() >= self.slice_time)
        {
            let mut pcb = self.running_process.take().unwrap();
            pcb.state = ProcessState::Waiting;
            expired_process = Some(pcb);
        }

        self.update_ready_queue();
        if let Some(pcb) = expired_process {
            self.ready_queue.push_back(pcb);
        }
        self.dispatch();
        true
    }

    fn schedule(&mut self) {
        self.update_ready_queue();
        self.dispatch();
        self.print_state();
        while self.step() {
            self.print_state();
        }
    }
}

fn main() {
    let config = Config {
        processes: vec![
            ProcessConfig {
                identity: "A".to_string(),
                arriving_time: 0,
                service_time: 5,
                io: VecDeque::from(vec![ProcessIo {
                    start: 2,
                    duration: 3,
                }]),
            },
            ProcessConfig {
                identity: "B".to_string(),
                arriving_time: 1,
                service_time: 3,
                io: VecDeque::new(),
            },
            ProcessConfig {
                identity: "C".to_string(),
                arriving_time: 2,
                service_time: 4,
                io: VecDeque::from(vec![
                    ProcessIo {
                        start: 1,
                        duration: 2,
                    },
                    ProcessIo {
                        start: 3,
                        duration: 1,
                    },
                ]),
            },
            ProcessConfig {
                identity: "D".to_string(),
                arriving_time: 4,
                service_time: 6,
                io: VecDeque::from(vec![
                    ProcessIo {
                        start: 0,
                        duration: 2,
                    },
                    ProcessIo {
                        start: 3,
                        duration: 1,
                    },
                ]),
            },
            ProcessConfig {
                identity: "E".to_string(),
                arriving_time: 6,
                service_time: 2,
                io: VecDeque::new(),
            },
        ],
        slice_time: 2,
    };

    let mut scheduler = Scheduler::new(config);
    scheduler.schedule();
}
