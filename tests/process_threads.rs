#[cfg(target_os = "linux")]
#[test]
fn worker_threads_never_appear_as_processes() {
    use bot_vm_ops::{collector::Collector, config::CollectorConfig};
    use std::sync::mpsc;

    let (started, worker) = mpsc::channel();
    let (stop, stopped) = mpsc::channel();
    let thread = std::thread::Builder::new()
        .name("owned-worker".into())
        .spawn(move || {
            started
                .send(unsafe { libc::syscall(libc::SYS_gettid) as u32 })
                .unwrap();
            let _ = stopped.recv();
        })
        .unwrap();
    let tid = worker.recv().unwrap();
    let snapshot = Collector::new().sample(&CollectorConfig::default());
    // Release the owned thread even if the following assertions fail.
    stop.send(()).unwrap();
    thread.join().unwrap();
    assert!(
        snapshot
            .processes
            .iter()
            .any(|p| p.pid == std::process::id())
    );
    assert!(
        snapshot.processes.iter().all(|p| p.pid != tid),
        "worker TID {tid} leaked into the process list"
    );
    assert!(bot_vm_ops::service::process_detail(&snapshot, tid).is_none());
    let detail = bot_vm_ops::service::process_detail(&snapshot, std::process::id()).unwrap();
    let bot_vm_ops::model::ProcessThreads::Available { threads, .. } = detail.threads else {
        panic!("own Linux threads must be readable")
    };
    assert!(
        threads
            .iter()
            .any(|thread| thread.tid == tid && thread.name == "owned-worker")
    );
    assert!(
        threads
            .iter()
            .any(|thread| thread.tid == std::process::id())
    );
}
