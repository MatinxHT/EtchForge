use crate::Job;
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

#[derive(Clone)]
pub struct Qemu {
    program: PathBuf,
    lib: Option<PathBuf>,
}

impl Qemu {
    pub fn new(program: PathBuf, lib: Option<PathBuf>) -> Self {
        Self { program, lib }
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(&self.program);
        if let Some(dir) = &self.lib {
            #[cfg(target_os = "macos")]
            cmd.env("DYLD_LIBRARY_PATH", dir);
            #[cfg(target_os = "linux")]
            cmd.env("LD_LIBRARY_PATH", dir);
            #[cfg(windows)]
            cmd.env("PATH", dir);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        cmd.env("LC_ALL", "C");
        cmd
    }

    pub fn version(&self) -> Result<String> {
        let output = self.command().arg("--version").output()?;
        ensure!(output.status.success(), "qemu-img unavailable");
        Ok(String::from_utf8_lossy(&output.stdout)
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned())
    }

    pub(crate) fn info(&self, path: &Path, format: Option<&str>, job: &Job) -> Result<Value> {
        let mut cmd = self.command();
        cmd.args(["info", "--output=json"]);
        if let Some(f) = format {
            cmd.args(["-f", f]);
        }
        let data = run(cmd.arg(path), job, false)?;
        Ok(serde_json::from_slice(&data)?)
    }

    pub(crate) fn read(
        &self,
        path: &Path,
        format: &str,
        offset: u64,
        count: usize,
        job: &Job,
    ) -> Result<Vec<u8>> {
        // Restrict the source itself to a bounded slice. No dd skip/count
        // interaction, including on versions that silently return zero bytes.
        let start = offset / 512 * 512;
        let prefix = (offset - start) as usize;
        let size = (prefix + count).next_multiple_of(512);
        let slice = json!({"driver":"raw", "offset":start, "size":size,
            "file":{"driver":format,"file":{"driver":"file","filename":path}}});
        let work = tempfile::tempdir()?;
        let out = work.path().join("slice.raw");
        let mut cmd = self.command();
        cmd.args(["dd", "-O", "raw", "bs=512"])
            .arg(format!("count={}", size / 512))
            .arg(format!("if=json:{slice}"))
            .arg(format!("of={}", out.display()));
        run(&mut cmd, job, false)?;
        ensure!(
            fs::metadata(&out)?.len() == size as u64,
            "Short read at offset {offset}: expected {size} bytes"
        );
        Ok(fs::read(out)?[prefix..prefix + count].to_vec())
    }

    pub(crate) fn convert(
        &self,
        src: &Path,
        format: &str,
        dst: &Path,
        target: &str,
        options: Option<&str>,
        job: &Job,
    ) -> Result<()> {
        let mut cmd = self.command();
        cmd.args(["convert", "-p", "-f", format, "-O", target]);
        if let Some(opts) = options {
            cmd.args(["-o", opts]);
        }
        run(cmd.arg(src).arg(dst), job, true)?;
        Ok(())
    }
}

fn drain(mut stream: impl Read, tx: mpsc::SyncSender<(usize, Vec<u8>)>, id: usize) {
    let mut buf = [0; 4096];
    while let Ok(n) = stream.read(&mut buf) {
        if n == 0 || tx.send((id, buf[..n].to_vec())).is_err() {
            break;
        }
    }
}

fn run(cmd: &mut Command, job: &Job, progress: bool) -> Result<Vec<u8>> {
    job.check()?;
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Cannot launch qemu-img")?;
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let (tx, rx) = mpsc::sync_channel(16);
    let err_tx = tx.clone();
    let readers = [
        thread::spawn(move || drain(stdout, tx, 0)),
        thread::spawn(move || drain(stderr, err_tx, 1)),
    ];
    let mut logs = [Vec::new(), Vec::new()];
    let mut last = 0;
    loop {
        if job.cancelled() {
            let _ = child.kill();
            break;
        }
        match rx.recv_timeout(Duration::from_millis(40)) {
            Ok((id, data)) => {
                let log = &mut logs[id];
                log.extend(data);
                if log.len() > 1024 * 1024 {
                    log.drain(..log.len() - 1024 * 1024);
                }
                if progress {
                    let tail = String::from_utf8_lossy(&log[log.len().saturating_sub(256)..]);
                    if let Some((before, _)) = tail.rsplit_once("/100%") {
                        if let Some(pct) = before
                            .rsplit('(')
                            .next()
                            .and_then(|s| s.parse::<f32>().ok())
                        {
                            let value = (pct as u8).min(98);
                            if value > last {
                                (job.progress)(value);
                                last = value;
                            }
                        }
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    drop(rx);
    let status = child.wait()?;
    for reader in readers {
        let _ = reader.join();
    }
    job.check()?;
    if !status.success() {
        bail!(
            "qemu-img {status}: {}",
            String::from_utf8_lossy(&logs[1]).trim()
        );
    }
    Ok(std::mem::take(&mut logs[0]))
}
