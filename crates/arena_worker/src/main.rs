mod cache;
mod client;
mod runner;
mod sandbox;
mod wasi_host;

use arena_core::{GauntletTier, WorkerLimits};
use client::WorkerClient;
use rand::rngs::OsRng;
use rand::RngCore;
use std::env;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

fn print_usage() {
    eprintln!(
        "Usage:
  arena_worker --compile-only <in.wasm> <out.cwasm>
  arena_worker validate <bot.wasm> --prt <prt> [--turns 4] [--seed 42]
  arena_worker local <bot.wasm> --prt <prt> [--tier silver] [--pairs N] [--max-turns 500] [--seed N] [--stderr]
  arena_worker run [--server URL] [--secret SECRET] [--hmac-secret SECRET] [--worker-id ID] [--once] [--max-jobs N]"
    );
}

fn flag_value(args: &[String], flag: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone())
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        print_usage();
        std::process::exit(1);
    }

    if args[0] == "--compile-only" {
        if args.len() != 3 {
            eprintln!("Usage: arena_worker --compile-only <in.wasm> <out.cwasm>");
            std::process::exit(1);
        }
        let code = sandbox::run_compile_only_cli(
            &PathBuf::from(&args[1]),
            &PathBuf::from(&args[2]),
        );
        std::process::exit(code);
    }

    match args[0].as_str() {
        "validate" => {
            if args.len() < 2 {
                print_usage();
                std::process::exit(1);
            }
            let wasm_path = PathBuf::from(&args[1]);
            let prt = flag_value(&args, "--prt").unwrap_or_else(|| "Joat".to_string());
            let turns: u32 = flag_value(&args, "--turns")
                .and_then(|s| s.parse().ok())
                .unwrap_or(4);
            let seed: u64 = flag_value(&args, "--seed")
                .and_then(|s| s.parse().ok())
                .unwrap_or(42);
            let hmac_secret = env::var("ARENA_HMAC_SECRET")
                .unwrap_or_else(|_| "local-dev-hmac-secret".to_string());
            let limits = WorkerLimits::default();
            let res = match runner::validate_wasm_file(
                &wasm_path,
                &prt,
                turns,
                seed,
                hmac_secret.as_bytes(),
                &limits,
                Arc::new(AtomicBool::new(false)),
                args.iter().any(|a| a == "--stderr"),
            ) {
                Ok(r) => r,
                Err(code) => {
                    eprintln!("Validation infrastructure error: {:?}", code);
                    std::process::exit(2);
                }
            };
            println!("{}", serde_json::to_string_pretty(&res).unwrap());
            if res.outcome != "accepted" {
                std::process::exit(1);
            }
        }
        "local" => {
            if args.len() < 2 {
                print_usage();
                std::process::exit(1);
            }
            let wasm_path = PathBuf::from(&args[1]);
            let prt = flag_value(&args, "--prt").unwrap_or_else(|| "Joat".to_string());
            let tier = flag_value(&args, "--tier")
                .and_then(|s| GauntletTier::parse(&s))
                .unwrap_or(GauntletTier::Silver);
            let pairs = flag_value(&args, "--pairs").and_then(|s| s.parse().ok());
            let max_turns: u32 = flag_value(&args, "--max-turns")
                .and_then(|s| s.parse().ok())
                .unwrap_or(arena_core::DEFAULT_MAX_ARENA_TURNS);
            let seed = flag_value(&args, "--seed").and_then(|s| s.parse().ok());
            let stderr = args.iter().any(|a| a == "--stderr");
            let hmac_secret = env::var("ARENA_HMAC_SECRET")
                .unwrap_or_else(|_| "local-dev-hmac-secret".to_string());
            if let Err(err) = runner::run_local_match(
                &wasm_path,
                &prt,
                tier,
                pairs,
                max_turns,
                seed,
                hmac_secret.as_bytes(),
                stderr,
            ) {
                eprintln!("Error: {}", err);
                std::process::exit(1);
            }
        }
        "run" => {
            let server_url = flag_value(&args, "--server")
                .or_else(|| env::var("ARENA_SERVER_URL").ok())
                .unwrap_or_else(|| "http://127.0.0.1:3000".to_string());
            let secret = flag_value(&args, "--secret")
                .or_else(|| env::var("ARENA_WORKER_SECRET").ok())
                .unwrap_or_default();
            if secret.trim().is_empty() {
                eprintln!("ARENA_WORKER_SECRET (or --secret) is required");
                std::process::exit(1);
            }
            let (hmac_secret, hmac_source) = match flag_value(&args, "--hmac-secret")
                .or_else(|| env::var("ARENA_HMAC_SECRET").ok())
                .filter(|s| !s.is_empty())
            {
                Some(s) => (s.into_bytes(), "configured"),
                None => {
                    let mut buf = [0u8; 32];
                    OsRng.fill_bytes(&mut buf);
                    (buf.to_vec(), "ephemeral")
                }
            };
            let worker_id = flag_value(&args, "--worker-id")
                .or_else(|| env::var("FLY_MACHINE_ID").ok())
                .unwrap_or_else(|| format!("worker_{}", std::process::id()));
            let once = args.iter().any(|a| a == "--once");
            let max_jobs: usize = flag_value(&args, "--max-jobs")
                .and_then(|s| s.parse().ok())
                .unwrap_or(50);

            eprintln!(
                "Arena worker '{}' starting (server={}, max_jobs={}, once={}, hmac={})",
                worker_id, server_url, max_jobs, once, hmac_source
            );

            let client = WorkerClient::new(server_url, secret, worker_id);
            let mut processed = 0usize;
            while processed < max_jobs {
                match client.claim_job() {
                    Ok(Some(job)) => {
                        eprintln!(
                            "Claimed job #{} (kind={}, attempt={})",
                            job.job_id, job.kind, job.attempt
                        );
                        runner::run_job(&client, job, &hmac_secret);
                        processed += 1;
                        if once {
                            break;
                        }
                    }
                    Ok(None) => {
                        eprintln!("Queue empty after {} job(s); exiting cleanly.", processed);
                        break;
                    }
                    Err(e) => {
                        eprintln!("claim_job failed: {}", e);
                        std::process::exit(1);
                    }
                }
            }
            if processed >= max_jobs && !once {
                eprintln!("Batch cap ({}) reached; exiting cleanly.", max_jobs);
            }
        }
        _ => {
            print_usage();
            std::process::exit(1);
        }
    }
}
