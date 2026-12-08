# TimeLock Treasury

A multi-sig vault with an optional timelock, implemented as a Soroban smart contract on Stellar.

## Features

- **Multi-sig**: N-of-M approval threshold to authorize a withdrawal.
- **Timelock**: configurable delay (in seconds) between threshold being reached and execution.
- **Any token**: accepts any Stellar token (SEP-41 / Classic asset).
- **Proposal lifecycle**: propose → approve / revoke → execute or cancel.
- **Custom errors**: no panics; all expected failures return a typed `Error`.
- **Events**: emitted on every state change.

---

## Project layout

```
TimeLock-Treasury/
├── Cargo.toml                          ← workspace
└── contracts/
    └── timelock_treasury/
        ├── Cargo.toml
        └── src/
            ├── lib.rs      ← contract logic
            ├── types.rs    ← DataKey, Config, Proposal, Error
            └── test.rs     ← unit tests
```

---

## Build

```bash
# Install Rust + Wasm target (once)
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
rustup target add wasm32-unknown-unknown

# Build (native, for tests)
cargo build

# Build Wasm artifact
cargo build --release --target wasm32-unknown-unknown

# Optimised artifact location
# target/wasm32-unknown-unknown/release/timelock_treasury.wasm
```

---

## Tests

```bash
cargo test
```

The suite covers:

| # | Scenario |
|---|---|
| 1 | Happy path: propose → approve → timelock elapses → execute |
| 2 | Below-threshold execution fails |
| 3 | Timelock not elapsed fails |
| 4 | Double approve fails |
| 5 | Non-signer cannot propose or approve |
| 6 | Double execute fails |
| 7 | Revoke drops below threshold, execute then fails |
| 8 | Cancel prevents execution; double cancel fails |
| 9 | Duplicate signers rejected at initialize |
| 10 | Second initialization rejected |
| 11 | Zero / above-count threshold rejected |
| 12 | Real auth check on execute (no mock_all_auths) |

---

## Deploy to Testnet

### Prerequisites

```bash
# Install Stellar CLI
cargo install --locked stellar-cli --features opt

# Generate or import an identity
stellar keys generate --global alice --network testnet
stellar keys generate --global bob   --network testnet
stellar keys generate --global carol --network testnet

# Fund via Friendbot
stellar keys fund alice --network testnet
stellar keys fund bob   --network testnet
stellar keys fund carol --network testnet
```

### Deploy

```bash
stellar contract deploy \
  --wasm target/wasm32-unknown-unknown/release/timelock_treasury.wasm \
  --source alice \
  --network testnet
# Prints: CONTRACT_ID
export CONTRACT=<CONTRACT_ID>
```

### Initialize (2-of-3, 60 second delay)

```bash
stellar contract invoke \
  --id $CONTRACT \
  --source alice \
  --network testnet \
  -- initialize \
  --signers "[\"$(stellar keys address alice)\",\"$(stellar keys address bob)\",\"$(stellar keys address carol)\"]" \
  --threshold 2 \
  --delay_seconds 60
```

### Deposit

```bash
# TOKEN is the contract address of any SEP-41 token (e.g. USDC on testnet)
export TOKEN=<TOKEN_CONTRACT_ID>

stellar contract invoke \
  --id $CONTRACT \
  --source alice \
  --network testnet \
  -- deposit \
  --from "$(stellar keys address alice)" \
  --token $TOKEN \
  --amount 1000
```

### Propose

```bash
stellar contract invoke \
  --id $CONTRACT \
  --source alice \
  --network testnet \
  -- propose \
  --proposer "$(stellar keys address alice)" \
  --token $TOKEN \
  --to "$(stellar keys address carol)" \
  --amount 500
# Prints: proposal_id (e.g. 0)
export PID=0
```

### Approve

```bash
stellar contract invoke \
  --id $CONTRACT \
  --source bob \
  --network testnet \
  -- approve \
  --signer "$(stellar keys address bob)" \
  --proposal_id $PID
```

### Execute (after delay has elapsed)

```bash
stellar contract invoke \
  --id $CONTRACT \
  --source alice \
  --network testnet \
  -- execute \
  --caller "$(stellar keys address alice)" \
  --proposal_id $PID
```

### Other invoke examples

```bash
# Revoke an approval
stellar contract invoke --id $CONTRACT --source bob --network testnet \
  -- revoke --signer "$(stellar keys address bob)" --proposal_id $PID

# Cancel a proposal
stellar contract invoke --id $CONTRACT --source alice --network testnet \
  -- cancel --signer "$(stellar keys address alice)" --proposal_id $PID

# Read proposal state
stellar contract invoke --id $CONTRACT --network testnet \
  -- get_proposal --proposal_id $PID

# Check vault balance for a token
stellar contract invoke --id $CONTRACT --network testnet \
  -- get_balance --token $TOKEN
```

---

## Security risks to double-check

### 1. Reentrancy

The contract follows checks-effects-interactions strictly: `proposal.executed = true`
is written to storage **before** the token `transfer` call. If the token contract
somehow called back into this contract (unusual on Stellar but not impossible with
a malicious SAC wrapper), the proposal would already be marked executed and the
second call would return `AlreadyExecuted`.

**Action**: confirm that every token you deposit is a standard SEP-41 contract
with no custom callback hooks.

### 2. Integer overflow

`overflow-checks = true` is set in `[profile.release]`, so overflow on `i128`/`u32`
arithmetic panics (aborts the transaction) rather than wrapping silently.
Amounts are validated to be `> 0` at deposit and propose time.

**Action**: verify that the token's own `transfer` does not silently truncate
large `i128` values and that your amounts stay within the token's supply bounds.

### 3. Signer-set changes

There is no `add_signer` / `remove_signer` function. The signer set is fixed at
initialization. This is intentional: changing the signer set post-deploy would
require its own multi-sig governance, which is out of scope here.

**Action**: if you need a rotating signer set, deploy a new contract instance and
migrate funds via the existing proposal mechanism. Never deploy with a signer key
you do not fully control.

### 4. Proposal spam

Any signer can call `propose()` an unlimited number of times. Each proposal
allocates a new persistent storage entry. On a live deployment this could inflate
storage costs (ledger rent) for the contract.

**Action**: consider adding a maximum open-proposal cap (e.g. reject `propose` if
more than N unexecuted, uncancelled proposals exist) or a minimum deposit bond
per proposal that is returned on execution or cancel.

### 5. Timelock reset on revoke

When a signer revokes, if the approval count drops below threshold, `threshold_ts`
is cleared. A subsequent `approve` from that signer (or a new signer) starts a
fresh timelock window. This is intentional — partial approval should not preserve
a stale timer — but it means a malicious signer could repeatedly approve and revoke
to delay execution indefinitely.

**Action**: if you have an adversarial signer model, consider making `threshold_ts`
immutable once set (i.e. do not clear it on revoke). This trades the spam vector
for the alternative risk of an elapsed timelock on a proposal that lost quorum.
