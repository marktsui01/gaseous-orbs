use serde::Serialize;
use sim_core::state::{EmpireOrders, PlayerView};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

#[derive(Serialize)]
struct WorkerReqRef<'a> {
    init_seed: Option<u64>,
    view: &'a PlayerView,
}

/// Persistent stdio JSON-lines client wrapping a frozen external `ai_worker` process.
pub struct ExternalAiWorker {
    child: Child,
    stdin: Option<BufWriter<ChildStdin>>,
    stdout: BufReader<ChildStdout>,
    line_buf: String,
    label: String,
}

impl ExternalAiWorker {
    /// Spawns a persistent worker binary configured with `--archetype` and optional `--ai-params`.
    pub fn spawn(bin_path: &str, archetype: &str, ai_params_raw: Option<&str>) -> Self {
        let mut cmd = Command::new(bin_path);
        cmd.arg("--archetype").arg(archetype);
        if let Some(params) = ai_params_raw {
            cmd.arg("--ai-params").arg(params);
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());

        let mut child = cmd
            .spawn()
            .unwrap_or_else(|e| panic!("Failed to spawn AI worker '{}': {}", bin_path, e));
        let stdin = child.stdin.take().expect("worker stdin piped");
        let stdout = child.stdout.take().expect("worker stdout piped");

        Self {
            child,
            stdin: Some(BufWriter::new(stdin)),
            stdout: BufReader::new(stdout),
            line_buf: String::with_capacity(64 * 1024),
            label: format!("{} ({})", bin_path, archetype),
        }
    }

    /// Sends one `PlayerView` (+ optional seed reset on turn 1) and returns parsed `EmpireOrders`.
    pub fn plan_turn(&mut self, init_seed: Option<u64>, view: &PlayerView) -> EmpireOrders {
        let req = WorkerReqRef { init_seed, view };
        let stdin = self
            .stdin
            .as_mut()
            .unwrap_or_else(|| panic!("AI worker '{}' stdin already closed", self.label));
        serde_json::to_writer(&mut *stdin, &req).unwrap_or_else(|e| {
            panic!(
                "Failed to serialize request for AI worker '{}': {}",
                self.label, e
            )
        });
        stdin.write_all(b"\n").unwrap_or_else(|e| {
            panic!(
                "Failed to write newline to AI worker '{}': {}",
                self.label, e
            )
        });
        stdin.flush().unwrap_or_else(|e| {
            panic!(
                "Failed to flush stdin for AI worker '{}': {}",
                self.label, e
            )
        });

        self.line_buf.clear();
        let n = self
            .stdout
            .read_line(&mut self.line_buf)
            .unwrap_or_else(|e| {
                panic!(
                    "Failed to read response from AI worker '{}': {}",
                    self.label, e
                )
            });
        if n == 0 {
            panic!(
                "AI worker '{}' exited unexpectedly (EOF) on turn {} for empire {}",
                self.label, view.year, view.empire.id
            );
        }
        serde_json::from_str::<EmpireOrders>(self.line_buf.trim()).unwrap_or_else(|e| {
            panic!(
                "Invalid EmpireOrders JSON from AI worker '{}': {} (line={})",
                self.label,
                e,
                self.line_buf.trim()
            )
        })
    }
}

impl Drop for ExternalAiWorker {
    fn drop(&mut self) {
        // Close stdin first so the child reads EOF and exits cleanly before we wait.
        drop(self.stdin.take());
        let _ = self.child.wait();
    }
}
