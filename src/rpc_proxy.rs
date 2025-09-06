use axum::{Json, Router, extract::{Path, Request}, http::StatusCode, response::Response, routing::{any, get}};
use clap::Parser;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Arc;
use tokio::process::Command;
use tokio::sync::{RwLock, Semaphore};
use tokio::time::{Duration, timeout, interval};
use axum::body::Body;
use tower_http::cors::{Any, CorsLayer};

#[derive(Parser)]
#[command(name = "rpc-proxy")]
#[command(about = "HTTP server to manage RPC proxy instances")]
struct Args {
    /// Port to bind the HTTP server to
    #[arg(short, long, default_value = "8080")]
    port: u16,

    /// Host to bind the HTTP server to
    #[arg(short = 'H', long, default_value = "127.0.0.1")]
    host: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct InstanceInfo {
    chain_id: u64,
    proxy_url: String,
    status: InstanceStatus,
    started_at: chrono::DateTime<chrono::Utc>,
    config_path: String,
    last_request_time: chrono::DateTime<chrono::Utc>,
    child_process: Option<u32>, // Store PID for process management
}

#[derive(Debug, Clone, Serialize, Deserialize)]
enum InstanceStatus {
    Starting,
    Running,
    Failed(String),
}



type InstanceMap = Arc<RwLock<HashMap<u64, InstanceInfo>>>;

#[derive(Clone)]
struct AppState {
    instances: InstanceMap,
    startup_semaphore: Arc<Semaphore>, // Limit concurrent instance startups
}

async fn start_rpc_proxy_instance(
    chain_id: u64,
    state: AppState,
) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
    let config_path = format!("data/chains/{}/config.toml", chain_id);

    // Check if config exists
    if !std::path::Path::new(&config_path).exists() {
        return Err(format!(
            "Config file not found for chain {}: {}",
            chain_id, config_path
        )
        .into());
    }

    // Parse config to get proxy address
    let config_content = std::fs::read_to_string(&config_path)?;
    let proxy_address = config_content
        .lines()
        .find(|line| line.starts_with("address = "))
        .and_then(|line| line.split('"').nth(1))
        .unwrap_or("127.0.0.1:11453");

    let proxy_url = format!("http://{}", proxy_address);

    // Check if instance is already running
    {
        let instances_read = state.instances.read().await;
        if let Some(instance) = instances_read.get(&chain_id) {
            if matches!(instance.status, InstanceStatus::Running) {
                return Ok(proxy_url);
            }
        }
    }

    // Acquire semaphore permit to limit concurrent startups
    let _permit = state
        .startup_semaphore
        .acquire()
        .await
        .map_err(|_| "Failed to acquire startup permit")?;

    // Double-check after acquiring permit (another request might have started it)
    {
        let instances_read = state.instances.read().await;
        if let Some(instance) = instances_read.get(&chain_id) {
            if matches!(instance.status, InstanceStatus::Running) {
                return Ok(proxy_url);
            }
        }
    }

    // Mark as starting
    {
        let mut instances_write = state.instances.write().await;
        instances_write.insert(
            chain_id,
            InstanceInfo {
                chain_id,
                proxy_url: proxy_url.clone(),
                status: InstanceStatus::Starting,
                started_at: chrono::Utc::now(),
                config_path: config_path.clone(),
                last_request_time: chrono::Utc::now(),
                child_process: None,
            },
        );
    }

    // Parse config to get proxy address
    let config_content = std::fs::read_to_string(&config_path)?;
    let proxy_address = config_content
        .lines()
        .find(|line| line.starts_with("address = "))
        .and_then(|line| line.split('"').nth(1))
        .unwrap_or("127.0.0.1:11453");

    let proxy_url = format!("http://{}", proxy_address);

    println!(
        "Starting RPC proxy for chain {} with config: {}",
        chain_id, config_path
    );

    // Spawn RPC proxy process
    let debug_mode = std::env::var("DEBUG").unwrap_or_default() == "1";

    // Use locally built blutgang binary
    let rpc_proxy_path = if cfg!(debug_assertions) {
        "target/debug/blutgang"
    } else {
        // Check if we're using maxperf profile
        let profile = std::env::var("PROFILE").unwrap_or_else(|_| "release".to_string());
        if profile == "maxperf" {
            "target/maxperf/blutgang"
        } else {
            "target/release/blutgang"
        }
    };

    // Fallback to system PATH if local binary doesn't exist
    let rpc_proxy_path = if std::path::Path::new(rpc_proxy_path).exists() {
        rpc_proxy_path
    } else {
        println!("Local blutgang binary not found, falling back to system PATH");
        "blutgang"
    };

    let mut child = Command::new(rpc_proxy_path)
        .arg("-c")
        .arg(&config_path)
        .stdout(if debug_mode {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stderr(if debug_mode {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .spawn()
        .map_err(|e| format!("Failed to start RPC proxy: {}", e))?;

    let child_pid = child.id();

    // Handle logging if DEBUG=1
    if debug_mode {
        if let Some(stdout) = child.stdout.take() {
            let chain_id_clone = chain_id;
            tokio::spawn(async move {
                use tokio::io::{AsyncBufReadExt, BufReader};
                let stdout_reader = BufReader::new(stdout);
                let mut lines = stdout_reader.lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    println!("[RPC-PROXY {} STDOUT] {}", chain_id_clone, line);
                }
            });
        }

        if let Some(stderr) = child.stderr.take() {
            let chain_id_clone = chain_id;
            tokio::spawn(async move {
                use tokio::io::{AsyncBufReadExt, BufReader};
                let stderr_reader = BufReader::new(stderr);
                let mut lines = stderr_reader.lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    eprintln!("[RPC-PROXY {} STDERR] {}", chain_id_clone, line);
                }
            });
        }
    }

    // Test connection to proxy with timeout
    let client = reqwest::Client::new();
    let mut retries = 0;
    const MAX_RETRIES: u32 = 20;
    let mut delay = Duration::from_millis(500);

    while retries < MAX_RETRIES {
        // Test with a simple HTTP request to the proxy
        match timeout(Duration::from_secs(5), client.get(&proxy_url).send()).await {
            Ok(Ok(response)) if response.status().is_success() => {
                // Update instance status to running
                {
                    let mut instances_write = state.instances.write().await;
                    if let Some(instance) = instances_write.get_mut(&chain_id) {
                        instance.status = InstanceStatus::Running;
                        instance.child_process = child_pid;
                    }
                }
                println!(
                    "Successfully started RPC proxy for chain {} at {}",
                    chain_id, proxy_url
                );
                return Ok(proxy_url);
            }
            Ok(Ok(response)) => {
                println!(
                    "Proxy returned status {} for chain {}",
                    response.status(),
                    chain_id
                );
            }
            Ok(Err(e)) => {
                println!(
                    "Connection attempt {} failed for chain {}: {}",
                    retries + 1,
                    chain_id,
                    e
                );
            }
            Err(_) => {
                println!(
                    "Connection attempt {} timed out for chain {}",
                    retries + 1,
                    chain_id
                );
            }
        }

        retries += 1;
        if retries < MAX_RETRIES {
            tokio::time::sleep(delay).await;
            delay = delay.saturating_mul(2);
        }
    }

    // Mark as failed
    {
        let mut instances_write = state.instances.write().await;
        if let Some(instance) = instances_write.get_mut(&chain_id) {
            instance.status = InstanceStatus::Failed("Failed to connect after retries".to_string());
        }
    }

    // Kill the child process if connection fails
    let _ = child.kill();
    Err(format!(
        "Failed to connect to RPC proxy after {} attempts",
        MAX_RETRIES
    )
    .into())
}

async fn proxy_handler(
    Path(chain_id): Path<u64>,
    axum::extract::State(state): axum::extract::State<AppState>,
    request: Request,
) -> Result<Response, StatusCode> {
    // Start instance if needed
    let proxy_url = match start_rpc_proxy_instance(chain_id, state.clone()).await {
        Ok(url) => url,
        Err(e) => {
            eprintln!("Failed to start RPC proxy for chain {}: {}", chain_id, e);
            return Err(StatusCode::INTERNAL_SERVER_ERROR);
        }
    };

    // Update last request time
    {
        let mut instances_write = state.instances.write().await;
        if let Some(instance) = instances_write.get_mut(&chain_id) {
            instance.last_request_time = chrono::Utc::now();
        }
    }

    // Forward the request to the RPC proxy
    let client = reqwest::Client::new();

    // Extract method, URI, headers, and body from the incoming request
    let method = request.method().clone();
    let uri = request.uri().clone();
    let headers = request.headers().clone();
    let body = request.into_body();

    // Convert axum body to bytes
    let body_bytes = match axum::body::to_bytes(body, usize::MAX).await {
        Ok(bytes) => bytes,
        Err(_) => return Err(StatusCode::BAD_REQUEST),
    };

    // Build the proxy request
    let mut proxy_request = client.request(method, format!("{}{}", proxy_url, uri.path()));

    // Copy headers (skip host header as it will be set automatically)
    for (key, value) in headers.iter() {
        if key != "host" {
            proxy_request = proxy_request.header(key, value);
        }
    }

    // Set the body
    proxy_request = proxy_request.body(body_bytes);

    // Send the request
    match proxy_request.send().await {
        Ok(response) => {
            // Convert reqwest response to axum response
            let status = response.status();
            let headers = response.headers().clone();

            match response.bytes().await {
                Ok(body_bytes) => {
                    let mut axum_response = Response::builder().status(status);

                    // Copy response headers
                    for (key, value) in headers.iter() {
                        axum_response = axum_response.header(key, value);
                    }

                    Ok(axum_response.body(Body::from(body_bytes)).unwrap())
                }
                Err(_) => Err(StatusCode::INTERNAL_SERVER_ERROR),
            }
        }
        Err(e) => {
            eprintln!("Proxy request failed for chain {}: {}", chain_id, e);
            Err(StatusCode::BAD_GATEWAY)
        }
    }
}

async fn root_handler() -> axum::response::Html<&'static str> {
    axum::response::Html(r#"<!DOCTYPE html>
<html lang="en">
<head>
    <meta charset="UTF-8">
    <meta name="viewport" content="width=device-width, initial-scale=1.0">
    <title>RPC Proxy - EVM RPC Manager</title>
    <style>
        body {
            font-family: 'Courier New', Consolas, 'Liberation Mono', Menlo, monospace;
            max-width: 900px;
            margin: 0 auto;
            padding: 20px;
            line-height: 1.5;
            color: #e0e0e0;
            background: #0d1117;
        }
        .header {
            text-align: center;
            margin-bottom: 40px;
            border-bottom: 1px solid #30363d;
            padding-bottom: 20px;
        }
        .header h1 {
            color: #58a6ff;
            margin: 0;
            font-size: 2.5em;
        }
        .header p {
            color: #8b949e;
            margin: 10px 0 0 0;
            font-size: 1.1em;
        }
        .endpoint {
            background: #161b22;
            padding: 20px;
            margin: 20px 0;
            border-radius: 6px;
            border-left: 3px solid #58a6ff;
            border: 1px solid #30363d;
        }
        .method {
            font-weight: bold;
            color: #58a6ff;
            font-family: inherit;
            font-size: 1.1em;
        }
        .warning {
            background: #bb800926;
            border: 1px solid #d29922;
            color: #d29922;
            padding: 15px;
            border-radius: 6px;
            margin: 20px 0;
        }
        .example {
            background: #0d1117;
            border: 1px solid #30363d;
            padding: 15px;
            border-radius: 4px;
            font-family: inherit;
            margin: 10px 0;
            color: #e0e0e0;
            overflow-x: auto;
        }
        h2 {
            color: #58a6ff;
            border-bottom: 1px solid #30363d;
            padding-bottom: 8px;
            margin-top: 40px;
            font-size: 1.5em;
        }
        h3 {
            color: #f85149;
            margin: 20px 0 10px 0;
            font-size: 1.2em;
        }
        p {
            margin: 15px 0;
            color: #c9d1d9;
        }
        code {
            background: #161b22;
            padding: 2px 6px;
            border-radius: 3px;
            font-family: inherit;
            color: #79c0ff;
        }
        a {
            color: #58a6ff;
            text-decoration: none;
        }
        a:hover {
            text-decoration: underline;
        }
    </style>
</head>
<body>
    <div class="header">
        <h1>RPC Proxy</h1>
        <p>A high-performance EVM RPC proxy manager that automatically starts and stops RPC proxy instances on-demand.</p>
    </div>

    <div class="warning">
        <strong>Note:</strong> If a chain is not currently running, it may take 1-2 minutes to start up. Chains are automatically stopped after 30 minutes of inactivity to conserve resources.
    </div>

    <h2>RPC Proxying</h2>

    <div class="endpoint">
        <div class="method">POST /rpc/{chain_id}</div>
        <p>Forward RPC requests to the specified EVM chain. The proxy instance will be started automatically if not running.</p>

        <h3>Example:</h3>
        <div class="example">
curl -X POST https://rpc.0xjimmy.xyz/rpc/1 \<br>
  -H "Content-Type: application/json" \<br>
  -d '{"jsonrpc":"2.0","method":"eth_blockNumber","params":[],"id":1}'
        </div>

        <h3>Response:</h3>
        <div class="example">
{<br>
  "jsonrpc": "2.0",<br>
  "id": 1,<br>
  "result": "0x1234567"<br>
}
        </div>
    </div>

    <h2>Status Endpoints</h2>

    <div class="endpoint">
        <div class="method">GET /rpc/{chain_id}/status</div>
        <p>Get status information for a specific chain instance.</p>

        <h3>Example:</h3>
        <div class="example">curl https://rpc.0xjimmy.xyz/rpc/1/status</div>
    </div>

    <div class="endpoint">
        <div class="method">GET /status</div>
        <p>Get status of all running RPC proxy instances.</p>

        <h3>Example:</h3>
        <div class="example">curl https://rpc.0xjimmy.xyz/status</div>
    </div>

    <div class="endpoint">
        <div class="method">GET /status/{chain_id}</div>
        <p>Get status of a specific chain instance (same as /rpc/{chain_id}/status).</p>

        <h3>Example:</h3>
        <div class="example">curl https://rpc.0xjimmy.xyz/status/1</div>
    </div>

    <div class="endpoint">
        <div class="method">GET /health</div>
        <p>Basic health check endpoint.</p>

        <h3>Example:</h3>
        <div class="example">curl https://rpc.0xjimmy.xyz/health</div>
    </div>

    <h2>Supported Chains</h2>
    <p>The proxy supports all chains with configuration files in <code>data/chains/{chain_id}/config.toml</code>. Each chain needs a configuration directory and TOML file with RPC endpoint settings.</p>
</body>
</html>"#)
}

async fn health_handler() -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "status": "healthy",
        "service": "rpc-proxy",
        "timestamp": chrono::Utc::now().to_rfc3339()
    }))
}

async fn status_handler(
    axum::extract::State(state): axum::extract::State<AppState>,
) -> Json<serde_json::Value> {
    let instances_read = state.instances.read().await;
    let mut status_map = serde_json::Map::new();

    for (chain_id, instance) in instances_read.iter() {
        let status_str = match &instance.status {
            InstanceStatus::Starting => "starting",
            InstanceStatus::Running => "running",
            InstanceStatus::Failed(msg) => &format!("failed: {}", msg),
        };

        status_map.insert(
            chain_id.to_string(),
            serde_json::json!({
                "rpc_endpoint": format!("/rpc/{}", chain_id),
                "status": status_str,
                "started_at": instance.started_at.to_rfc3339(),
                "config_path": instance.config_path
            }),
        );
    }

    Json(serde_json::json!({
        "instances": status_map,
        "total_instances": instances_read.len(),
        "available_startup_slots": state.startup_semaphore.available_permits()
    }))
}

async fn chain_status_handler(
    Path(chain_id): Path<u64>,
    axum::extract::State(state): axum::extract::State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let instances_read = state.instances.read().await;

    if let Some(instance) = instances_read.get(&chain_id) {
        let status_str = match &instance.status {
            InstanceStatus::Starting => "starting",
            InstanceStatus::Running => "running",
            InstanceStatus::Failed(msg) => &format!("failed: {}", msg),
        };

        Ok(Json(serde_json::json!({
            "chain_id": instance.chain_id,
            "rpc_endpoint": format!("/rpc/{}", instance.chain_id),
            "status": status_str,
            "started_at": instance.started_at.to_rfc3339(),
            "config_path": instance.config_path,
            "uptime_seconds": (chrono::Utc::now() - instance.started_at).num_seconds(),
            "last_request_time": instance.last_request_time.to_rfc3339(),
            "idle_seconds": (chrono::Utc::now() - instance.last_request_time).num_seconds()
        })))
    } else {
        Err(StatusCode::NOT_FOUND)
    }
}

async fn rpc_status_handler(
    Path(chain_id): Path<u64>,
    axum::extract::State(state): axum::extract::State<AppState>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    // This is the same as chain_status_handler but under /rpc/{chain_id}/status path
    chain_status_handler(Path(chain_id), axum::extract::State(state)).await
}

async fn cleanup_idle_instances(state: AppState) {
    let mut interval = interval(Duration::from_secs(60)); // Check every minute

    loop {
        interval.tick().await;

        let mut instances_to_remove = Vec::new();
        let now = chrono::Utc::now();

        {
            let instances_read = state.instances.read().await;
            for (chain_id, instance) in instances_read.iter() {
                if matches!(instance.status, InstanceStatus::Running) {
                    let idle_duration = now - instance.last_request_time;
                    if idle_duration.num_minutes() >= 30 {
                        instances_to_remove.push(*chain_id);
                    }
                }
            }
        }

        for chain_id in instances_to_remove {
            let mut instances_write = state.instances.write().await;
            if let Some(instance) = instances_write.remove(&chain_id) {
                // Kill the process if we have the PID
                if let Some(pid) = instance.child_process {
                    let _ = tokio::process::Command::new("kill")
                        .arg(pid.to_string())
                        .status()
                        .await;
                }
                println!("Stopped idle RPC proxy instance for chain {} (idle for {} minutes)",
                    chain_id, (now - instance.last_request_time).num_minutes());
            }
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();

    println!("Starting RPC proxy on {}:{}", args.host, args.port);

    // Configure multi-threading: limit concurrent RPC proxy startups to prevent resource exhaustion
    let max_concurrent_startups = std::env::var("MAX_CONCURRENT_STARTUPS")
        .unwrap_or_else(|_| "3".to_string())
        .parse::<usize>()
        .unwrap_or(3);

    println!(
        "Max concurrent RPC proxy startups: {}",
        max_concurrent_startups
    );

    let state = AppState {
        instances: Arc::new(RwLock::new(HashMap::new())),
        startup_semaphore: Arc::new(Semaphore::new(max_concurrent_startups)),
    };

    // Start the cleanup task for idle instances
    let cleanup_state = state.clone();
    tokio::spawn(async move {
        cleanup_idle_instances(cleanup_state).await;
    });

    let cors_layer = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    let app = Router::new()
        .route("/", get(root_handler))
        .route("/rpc/:chain_id", any(proxy_handler))
        .route("/rpc/:chain_id/status", get(rpc_status_handler))
        .route("/health", get(health_handler))
        .route("/status", get(status_handler))
        .route("/status/:chain_id", get(chain_status_handler))
        .layer(cors_layer)
        .with_state(state.clone());

    let addr: std::net::SocketAddr = format!("{}:{}", args.host, args.port).parse()?;
    println!("RPC proxy listening on http://{}", addr);

    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app).await?;

    Ok(())
}