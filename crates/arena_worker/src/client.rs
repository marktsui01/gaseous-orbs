//! HTTP client for `/api/arena/internal/v1/*`.

use arena_core::{
    ClaimJobResponse, FailJobRequest, HeartbeatResponse, SubmitGameResultRequest,
    SubmitHumanTurnRequest, SubmitValidationRequest, WorkerFailCode, MAX_WASM_ARTIFACT_BYTES,
};
use std::io::Read;
use std::time::Duration;

#[derive(Clone)]
pub struct WorkerClient {
    base_url: String,
    secret: String,
    worker_id: String,
    agent: ureq::Agent,
}

#[derive(Debug)]
pub enum ClientError {
    LeaseLost,
    Http { status: u16, msg: String },
    Transport(String),
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LeaseLost => write!(f, "lease lost"),
            Self::Http { status, msg } => write!(f, "HTTP {}: {}", status, msg),
            Self::Transport(msg) => write!(f, "transport error: {}", msg),
        }
    }
}

impl WorkerClient {
    pub fn new(base_url: String, secret: String, worker_id: String) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(60))
            .timeout_write(Duration::from_secs(60))
            .build();
        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            secret,
            worker_id,
            agent,
        }
    }

    fn auth_req(&self, req: ureq::Request, lease_token: Option<&str>) -> ureq::Request {
        let mut r = req
            .set("Authorization", &format!("Bearer {}", self.secret))
            .set("X-Arena-Worker-Id", &self.worker_id);
        if let Some(tok) = lease_token {
            r = r.set("X-Arena-Lease-Token", tok);
        }
        r
    }

    fn map_err(err: ureq::Error) -> ClientError {
        match err {
            ureq::Error::Status(409, resp) => {
                let body = resp.into_string().unwrap_or_default();
                if body.contains("LEASE_LOST") {
                    ClientError::LeaseLost
                } else {
                    ClientError::Http { status: 409, msg: body }
                }
            }
            ureq::Error::Status(status, resp) => ClientError::Http {
                status,
                msg: resp.into_string().unwrap_or_default(),
            },
            ureq::Error::Transport(t) => ClientError::Transport(t.to_string()),
        }
    }

    #[allow(dead_code)]
    pub fn claim_job(&self) -> Result<Option<ClaimJobResponse>, ClientError> {
        self.claim_job_with_opts(None, 0)
    }

    pub fn claim_job_with_opts(
        &self,
        kind: Option<&str>,
        wait_secs: u64,
    ) -> Result<Option<ClaimJobResponse>, ClientError> {
        let mut params = Vec::new();
        if let Some(k) = kind.filter(|s| !s.is_empty()) {
            params.push(format!("kind={}", k));
        }
        if wait_secs > 0 {
            params.push(format!("wait_secs={}", wait_secs.min(25)));
        }
        let url = if params.is_empty() {
            format!("{}/api/arena/internal/v1/jobs/claim", self.base_url)
        } else {
            format!(
                "{}/api/arena/internal/v1/jobs/claim?{}",
                self.base_url,
                params.join("&")
            )
        };
        let resp = self
            .auth_req(self.agent.post(&url), None)
            .call()
            .map_err(Self::map_err)?;
        if resp.status() == 204 {
            return Ok(None);
        }
        let job: ClaimJobResponse = resp
            .into_json()
            .map_err(|e| ClientError::Transport(format!("parse claim json: {}", e)))?;
        Ok(Some(job))
    }

    pub fn heartbeat(&self, job_id: i64, lease_token: &str) -> Result<HeartbeatResponse, ClientError> {
        let url = format!(
            "{}/api/arena/internal/v1/jobs/{}/heartbeat",
            self.base_url, job_id
        );
        let resp = self
            .auth_req(self.agent.post(&url), Some(lease_token))
            .call()
            .map_err(Self::map_err)?;
        resp.into_json()
            .map_err(|e| ClientError::Transport(format!("parse heartbeat json: {}", e)))
    }

    pub fn fetch_wasm(
        &self,
        job_id: i64,
        lease_token: &str,
        bot_id: i64,
    ) -> Result<(Vec<u8>, Option<String>), ClientError> {
        let url = format!(
            "{}/api/arena/internal/v1/bots/{}/wasm?job_id={}",
            self.base_url, bot_id, job_id
        );
        let resp = self
            .auth_req(self.agent.get(&url), Some(lease_token))
            .call()
            .map_err(Self::map_err)?;
        let header_sha = resp.header("x-wasm-sha256").map(|s| s.to_string());
        let mut buf = Vec::new();
        resp.into_reader()
            .take((MAX_WASM_ARTIFACT_BYTES as u64).saturating_add(1))
            .read_to_end(&mut buf)
            .map_err(|e| ClientError::Transport(format!("read wasm body: {}", e)))?;
        if buf.len() > MAX_WASM_ARTIFACT_BYTES {
            return Err(ClientError::Transport("wasm download exceeded 4 MiB".to_string()));
        }
        Ok((buf, header_sha))
    }

    pub fn submit_validation(
        &self,
        job_id: i64,
        lease_token: &str,
        req: &SubmitValidationRequest,
    ) -> Result<(), ClientError> {
        let url = format!(
            "{}/api/arena/internal/v1/jobs/{}/validation",
            self.base_url, job_id
        );
        self.auth_req(self.agent.post(&url), Some(lease_token))
            .send_json(req)
            .map_err(Self::map_err)?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn put_chunk(
        &self,
        job_id: i64,
        lease_token: &str,
        game_index: usize,
        chunk_index: usize,
        start_year: u32,
        end_year: u32,
        battle_years: &[u32],
        data_zst: &[u8],
    ) -> Result<(), ClientError> {
        let by_csv = battle_years
            .iter()
            .map(|y| y.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let url = if by_csv.is_empty() {
            format!(
                "{}/api/arena/internal/v1/jobs/{}/games/{}/chunks/{}?start_year={}&end_year={}",
                self.base_url, job_id, game_index, chunk_index, start_year, end_year
            )
        } else {
            format!(
                "{}/api/arena/internal/v1/jobs/{}/games/{}/chunks/{}?start_year={}&end_year={}&battle_years={}",
                self.base_url, job_id, game_index, chunk_index, start_year, end_year, by_csv
            )
        };
        self.auth_req(self.agent.put(&url), Some(lease_token))
            .set("Content-Type", "application/zstd")
            .send_bytes(data_zst)
            .map_err(Self::map_err)?;
        Ok(())
    }

    pub fn submit_game_result(
        &self,
        job_id: i64,
        lease_token: &str,
        game_index: usize,
        req: &SubmitGameResultRequest,
    ) -> Result<(), ClientError> {
        let url = format!(
            "{}/api/arena/internal/v1/jobs/{}/games/{}/result",
            self.base_url, job_id, game_index
        );
        self.auth_req(self.agent.post(&url), Some(lease_token))
            .send_json(req)
            .map_err(Self::map_err)?;
        Ok(())
    }

    pub fn complete_job(&self, job_id: i64, lease_token: &str) -> Result<(), ClientError> {
        let url = format!(
            "{}/api/arena/internal/v1/jobs/{}/complete",
            self.base_url, job_id
        );
        self.auth_req(self.agent.post(&url), Some(lease_token))
            .call()
            .map_err(Self::map_err)?;
        Ok(())
    }

    pub fn submit_human_turn(
        &self,
        job_id: i64,
        lease_token: &str,
        req: &SubmitHumanTurnRequest,
    ) -> Result<(), ClientError> {
        let url = format!(
            "{}/api/arena/internal/v1/jobs/{}/human-turn",
            self.base_url, job_id
        );
        self.auth_req(self.agent.post(&url), Some(lease_token))
            .send_json(req)
            .map_err(Self::map_err)?;
        Ok(())
    }

    pub fn fail_job(
        &self,
        job_id: i64,
        lease_token: &str,
        code: WorkerFailCode,
        retryable: bool,
    ) -> Result<(), ClientError> {
        let url = format!("{}/api/arena/internal/v1/jobs/{}/fail", self.base_url, job_id);
        let _ = self
            .auth_req(self.agent.post(&url), Some(lease_token))
            .send_json(&FailJobRequest { code, retryable });
        Ok(())
    }
}
