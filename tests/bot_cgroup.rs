use bot_vm_ops::model::{
    CgroupResourceScope, CgroupResourceUsage, CgroupUnavailableReason, cgroup::CgroupV2Sampler,
};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tempfile::TempDir;

struct Fixture {
    _temp: TempDir,
    proc_root: PathBuf,
    mount_root: PathBuf,
    cgroup_dir: PathBuf,
}

impl Fixture {
    fn new(membership: &str, mount_root: &str, mount_name: &str) -> Self {
        let temp = tempfile::tempdir().expect("create isolated fixture directory");
        let base = fs::canonicalize(temp.path()).expect("canonical fixture root");
        let proc_root = base.join("proc");
        let proc_self = proc_root.join("self");
        fs::create_dir_all(&proc_self).expect("create proc fixture");
        let mount_root_path = base.join("sys").join(mount_name);
        fs::create_dir_all(&mount_root_path).expect("create cgroup2 mount fixture");
        let cgroup_mount = format!("{} {}", mount_root, escape_mount_field(&mount_root_path));
        write_proc_files(&proc_self, membership, &[&cgroup_mount]);
        let relative = Path::new(membership)
            .strip_prefix(Path::new(mount_root))
            .expect("fixture membership is beneath mount root");
        let cgroup_dir = mount_root_path.join(relative);
        fs::create_dir_all(&cgroup_dir).expect("create cgroup fixture directory");
        write_stats(&cgroup_dir, 2_000_000, 1024, "max");
        Self {
            _temp: temp,
            proc_root,
            mount_root: mount_root_path,
            cgroup_dir,
        }
    }

    fn sample(&self, sampler: &mut CgroupV2Sampler, instant: Instant) -> CgroupResourceUsage {
        sampler.sample_from_proc_root(&self.proc_root, instant, 1234)
    }
}

fn escape_mount_field(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "\\134")
        .replace(' ', "\\040")
        .replace('\t', "\\011")
        .replace('\n', "\\012")
}

fn write_proc_files(proc_self: &Path, membership: &str, mounts: &[&str]) {
    fs::write(proc_self.join("cgroup"), format!("0::{membership}\n"))
        .expect("write proc cgroup fixture");
    let mountinfo = mounts
        .iter()
        .enumerate()
        .map(|(index, mount)| {
            let (root, point) = mount.split_once(' ').expect("mount fixture has two fields");
            format!(
                "{} 25 0:32 {root} {point} rw,nosuid,nodev,noexec,relatime - cgroup2 cgroup rw",
                index + 36
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(proc_self.join("mountinfo"), mountinfo).expect("write mountinfo fixture");
}

fn write_stats(directory: &Path, cpu_usage_usec: u64, memory_current: u64, memory_max: &str) {
    fs::write(
        directory.join("cpu.stat"),
        format!("usage_usec {cpu_usage_usec}\nuser_usec 1\nsystem_usec 1\n"),
    )
    .expect("write cpu.stat fixture");
    fs::write(
        directory.join("memory.current"),
        format!("{memory_current}\n"),
    )
    .expect("write memory.current fixture");
    fs::write(directory.join("memory.max"), format!("{memory_max}\n"))
        .expect("write memory.max fixture");
}

fn metrics(usage: CgroupResourceUsage) -> bot_vm_ops::model::CgroupResourceMetrics {
    match usage {
        CgroupResourceUsage::Available { metrics } => metrics,
        other => panic!("expected available cgroup metrics, got {other:?}"),
    }
}

fn unavailable_reason(usage: CgroupResourceUsage) -> CgroupUnavailableReason {
    match usage {
        CgroupResourceUsage::Unavailable { reason } => reason,
        other => panic!("expected unavailable cgroup metrics, got {other:?}"),
    }
}

#[test]
fn resolves_the_most_specific_visible_mount_and_reports_namespace_scope() {
    let temp = tempfile::tempdir().expect("create isolated fixture directory");
    let base = fs::canonicalize(temp.path()).expect("canonical fixture root");
    let proc_self = base.join("proc/self");
    fs::create_dir_all(&proc_self).expect("create proc fixture");
    let broad_mount = base.join("sys/broad");
    let specific_mount = base.join("sys/specific mount");
    fs::create_dir_all(broad_mount.join("tenant.slice/bot.service/worker"))
        .expect("create broad mount fixture");
    let cgroup_dir = specific_mount.join("bot.service/worker");
    fs::create_dir_all(&cgroup_dir).expect("create namespace mount fixture");
    write_stats(&cgroup_dir, 3_500_000, 3072, "8192");
    write_proc_files(
        &proc_self,
        "/tenant.slice/bot.service/worker",
        &[
            format!("/ {}", escape_mount_field(&broad_mount)).as_str(),
            format!("/tenant.slice {}", escape_mount_field(&specific_mount)).as_str(),
        ],
    );

    let mut sampler = CgroupV2Sampler::default();
    let metrics = metrics(sampler.sample_from_proc_root(&base.join("proc"), Instant::now(), 500));
    assert_eq!(
        metrics.scope,
        CgroupResourceScope::Current {
            path: "/tenant.slice/bot.service/worker".into()
        }
    );
    assert_eq!(metrics.cpu_usage_usec_total, 3_500_000);
    assert_eq!(
        metrics.cpu_percent, None,
        "first sample establishes a baseline"
    );
    assert_eq!(metrics.memory_current_bytes, 3072);
    assert_eq!(metrics.memory_limit_bytes, Some(8192));
    assert_eq!(metrics.sampled_at_unix_ms, 500);
}

#[test]
fn cpu_rate_uses_monotonic_deltas_and_resets_without_a_negative_spike() {
    let fixture = Fixture::new("/slice/bot", "/slice", "fs/cgroup with space");
    let mut sampler = CgroupV2Sampler::default();
    let start = Instant::now();

    let first = metrics(fixture.sample(&mut sampler, start));
    assert_eq!(first.cpu_percent, None);

    write_stats(&fixture.cgroup_dir, 5_000_000, 1024, "max");
    let second = metrics(fixture.sample(&mut sampler, start + Duration::from_secs(2)));
    assert_eq!(second.cpu_percent, Some(150.0));
    assert_eq!(second.memory_limit_bytes, None);

    write_stats(&fixture.cgroup_dir, 1_000_000, 1024, "max");
    let after_reset = metrics(fixture.sample(&mut sampler, start + Duration::from_secs(3)));
    assert_eq!(after_reset.cpu_percent, None);

    write_stats(&fixture.cgroup_dir, 1_500_000, 1024, "max");
    let recovered = metrics(fixture.sample(&mut sampler, start + Duration::from_millis(3500)));
    assert_eq!(recovered.cpu_percent, Some(100.0));
}

#[test]
fn cgroup_v1_missing_data_and_permission_denial_are_unavailable() {
    let legacy = tempfile::tempdir().expect("create isolated proc fixture");
    fs::create_dir_all(legacy.path().join("self")).expect("create proc self fixture");
    fs::write(
        legacy.path().join("self/cgroup"),
        "7:cpu,cpuacct:/slice/bot\n",
    )
    .expect("write v1 membership");
    fs::write(legacy.path().join("self/mountinfo"), "").expect("write empty mountinfo");
    let mut sampler = CgroupV2Sampler::default();
    assert_eq!(
        unavailable_reason(sampler.sample_from_proc_root(legacy.path(), Instant::now(), 1,)),
        CgroupUnavailableReason::UnsupportedVersion,
    );

    let missing = Fixture::new("/bot", "/", "missing");
    fs::remove_file(missing.cgroup_dir.join("memory.max")).expect("remove required stat file");
    assert_eq!(
        unavailable_reason(missing.sample(&mut sampler, Instant::now())),
        CgroupUnavailableReason::MissingData,
    );

    let denied = Fixture::new("/bot", "/", "denied");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(
            denied.cgroup_dir.join("memory.current"),
            fs::Permissions::from_mode(0o0),
        )
        .expect("make fixture unreadable");
        assert_eq!(
            unavailable_reason(denied.sample(&mut sampler, Instant::now())),
            CgroupUnavailableReason::PermissionDenied,
        );
    }
}

#[test]
fn namespace_membership_rejects_dot_and_parent_path_components() {
    let fixture = tempfile::tempdir().expect("create isolated proc fixture");
    fs::create_dir_all(fixture.path().join("self")).expect("create proc self fixture");
    fs::write(
        fixture.path().join("self/cgroup"),
        "0::/tenant.slice/../outside\n",
    )
    .expect("write unsafe membership fixture");

    let mut sampler = CgroupV2Sampler::default();
    assert_eq!(
        unavailable_reason(sampler.sample_from_proc_root(fixture.path(), Instant::now(), 1,)),
        CgroupUnavailableReason::UnsafePath,
    );
}

#[test]
fn depth_and_file_read_limits_fail_closed() {
    let long_membership = format!("/{}", vec!["nested"; 65].join("/"));
    let deep = Fixture::new(&long_membership, "/", "deep");
    let mut sampler = CgroupV2Sampler::default();
    assert_eq!(
        unavailable_reason(deep.sample(&mut sampler, Instant::now())),
        CgroupUnavailableReason::LimitExceeded,
    );

    let oversized = Fixture::new("/bot", "/", "oversized");
    fs::write(
        oversized.cgroup_dir.join("cpu.stat"),
        vec![b'x'; bot_vm_ops::model::cgroup::MAX_CGROUP_STAT_FILE_BYTES + 1],
    )
    .expect("write oversized cpu.stat fixture");
    assert_eq!(
        unavailable_reason(oversized.sample(&mut sampler, Instant::now())),
        CgroupUnavailableReason::LimitExceeded,
    );

    let too_many_mounts = Fixture::new("/bot", "/", "many-mounts");
    let entries = (0..=bot_vm_ops::model::cgroup::MAX_MOUNTINFO_ENTRIES)
        .map(|index| format!("fixture mount {index}"))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(too_many_mounts.proc_root.join("self/mountinfo"), entries)
        .expect("write over-limit mountinfo fixture");
    assert_eq!(
        unavailable_reason(too_many_mounts.sample(&mut sampler, Instant::now())),
        CgroupUnavailableReason::LimitExceeded,
    );
}

#[cfg(unix)]
#[test]
fn cgroup_path_symlinks_are_not_followed() {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new("/bot/child", "/", "symlink");
    fs::remove_dir_all(&fixture.cgroup_dir).expect("remove leaf fixture");
    symlink(fixture.mount_root.join("target"), &fixture.cgroup_dir)
        .expect("replace cgroup path with symlink");
    fs::create_dir(fixture.mount_root.join("target")).expect("create symlink target");
    write_stats(&fixture.mount_root.join("target"), 1, 1, "1");

    let mut sampler = CgroupV2Sampler::default();
    assert_eq!(
        unavailable_reason(fixture.sample(&mut sampler, Instant::now())),
        CgroupUnavailableReason::UnsafePath,
    );
}

#[test]
fn cgroup_memory_serialization_is_distinct_from_process_rss() {
    let fixture = Fixture::new("/bot", "/", "accounting");
    let mut sampler = CgroupV2Sampler::default();
    let metrics = metrics(fixture.sample(&mut sampler, Instant::now()));
    let json = serde_json::to_value(metrics).expect("serialize cgroup resource metrics");
    assert_eq!(json["memory_current_bytes"], 1024);
    assert_eq!(json["memory_limit_bytes"], serde_json::Value::Null);
    assert!(json.get("rss_bytes").is_none());
    assert!(json.get("process_tree_rss_bytes").is_none());
    assert!(json["scope"].get("path").is_some());
}
