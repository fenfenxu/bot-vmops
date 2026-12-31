use crate::model::{ProcessDetail, ProcessList, ProcessThreads, Snapshot};
use serde::Deserialize;

#[derive(Debug, Clone, Copy, Default, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum ProcessSort {
    #[default]
    Memory,
    Cpu,
    Pid,
}

impl ProcessSort {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Memory => "memory",
            Self::Cpu => "cpu",
            Self::Pid => "pid",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortOrder {
    Asc,
    Desc,
}

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProcessQuery {
    pub sort: ProcessSort,
    pub order: Option<SortOrder>,
    pub limit: usize,
    pub offset: usize,
    pub name: Option<String>,
    pub search: Option<String>,
}

impl Default for ProcessQuery {
    fn default() -> Self {
        Self {
            sort: ProcessSort::Memory,
            order: None,
            limit: 50,
            offset: 0,
            name: None,
            search: None,
        }
    }
}

impl ProcessQuery {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !(1..=500).contains(&self.limit) {
            return Err("limit must be between 1 and 500");
        }
        if self.offset > 100_000 {
            return Err("offset must be <= 100000");
        }
        if self.name.as_ref().is_some_and(|name| name.len() > 128) {
            return Err("name filter must be <= 128 bytes");
        }
        if self
            .search
            .as_ref()
            .is_some_and(|search| search.len() > 128)
        {
            return Err("search filter must be <= 128 bytes");
        }
        Ok(())
    }
}

pub fn process_list(snapshot: &Snapshot, query: &ProcessQuery) -> ProcessList {
    let filter = query.name.as_ref().map(|name| name.to_lowercase());
    let search = query
        .search
        .as_ref()
        .map(|search| search.trim().to_lowercase());
    let order = query.order.unwrap_or(match query.sort {
        ProcessSort::Pid => SortOrder::Asc,
        ProcessSort::Memory | ProcessSort::Cpu => SortOrder::Desc,
    });
    let mut processes: Vec<_> = snapshot
        .processes
        .iter()
        .filter(|process| {
            filter
                .as_ref()
                .is_none_or(|name| process.name.to_lowercase().contains(name))
                && search.as_ref().is_none_or(|search| {
                    process.name.to_lowercase().contains(search)
                        || process
                            .command_hint
                            .as_ref()
                            .is_some_and(|hint| hint.to_lowercase().contains(search))
                        || process
                            .exe_path
                            .as_ref()
                            .is_some_and(|path| path.to_lowercase().contains(search))
                        || process
                            .cwd
                            .as_ref()
                            .is_some_and(|path| path.to_lowercase().contains(search))
                        || process.pid.to_string().contains(search)
                        || process.status.to_lowercase().contains(search)
                        || process
                            .user_id
                            .as_ref()
                            .is_some_and(|user| user.to_lowercase().contains(search))
                })
        })
        .collect();
    processes.sort_unstable_by(|left, right| {
        let comparison = match query.sort {
            ProcessSort::Memory => left.rss_bytes.cmp(&right.rss_bytes),
            ProcessSort::Cpu => match (left.cpu_percent, right.cpu_percent) {
                (Some(left), Some(right)) => left.total_cmp(&right),
                (None, Some(_)) => return std::cmp::Ordering::Greater,
                (Some(_), None) => return std::cmp::Ordering::Less,
                (None, None) => std::cmp::Ordering::Equal,
            },
            ProcessSort::Pid => left.pid.cmp(&right.pid),
        };
        match order {
            SortOrder::Asc => comparison,
            SortOrder::Desc => comparison.reverse(),
        }
        .then(left.pid.cmp(&right.pid))
    });
    let matched_count = processes.len();
    ProcessList {
        sampled_at_unix_ms: snapshot.processes_sampled_at_unix_ms,
        total_visible: snapshot.processes_total,
        cached_count: snapshot.processes.len(),
        cache_truncated: snapshot.processes.len() < snapshot.processes_total,
        matched_count,
        offset: query.offset,
        limit: query.limit,
        sort: query.sort.as_str().into(),
        processes: processes
            .into_iter()
            .skip(query.offset)
            .take(query.limit)
            .cloned()
            .collect(),
    }
}

pub fn process_detail(snapshot: &Snapshot, pid: u32) -> Option<ProcessDetail> {
    snapshot
        .processes
        .iter()
        .find(|process| process.pid == pid)
        .map(|process| ProcessDetail {
            sampled_at_unix_ms: snapshot.processes_sampled_at_unix_ms,
            process: process.clone(),
            threads: snapshot.process_threads.get(&pid).cloned().unwrap_or(
                if cfg!(target_os = "linux") {
                    ProcessThreads::Unavailable
                } else {
                    ProcessThreads::Unsupported
                },
            ),
        })
}
