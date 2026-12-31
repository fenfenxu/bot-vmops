use crate::model::{ProcessMetrics, ProcessThreads, ThreadMetrics};
use std::{collections::HashMap, time::Instant};

const MAX_THREADS_PER_PROCESS: usize = 256;
const MAX_CACHED_THREADS: usize = 4096;

#[derive(Default)]
pub(super) struct ThreadCollector {
    previous: HashMap<(u32, u32), Baseline>,
    sampled_at: Option<Instant>,
}

struct Baseline {
    owner_start: u64,
    thread_start: u64,
    cpu_ticks: u64,
}

struct SampleContext<'a> {
    root: &'a std::path::Path,
    boot: u64,
    ticks_per_second: u64,
    elapsed: Option<f64>,
}

struct ThreadBatch {
    remaining: usize,
    baselines: HashMap<(u32, u32), Baseline>,
}

impl ThreadCollector {
    pub fn sample(
        &mut self,
        processes: &[ProcessMetrics],
        now: Instant,
    ) -> HashMap<u32, ProcessThreads> {
        if cfg!(target_os = "linux") {
            let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
            if ticks > 0 {
                return self.sample_proc(
                    processes,
                    std::path::Path::new("/proc"),
                    sysinfo::System::boot_time(),
                    ticks as u64,
                    now,
                );
            }
        }
        HashMap::new()
    }

    fn sample_proc(
        &mut self,
        processes: &[ProcessMetrics],
        root: &std::path::Path,
        boot: u64,
        ticks_per_second: u64,
        now: Instant,
    ) -> HashMap<u32, ProcessThreads> {
        let context = SampleContext {
            root,
            boot,
            ticks_per_second,
            elapsed: self
                .sampled_at
                .map(|previous| now.duration_since(previous).as_secs_f64()),
        };
        let mut batch = ThreadBatch {
            remaining: MAX_CACHED_THREADS,
            baselines: HashMap::new(),
        };
        let result = processes
            .iter()
            .map(|process| {
                let snapshot = self
                    .read_process(process, &context, &mut batch)
                    .unwrap_or(ProcessThreads::Unavailable);
                (process.pid, snapshot)
            })
            .collect();
        self.previous = batch.baselines;
        self.sampled_at = Some(now);
        result
    }

    fn read_process(
        &self,
        process: &ProcessMetrics,
        context: &SampleContext<'_>,
        batch: &mut ThreadBatch,
    ) -> Option<ProcessThreads> {
        let directory = context.root.join(process.pid.to_string());
        let owner = read_stat(&directory.join("stat"))?;
        if process.start_time_unix_seconds == 0
            || context
                .boot
                .checked_add(owner.start / context.ticks_per_second)?
                != process.start_time_unix_seconds
        {
            return None;
        }
        let entries = std::fs::read_dir(directory.join("task")).ok()?;
        let limit = MAX_THREADS_PER_PROCESS.min(batch.remaining);
        let mut tids = Vec::new();
        let mut incomplete = limit == 0;
        if limit > 0 {
            tids.push(process.pid);
        }
        for entry in entries.take(MAX_THREADS_PER_PROCESS + 1) {
            let Ok(entry) = entry else {
                incomplete = true;
                continue;
            };
            let Some(tid) = entry
                .file_name()
                .to_str()
                .and_then(|value| value.parse::<u32>().ok())
            else {
                incomplete = true;
                continue;
            };
            if tid == process.pid {
                continue;
            }
            if tids.len() >= limit {
                incomplete = true;
                break;
            }
            tids.push(tid);
        }
        tids.sort_unstable();
        let mut threads = Vec::with_capacity(tids.len());
        for tid in tids {
            let Some(stat) = read_stat(&directory.join("task").join(tid.to_string()).join("stat"))
            else {
                incomplete = true;
                continue;
            };
            let cpu_percent = self
                .previous
                .get(&(process.pid, tid))
                .and_then(|previous| {
                    if previous.owner_start != owner.start || previous.thread_start != stat.start {
                        return None;
                    }
                    let elapsed = context
                        .elapsed
                        .filter(|seconds| seconds.is_finite() && *seconds > 0.0)?;
                    Some(
                        stat.cpu.checked_sub(previous.cpu_ticks)? as f64
                            / context.ticks_per_second as f64
                            / elapsed
                            * 100.0,
                    )
                })
                .filter(|value| value.is_finite())
                .map(|value| value as f32);
            batch.baselines.insert(
                (process.pid, tid),
                Baseline {
                    owner_start: owner.start,
                    thread_start: stat.start,
                    cpu_ticks: stat.cpu,
                },
            );
            threads.push(ThreadMetrics {
                tid,
                start_time_ticks: stat.start,
                name: stat.name,
                status: stat.status,
                cpu_percent,
            });
            batch.remaining -= 1;
        }
        if read_stat(&directory.join("stat"))?.start != owner.start {
            return None;
        }
        Some(ProcessThreads::Available {
            threads,
            cache_truncated: incomplete,
        })
    }
}

struct Stat {
    name: String,
    status: String,
    cpu: u64,
    start: u64,
}

fn read_stat(path: &std::path::Path) -> Option<Stat> {
    use std::io::Read;
    let mut content = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(4097)
        .read_to_string(&mut content)
        .ok()?;
    if content.len() > 4096 {
        return None;
    }
    parse_stat(&content)
}

fn parse_stat(content: &str) -> Option<Stat> {
    let open = content.find('(')?;
    let close = content.rfind(')')?;
    if close <= open {
        return None;
    }
    let fields: Vec<_> = content[close + 1..].split_whitespace().take(64).collect();
    let user = fields.get(11)?.parse::<u64>().ok()?;
    let system = fields.get(12)?.parse::<u64>().ok()?;
    Some(Stat {
        name: content[open + 1..close].into(),
        status: fields.first()?.to_string(),
        cpu: user.checked_add(system)?,
        start: fields.get(19)?.parse().ok()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::Path, time::Duration};

    fn process(pid: u32) -> ProcessMetrics {
        ProcessMetrics {
            pid,
            parent_pid: None,
            start_time_unix_seconds: 20,
            name: "fixture".into(),
            command_hint: None,
            exe_path: None,
            cwd: None,
            status: "S".into(),
            cpu_percent: None,
            rss_bytes: 1000,
            virtual_memory_bytes: 2000,
            user_id: None,
        }
    }

    fn write_stat(path: &Path, tid: u32, start: u64, cpu: u64) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut fields = vec!["0".to_string(); 20];
        fields[0] = "S".into();
        fields[11] = cpu.to_string();
        fields[19] = start.to_string();
        fs::write(
            path,
            format!("{tid} (worker ) with spaces) {}", fields.join(" ")),
        )
        .unwrap();
    }

    fn fixture(root: &Path, pid: u32) {
        write_stat(&root.join(format!("{pid}/stat")), pid, 1000, 100);
        write_stat(&root.join(format!("{pid}/task/{pid}/stat")), pid, 1000, 10);
        write_stat(
            &root.join(format!("{pid}/task/{}/stat", pid + 1)),
            pid + 1,
            1001,
            20,
        );
    }

    fn available(snapshot: &ProcessThreads) -> (&Vec<ThreadMetrics>, bool) {
        let ProcessThreads::Available {
            threads,
            cache_truncated,
        } = snapshot
        else {
            panic!("expected readable threads")
        };
        (threads, *cache_truncated)
    }

    #[test]
    fn threads_are_nested_and_cpu_uses_each_threads_counter() {
        let temp = tempfile::tempdir().unwrap();
        fixture(temp.path(), 100);
        let mut collector = ThreadCollector::default();
        let now = Instant::now();
        let processes = [process(100)];
        let first = collector.sample_proc(&processes, temp.path(), 10, 100, now);
        let (threads, truncated) = available(&first[&100]);
        assert!(!truncated);
        assert_eq!(
            threads.iter().map(|thread| thread.tid).collect::<Vec<_>>(),
            [100, 101]
        );
        assert!(threads.iter().all(|thread| thread.cpu_percent.is_none()));
        assert_eq!(threads[1].name, "worker ) with spaces");
        write_stat(&temp.path().join("100/task/101/stat"), 101, 1001, 70);
        let second = collector.sample_proc(
            &processes,
            temp.path(),
            10,
            100,
            now + Duration::from_secs(1),
        );
        let (threads, _) = available(&second[&100]);
        assert_eq!(threads[0].cpu_percent, Some(0.0));
        assert_eq!(threads[1].cpu_percent, Some(50.0));
        let json = serde_json::to_value(&second[&100]).unwrap();
        assert!(json["threads"][1].get("rss_bytes").is_none());
    }

    #[test]
    fn reused_or_disappeared_threads_discard_cpu_baselines() {
        let temp = tempfile::tempdir().unwrap();
        fixture(temp.path(), 100);
        let mut collector = ThreadCollector::default();
        let now = Instant::now();
        let processes = [process(100)];
        collector.sample_proc(&processes, temp.path(), 10, 100, now);
        write_stat(&temp.path().join("100/task/101/stat"), 101, 1100, 50);
        let reused = collector.sample_proc(
            &processes,
            temp.path(),
            10,
            100,
            now + Duration::from_secs(1),
        );
        assert_eq!(available(&reused[&100]).0[1].cpu_percent, None);
        write_stat(&temp.path().join("100/task/101/stat"), 101, 1100, 1);
        let reset = collector.sample_proc(
            &processes,
            temp.path(),
            10,
            100,
            now + Duration::from_secs(2),
        );
        assert_eq!(available(&reset[&100]).0[1].cpu_percent, None);
        fs::remove_dir_all(temp.path().join("100/task/101")).unwrap();
        let gone = collector.sample_proc(
            &processes,
            temp.path(),
            10,
            100,
            now + Duration::from_secs(3),
        );
        assert_eq!(available(&gone[&100]).0.len(), 1);
        assert_eq!(collector.previous.len(), 1);
        write_stat(&temp.path().join("100/stat"), 100, 1200, 1);
        let owner_reused = collector.sample_proc(
            &processes,
            temp.path(),
            10,
            100,
            now + Duration::from_secs(4),
        );
        assert!(matches!(owner_reused[&100], ProcessThreads::Unavailable));
        assert!(collector.previous.is_empty());
    }

    #[test]
    fn missing_or_malformed_thread_data_is_unavailable() {
        let temp = tempfile::tempdir().unwrap();
        fixture(temp.path(), 100);
        fs::remove_dir_all(temp.path().join("100/task")).unwrap();
        let result = ThreadCollector::default().sample_proc(
            &[process(100)],
            temp.path(),
            10,
            100,
            Instant::now(),
        );
        assert!(matches!(result[&100], ProcessThreads::Unavailable));
        assert!(parse_stat("malformed").is_none());
        assert!(parse_stat("1 (bad) S").is_none());
        let long = temp.path().join("long-stat");
        fs::write(&long, "x".repeat(4097)).unwrap();
        assert!(read_stat(&long).is_none());
    }

    #[test]
    fn thread_snapshots_and_baselines_have_per_process_and_global_bounds() {
        let temp = tempfile::tempdir().unwrap();
        let processes: Vec<_> = (1..=17).map(|index| process(index * 1000)).collect();
        for process in &processes {
            fixture(temp.path(), process.pid);
            for tid in process.pid + 2..process.pid + 260 {
                write_stat(
                    &temp.path().join(format!("{}/task/{tid}/stat", process.pid)),
                    tid,
                    1001,
                    0,
                );
            }
        }
        let mut collector = ThreadCollector::default();
        let result = collector.sample_proc(&processes, temp.path(), 10, 100, Instant::now());
        let mut count = 0;
        for process in &processes {
            let (threads, truncated) = available(&result[&process.pid]);
            assert!(truncated);
            assert!(threads.len() <= MAX_THREADS_PER_PROCESS);
            if !threads.is_empty() {
                assert!(threads.iter().any(|thread| thread.tid == process.pid));
            }
            count += threads.len();
        }
        assert_eq!(count, MAX_CACHED_THREADS);
        assert_eq!(collector.previous.len(), MAX_CACHED_THREADS);
    }
}
