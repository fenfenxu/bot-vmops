#![cfg(unix)]

use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::AsyncReadExt,
    process::{Child, Command},
    time::timeout,
};

const WAIT: Duration = Duration::from_secs(6);

fn command(temp: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_bot-vm-ops"));
    command
        .current_dir(temp)
        .env("HOME", temp)
        .env("XDG_CONFIG_HOME", temp.join("config"))
        .env("XDG_DATA_HOME", temp.join("data"))
        .env("XDG_STATE_HOME", temp.join("state"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}

struct Host {
    child: Child,
}

impl Host {
    fn start(temp: &Path) -> Self {
        let child = command(temp)
            .args([
                "mcp",
                "--server",
                "http://127.0.0.1:9876",
                "--token-file",
                "/absolute/path/token",
            ])
            .spawn()
            .unwrap();
        Self { child }
    }

    async fn finish_disabled(mut self) -> String {
        let status = timeout(WAIT, self.child.wait())
            .await
            .expect("mcp did not exit within six seconds")
            .unwrap();
        assert_eq!(status.code(), Some(1), "disabled mcp must exit non-zero");
        let mut stderr = String::new();
        if let Some(mut pipe) = self.child.stderr.take() {
            timeout(WAIT, pipe.read_to_string(&mut stderr))
                .await
                .expect("stderr read timed out")
                .unwrap();
        }
        let mut stdout = Vec::new();
        if let Some(mut pipe) = self.child.stdout.take() {
            timeout(WAIT, pipe.read_to_end(&mut stdout))
                .await
                .expect("stdout read timed out")
                .unwrap();
        }
        assert!(
            stdout.is_empty(),
            "disabled mcp must not emit protocol bytes on stdout: {:?}",
            String::from_utf8_lossy(&stdout)
        );
        stderr
    }
}

#[tokio::test]
async fn mcp_subcommand_is_disabled_and_emits_no_protocol() {
    let temp = tempfile::tempdir().unwrap();
    let stderr = Host::start(temp.path()).finish_disabled().await;
    assert!(
        stderr.contains("mcp subcommand is disabled"),
        "stderr should explain the disablement: {stderr}"
    );
    assert!(
        stderr.to_lowercase().contains("cli") || stderr.to_lowercase().contains("skill"),
        "stderr should point callers to CLI/Skill: {stderr}"
    );
}
