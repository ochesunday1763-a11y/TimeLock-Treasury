use soroban_sdk::{contracttype, contracterror, Address, Vec};

// ---------------------------------------------------------------------------
// Storage keys
// ---------------------------------------------------------------------------

/// Every storage key used by the contract.
///
/// - `Config` and `ProposalCount` live in Instance storage: they are small,
///   accessed on nearly every call, and should expire with the contract.
/// - `Proposal(id)` lives in Persistent storage: proposals must outlast
///   individual ledger windows and are queried long after creation.
#[derive(Clone)]
#[contracttype]
pub enum DataKey {
    Config,
    ProposalCount,
    Proposal(u32),
}

// ---------------------------------------------------------------------------
// Core types
// ---------------------------------------------------------------------------

#[derive(Clone)]
#[contracttype]
pub struct Config {
    pub signers: Vec<Address>,
    pub threshold: u32,
    /// Seconds that must pass after the threshold is first reached before
    /// `execute` is allowed. Zero means execution is immediate once threshold
    /// is met.
    pub delay: u64,
}

#[derive(Clone)]
#[contracttype]
pub struct Proposal {
    pub token: Address,
    pub to: Address,
    pub amount: i128,
    /// Addresses that have approved this proposal.
    pub approvals: Vec<Address>,
    /// Ledger timestamp at which approvals first reached the threshold.
    /// `None` until that moment; set once and never changed.
    pub threshold_ts: Option<u64>,
    pub executed: bool,
    pub cancelled: bool,
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

#[contracterror]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Error {
    AlreadyInitialized = 1,
    NotInitialized     = 2,
    InvalidThreshold   = 3,
    DuplicateSigner    = 4,
    NotSigner          = 5,
    ProposalNotFound   = 6,
    AlreadyApproved    = 7,
    NotApproved        = 8,
    AlreadyExecuted    = 9,
    AlreadyCancelled   = 10,
    TimelockNotElapsed = 11,
    BelowThreshold     = 12,
    InvalidAmount      = 13,
}
