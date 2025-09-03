# RPC Proxy

A high-performance EVM RPC proxy manager that automatically starts and stops RPC proxy instances on-demand.

## Architecture

The RPC Proxy is an HTTP server that provides on-demand RPC proxying for EVM chains:

- **On-demand startup**: Automatically starts RPC proxy instances when first requested
- **Direct proxying**: Forwards RPC requests directly to running RPC proxies
- **Auto-shutdown**: Stops idle proxies after 30 minutes of inactivity
- **Multi-threaded**: Handles concurrent requests with semaphore-based startup limits
- **Health monitoring**: Built-in status and health check endpoints

## Quick Start

### Standard Build
```bash
# Clone with submodules
git clone --recursive https://github.com/0xjimmy/evm-proxy.git
cd evm-proxy

# Start the manager on default port 8080
cargo run --bin rpc-proxy

# Or specify custom host/port
cargo run --bin rpc-proxy -- --host 0.0.0.0 --port 3000
```

### Optimized Build (Recommended for Production)
```bash
# Use the provided build script for maximum performance
./build-optimized.sh

# Or build manually with maximum performance optimizations
RUSTFLAGS='-C target-cpu=native' cargo build --profile maxperf --bin rpc-proxy

# Run the optimized binary
./target/maxperf/rpc-proxy

# Or with custom options
./target/maxperf/rpc-proxy --host 0.0.0.0 --port 3000
```

## Usage

Once running, you can make RPC calls directly to the manager:

```bash
# Make an RPC call to Ethereum mainnet
curl -X POST http://localhost:8080/rpc/1 \
  -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","method":"eth_blockNumber","params":[],"id":1}'

# Check status of a chain
curl http://localhost:8080/rpc/1/status

# Check overall manager status
curl http://localhost:8080/status
```

## Environment Variables

- `MAX_CONCURRENT_STARTUPS`: Maximum concurrent RPC proxy instance startups (default: `3`)
- `DEBUG`: Set to `1` to enable debug logging

## API Endpoints

### RPC Proxying

#### `POST /rpc/{chain_id}`
Forward RPC requests to the specified chain. Automatically starts the RPC proxy instance if not running.

**Example:**
```bash
curl -X POST http://localhost:8080/rpc/1 \
  -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","method":"eth_blockNumber","params":[],"id":1}'
```

**Response:**
```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "result": "0x1234567"
}
```

#### `GET /rpc/{chain_id}/status`
Get status of a specific chain instance.

**Example:**
```bash
curl http://localhost:8080/rpc/1/status
```

**Response:**
```json
{
  "chain_id": 1,
  "proxy_url": "http://127.0.0.1:11454",
  "status": "running",
  "started_at": "2024-01-01T12:00:00Z",
  "config_path": "data/chains/1/config.toml",
  "uptime_seconds": 3600,
  "last_request_time": "2024-01-01T12:30:00Z",
  "idle_seconds": 1800
}
```

### Management Endpoints

#### `GET /health`
Basic health check endpoint.

**Response:**
```json
{
  "status": "healthy",
  "service": "rpc-proxy",
  "timestamp": "2024-01-01T12:00:00Z"
}
```

#### `GET /status`
Get status of all running RPC proxy instances.

**Response:**
```json
{
  "instances": {
    "1": {
      "proxy_url": "http://127.0.0.1:11454",
      "status": "running",
      "started_at": "2024-01-01T12:00:00Z",
      "config_path": "data/chains/1/config.toml"
    }
  },
  "total_instances": 1,
  "available_startup_slots": 2
}
```

#### `GET /status/{chain_id}`
Get status of a specific chain instance (same as `/rpc/{chain_id}/status`).

**Response:**
```json
{
  "chain_id": 1,
  "proxy_url": "http://127.0.0.1:11454",
  "status": "running",
  "started_at": "2024-01-01T12:00:00Z",
  "config_path": "data/chains/1/config.toml",
  "uptime_seconds": 3600,
  "last_request_time": "2024-01-01T12:30:00Z",
  "idle_seconds": 1800
}
```

## Features

### On-Demand Proxying
- **Automatic startup**: First RPC request to a chain starts its RPC proxy instance
- **Direct forwarding**: All HTTP methods, headers, and body are forwarded to RPC proxy
- **Seamless integration**: Works with any Ethereum RPC client or application

### Resource Management
- **Auto-shutdown**: Idle proxies are automatically stopped after 30 minutes
- **Concurrent limits**: Configurable maximum concurrent instance startups
- **Process tracking**: Proper cleanup of RPC proxy processes on shutdown

### Monitoring & Status
- **Real-time status**: Check individual chain status and activity
- **Health checks**: Built-in status and health check endpoints
- **Activity tracking**: Last request time and idle duration for each chain

### Build Optimization
- **Self-contained**: Includes RPC proxy source and builds it locally
- **Maxperf profile**: Highly optimized build with LTO, native CPU instructions
- **No external dependencies**: Doesn't require RPC proxy to be installed system-wide

## Build Profiles

### Standard Release Build
```bash
cargo build --release --bin rpc-proxy
```
- Standard Rust release optimizations
- Good performance for most use cases

### Maximum Performance Build (Recommended)
```bash
RUSTFLAGS='-C target-cpu=native' cargo build --profile maxperf --bin rpc-proxy
```
- **Link Time Optimization (LTO)**: Cross-crate optimizations
- **Native CPU instructions**: Uses CPU-specific optimizations
- **Single codegen unit**: Better optimization opportunities
- **Stripped binary**: Smaller binary size
- **Panic abort**: Slightly better performance

### Debug Build
```bash
cargo build --bin rpc-proxy
```
- Includes debug symbols
- Slower but useful for development

## Supported Chains

The manager supports all chains with configuration files in `data/chains/{chain_id}/config.toml`. Each chain needs:

1. A configuration directory: `data/chains/{chain_id}/`
2. A `config.toml` file with RPC proxy settings
3. Multiple RPC endpoints configured in the TOML file

## Troubleshooting

### RPC Request Issues
- **Connection refused**: Ensure the manager is running and accessible
- **Startup failures**: RPC proxy is built locally - check build output for errors
- **Configuration errors**: Verify chain configuration files exist in `data/chains/{chain_id}/`
- **Build issues**: Ensure submodules are initialized with `git submodule update --init`

### Performance Issues
- **Slow responses**: Check `/status` endpoint for instance health
- **Startup delays**: Adjust `MAX_CONCURRENT_STARTUPS` based on system resources
- **Memory usage**: Monitor for idle instances that should auto-shutdown
- **Build optimization**: Use maxperf profile for production deployments

### Debugging
- Set `DEBUG=1` for detailed logging of RPC proxy startup and proxying
- Check `/status` endpoint for real-time instance information
- Monitor `/health` endpoint for service availability

## Integration Examples

### With Web3.py
```python
import requests

# Direct RPC call through manager
response = requests.post(
    "http://localhost:8080/rpc/1",
    json={
        "jsonrpc": "2.0",
        "method": "eth_blockNumber",
        "params": [],
        "id": 1
    }
)
print(response.json())
```

### With ethers.js
```javascript
const axios = require('axios');

// Configure to use manager as RPC endpoint
const provider = new ethers.providers.JsonRpcProvider({
  url: "http://localhost:8080/rpc/1",
  headers: {
    'Content-Type': 'application/json'
  }
});

// Use like any other provider
const blockNumber = await provider.getBlockNumber();
```
