#!/usr/bin/env bash
# Runs the send and collection tests against a real Anvil chain (tests/anvil_send.rs,
# tests/anvil_sweep.rs). Each test starts its
# own Anvil and compiles the test tokens (tests/contracts/Tokens.sol) with solc.
#
#   tests/anvil-send.sh [extra cargo test arguments, e.g. a test name]
#
# Needs Foundry's `anvil` (https://getfoundry.sh; ~/.foundry/bin is searched) and `solc` 0.9.0.
# Fails, rather than skips, when either is missing.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.foundry/bin:$PATH"
for tool in "${PAYROOF_ANVIL:-anvil}" "${PAYROOF_SOLC:-solc}"; do
  command -v "$tool" >/dev/null || { echo "missing tool: $tool" >&2; exit 1; }
done
PAYROOF_WALLET_LOCAL_DEVELOPMENT=1 exec cargo test --locked --features ffi,local-development \
  --test anvil_send --test anvil_sweep "$@" -- --test-threads=4
