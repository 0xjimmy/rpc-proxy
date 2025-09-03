#!/bin/bash

# Optimized build script for rpc-proxy
# This builds with maximum performance optimizations

set -e

echo "Building rpc-proxy with maximum optimizations..."
echo "This may take several minutes due to LTO optimizations..."

# Build with native CPU optimizations and maxperf profile
RUSTFLAGS='-C target-cpu=native' cargo build --profile maxperf --bin rpc-proxy

echo "Build completed successfully!"
echo ""
echo "To run the optimized binary:"
echo "  ./target/maxperf/rpc-proxy"
echo ""
echo "Or with custom options:"
echo "  ./target/maxperf/rpc-proxy --host 0.0.0.0 --port 3000"