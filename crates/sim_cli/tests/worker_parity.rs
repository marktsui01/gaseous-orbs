use serde_json::Value;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_test_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("stars_sim_cli_{}_{}", tag, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

fn extract_json_summary(stdout: &str) -> Value {
    let line = stdout
        .lines()
        .find(|l| l.starts_with("JSON_SUMMARY: "))
        .unwrap_or_else(|| panic!("Missing JSON_SUMMARY line in stdout:\n{}", stdout));
    serde_json::from_str(line.trim_start_matches("JSON_SUMMARY: "))
        .expect("valid JSON_SUMMARY payload")
}

#[test]
fn worker_ipc_matches_in_process_mirror_duel_and_trace_diff() {
    let sim_cli = env!("CARGO_BIN_EXE_sim_cli");
    let ai_worker = env!("CARGO_BIN_EXE_ai_worker");
    let base = temp_test_dir("worker_parity");
    let inproc_forks = base.join("inproc_forks");
    let ipc_summary = base.join("ipc_summary.jsonl");

    let out_inproc = Command::new(sim_cli)
        .args([
            "matrix",
            "--mode",
            "mirror-duels",
            "--size",
            "small",
            "--prt",
            "joat",
            "--seeds",
            "1",
            "--turns",
            "25",
            "--workers",
            "2",
            "--champ",
            "expert",
            "--cand",
            "expert",
            "--fork-years",
            "2410",
            "--save-all-forks",
            "--fork-dir",
            inproc_forks.to_str().unwrap(),
            "--json-summary",
        ])
        .output()
        .expect("run in-process mirror-duels");
    assert!(
        out_inproc.status.success(),
        "in-process matrix failed: {}",
        String::from_utf8_lossy(&out_inproc.stderr)
    );

    let out_ipc = Command::new(sim_cli)
        .args([
            "matrix",
            "--mode",
            "mirror-duels",
            "--size",
            "small",
            "--prt",
            "joat",
            "--seeds",
            "1",
            "--turns",
            "25",
            "--workers",
            "2",
            "--champ",
            "expert",
            "--champ-bin",
            ai_worker,
            "--cand",
            "expert",
            "--cand-bin",
            ai_worker,
            "--summary-jsonl",
            ipc_summary.to_str().unwrap(),
            "--json-summary",
        ])
        .output()
        .expect("run IPC mirror-duels");
    assert!(
        out_ipc.status.success(),
        "IPC matrix failed: {}",
        String::from_utf8_lossy(&out_ipc.stderr)
    );

    let mut js_inproc = extract_json_summary(&String::from_utf8_lossy(&out_inproc.stdout));
    let mut js_ipc = extract_json_summary(&String::from_utf8_lossy(&out_ipc.stdout));
    js_inproc.as_object_mut().unwrap().remove("wall_s");
    js_ipc.as_object_mut().unwrap().remove("wall_s");
    assert_eq!(
        js_inproc, js_ipc,
        "IPC mirror-duels summary must match in-process deterministically"
    );

    let mut inproc_lines: Vec<Value> = fs::read_to_string(inproc_forks.join("summary.jsonl"))
        .expect("read inproc summary.jsonl")
        .lines()
        .map(|l| serde_json::from_str(l).expect("parse inproc line"))
        .collect();
    let mut ipc_lines: Vec<Value> = fs::read_to_string(&ipc_summary)
        .expect("read ipc summary.jsonl")
        .lines()
        .map(|l| serde_json::from_str(l).expect("parse ipc line"))
        .collect();
    let sort_key = |v: &Value| {
        (
            v["tag"].as_str().unwrap_or("").to_string(),
            v["seed"].as_u64().unwrap_or(0),
            v["mirror"].as_u64().unwrap_or(0),
        )
    };
    inproc_lines.sort_by_key(sort_key);
    ipc_lines.sort_by_key(sort_key);
    assert_eq!(inproc_lines.len(), 2);
    assert_eq!(inproc_lines, ipc_lines);

    let fork_file = fs::read_dir(&inproc_forks)
        .expect("list inproc forks")
        .filter_map(|e| e.ok().map(|de| de.path()))
        .find(|p| {
            p.extension().and_then(|e| e.to_str()) == Some("json")
                && p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .ends_with(".fork.json")
        })
        .expect("at least one generated .fork.json");

    let out_diff = Command::new(sim_cli)
        .args([
            "trace-diff",
            "--fork",
            fork_file.to_str().unwrap(),
            "--seed",
            "1234",
            "--champ",
            "expert",
            "--cand",
            "expert",
            "--cand-bin",
            ai_worker,
        ])
        .output()
        .expect("run trace-diff");
    assert!(
        out_diff.status.success(),
        "trace-diff failed: {}",
        String::from_utf8_lossy(&out_diff.stderr)
    );
    let diff_stdout = String::from_utf8_lossy(&out_diff.stdout);
    assert!(
        diff_stdout.contains("IDENTICAL") && !diff_stdout.contains(": DIFF"),
        "trace-diff between in-process HEAD and ai_worker must be IDENTICAL:\n{}",
        diff_stdout
    );

    let _ = fs::remove_dir_all(&base);
}
