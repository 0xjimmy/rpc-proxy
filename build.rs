use std::collections::HashMap;
use std::fs;
use std::path::Path;

#[derive(serde::Deserialize)]
struct RpcEntry {
    url: String,
}

#[derive(serde::Deserialize)]
struct ChainlistEntry {
    chainId: u64,
    rpc: Vec<RpcEntry>,
}

fn main() {
    println!("cargo:rerun-if-changed=config.toml");
    println!("cargo:rerun-if-changed=blutgang/");

    // Build RPC proxy locally
    build_rpc_proxy();

    // Create data directory
    let data_dir = Path::new("data/chains");
    fs::create_dir_all(data_dir).expect("Failed to create data directory");

    // Download RPCs from chainlist.org
    let client = reqwest::blocking::Client::new();
    let response = client
        .get("https://chainlist.org/rpcs.json")
        .send()
        .expect("Failed to download RPCs from chainlist.org");

    let entries: Vec<ChainlistEntry> = response
        .json()
        .expect("Failed to parse RPCs JSON");

    // Group RPCs by chain ID
    let mut chain_rpcs: HashMap<u64, Vec<RpcEntry>> = HashMap::new();
    for entry in entries {
        if !entry.rpc.is_empty() {
            chain_rpcs.entry(entry.chainId).or_insert(vec![]).extend(entry.rpc);
        }
    }

    // Read template config
    let template = fs::read_to_string("config.toml")
        .expect("Failed to read config.toml template");

    let chain_count = chain_rpcs.len();

    // Generate configs for each chain with improved rate limiting
    for (chain_id, rpcs) in chain_rpcs {
        if rpcs.is_empty() {
            continue;
        }

        let chain_dir = data_dir.join(chain_id.to_string());
        fs::create_dir_all(&chain_dir).expect("Failed to create chain directory");

        // Generate RPC sections with varied rate limits for better load distribution
        let mut rpc_sections = String::new();
        let max_rpcs = 50.min(rpcs.len());

        // Define different rate limit tiers for better load balancing
        let rate_limit_tiers = [
            (50, 30),   // Conservative tier for public/free endpoints
            (100, 60),  // Moderate tier for semi-public endpoints
            (200, 120), // Standard tier for most endpoints
            (300, 180), // High tier for premium endpoints
        ];

        for i in 0..max_rpcs {
            let rpc = &rpcs[i];
            let mut rpc_config = format!("\n[rpc{}]", i + 1);
            rpc_config.push_str(&format!("\nurl = \"{}\"", rpc.url));

            // Use varied rate limits based on RPC index for better load distribution
            let tier_index = i % rate_limit_tiers.len();
            let (max_consecutive, max_per_second) = rate_limit_tiers[tier_index];

            rpc_config.push_str(&format!("\nmax_consecutive = {}\nmax_per_second = {}", max_consecutive, max_per_second));
            rpc_sections.push_str(&rpc_config);
        }

        // Set expected block time based on chain (milliseconds)
        let expected_block_time = match chain_id {
            1 => 12000,  // Ethereum mainnet ~12s
            8453 => 200,  // Base ~2s
            137 => 2000,  // Polygon ~2s
            56 => 3000,   // BSC ~3s
            43114 => 2000, // Avalanche ~2s
            42161 => 300,  // Arbitrum ~0.3s
            10 => 2000,    // Optimism ~2s
            _ => 3000,     // Default ~3s
        };

        // Replace template placeholders with optimized settings for better load balancing
        let config = template
            .replace("./blutgang-cache-8453", &format!("./blutgang-cache-{}", chain_id))
            .replace("127.0.0.1:11453", &format!("127.0.0.1:{}", 11453 + chain_id % 1000))
            .replace("127.0.0.1:5715", &format!("127.0.0.1:{}", 5715 + chain_id % 1000))
            .replace("max_consecutive = 100", "max_consecutive = 200")  // More conservative global default
            .replace("expected_block_time = 200", &format!("expected_block_time = {}", expected_block_time))
            .replace("header_check = true", "header_check = false")  // More error resistant
            .replace("health_check_ttl = 10000", "health_check_ttl = 45000")  // Less frequent health checks
            .replace("reorg_threshold = 3", "reorg_threshold = 5")  // More tolerant
            .replace("max_retries = 32", "max_retries = 12")  // Fail faster on bad RPCs
            .replace("ma_length = 50", "ma_length = 25")  // Shorter moving average for faster adaptation
            .replace("ttl = 1800", "ttl = 900");  // Shorter cache TTL for more frequent RPC rotation

        // Remove existing RPC sections and add new ones
        let mut in_rpc_section = false;
        let config_without_rpcs = config
            .lines()
            .filter(|line| {
                if line.starts_with("[rpc") {
                    in_rpc_section = true;
                    false
                } else if line.starts_with("[") && in_rpc_section {
                    in_rpc_section = false;
                    true
                } else if in_rpc_section {
                    false
                } else {
                    !line.trim().is_empty()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");

        let final_config = format!("{}\n{}", config_without_rpcs, rpc_sections);

        // Write config file
        let config_path = chain_dir.join("config.toml");
        fs::write(&config_path, final_config)
            .expect("Failed to write config file");

        println!("Generated config for chain {} with {} RPCs", chain_id, max_rpcs);
    }

    println!("Build script completed - generated configs for {} chains", chain_count);
}

fn build_rpc_proxy() {
    use std::process::Command;
    use std::env;

    println!("=== BUILDING RPC PROXY LOCALLY ===");

    // Check if we're building with maxperf profile
    let profile = env::var("PROFILE").unwrap_or_else(|_| "release".to_string());
    let is_maxperf = env::var("CARGO_PROFILE_MAXPERF").is_ok() || profile == "maxperf";

    let build_profile = if is_maxperf { "maxperf" } else { "release" };

    println!("Building RPC proxy with {} profile", build_profile);

    // Build RPC proxy
    let mut args = vec!["build", "--manifest-path", "blutgang/Cargo.toml"];
    if is_maxperf {
        args.extend_from_slice(&["--profile", "maxperf"]);
    } else {
        args.push("--release");
    }

    let status = Command::new("cargo")
        .args(&args)
        .status()
        .expect("Failed to build RPC proxy");

    if !status.success() {
        panic!("Failed to build RPC proxy");
    }

    // Determine source and target paths based on profile
    let (rpc_proxy_binary, target_binary, target_dir) = if is_maxperf {
        // For maxperf, we build RPC proxy with release profile since it might not have maxperf
        (
            "blutgang/target/release/blutgang",
            "target/maxperf/blutgang",
            "target/maxperf"
        )
    } else {
        (
            "blutgang/target/release/blutgang",
            "target/release/blutgang",
            "target/release"
        )
    };

    // Create target directory if it doesn't exist
    fs::create_dir_all(target_dir).expect("Failed to create target directory");

    // Check if source file exists before copying
    if !std::path::Path::new(rpc_proxy_binary).exists() {
        println!("Warning: RPC proxy binary not found at {}, skipping copy", rpc_proxy_binary);
        return;
    }

    match fs::copy(rpc_proxy_binary, target_binary) {
        Ok(_) => println!("RPC proxy binary copied successfully"),
        Err(e) => println!("Warning: Failed to copy RPC proxy binary: {}", e),
    }

    println!("RPC proxy built successfully with {} profile", build_profile);
}