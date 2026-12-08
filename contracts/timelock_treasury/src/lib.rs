#![no_std]

mod types;

#[cfg(test)]
mod test;

use soroban_sdk::{
    contract, contractevent, contractimpl, token, Address, Env, Vec,
};
use types::{Config, DataKey, Error, Proposal};

// ---------------------------------------------------------------------------
// TTL constants  (in ledgers; Stellar closes ~1 ledger / 5 s)
// ---------------------------------------------------------------------------

/// ~30 days in ledgers at 5 s / ledger.
const PERSISTENT_TTL: u32 = 518_400;
/// ~7 days in ledgers.
const INSTANCE_TTL: u32 = 120_960;

// ---------------------------------------------------------------------------
// Events
//
// SDK 30 requires one struct per event, decorated with #[contractevent].
// `topics` are static discriminators; the struct fields become the data payload.
// ---------------------------------------------------------------------------

#[contractevent(topics = ["treasury", "init"])]
pub struct EventInitialized {
    pub threshold: u32,
    pub delay: u64,
}

#[contractevent(topics = ["treasury", "deposit"])]
pub struct EventDeposit {
    pub from: Address,
    pub token: Address,
    pub amount: i128,
}

#[contractevent(topics = ["treasury", "propose"])]
pub struct EventProposed {
    pub id: u32,
    pub proposer: Address,
    pub token: Address,
    pub to: Address,
    pub amount: i128,
}

#[contractevent(topics = ["treasury", "approve"])]
pub struct EventApproved {
    pub id: u32,
    pub signer: Address,
}

#[contractevent(topics = ["treasury", "revoke"])]
pub struct EventRevoked {
    pub id: u32,
    pub signer: Address,
}

#[contractevent(topics = ["treasury", "execute"])]
pub struct EventExecuted {
    pub id: u32,
    pub caller: Address,
    pub to: Address,
    pub amount: i128,
}

#[contractevent(topics = ["treasury", "cancel"])]
pub struct EventCancelled {
    pub id: u32,
    pub signer: Address,
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

fn load_config(env: &Env) -> Result<Config, Error> {
    env.storage()
        .instance()
        .get(&DataKey::Config)
        .ok_or(Error::NotInitialized)
}

fn save_config(env: &Env, config: &Config) {
    env.storage().instance().set(&DataKey::Config, config);
    env.storage()
        .instance()
        .extend_ttl(INSTANCE_TTL, INSTANCE_TTL);
}

fn load_proposal(env: &Env, id: u32) -> Result<Proposal, Error> {
    env.storage()
        .persistent()
        .get(&DataKey::Proposal(id))
        .ok_or(Error::ProposalNotFound)
}

fn save_proposal(env: &Env, id: u32, proposal: &Proposal) {
    env.storage()
        .persistent()
        .set(&DataKey::Proposal(id), proposal);
    env.storage()
        .persistent()
        .extend_ttl(&DataKey::Proposal(id), PERSISTENT_TTL, PERSISTENT_TTL);
}

fn is_signer(config: &Config, address: &Address) -> bool {
    config.signers.iter().any(|s| s == *address)
}

fn next_proposal_id(env: &Env) -> u32 {
    let key = DataKey::ProposalCount;
    let id: u32 = env.storage().persistent().get(&key).unwrap_or(0u32);
    env.storage().persistent().set(&key, &(id + 1));
    env.storage()
        .persistent()
        .extend_ttl(&key, PERSISTENT_TTL, PERSISTENT_TTL);
    id
}

// ---------------------------------------------------------------------------
// Contract
// ---------------------------------------------------------------------------

#[contract]
pub struct TimelockTreasury;

#[contractimpl]
impl TimelockTreasury {
    // -----------------------------------------------------------------------
    // initialize
    // -----------------------------------------------------------------------

    pub fn initialize(
        env: Env,
        signers: Vec<Address>,
        threshold: u32,
        delay_seconds: u64,
    ) -> Result<(), Error> {
        // Reject a second initialization.
        if env.storage().instance().has(&DataKey::Config) {
            return Err(Error::AlreadyInitialized);
        }

        let n = signers.len();

        // threshold must be >= 1 and <= signer count
        if threshold == 0 || threshold > n {
            return Err(Error::InvalidThreshold);
        }

        // Reject duplicate signers.
        for i in 0..signers.len() {
            for j in (i + 1)..signers.len() {
                if signers.get(i).unwrap() == signers.get(j).unwrap() {
                    return Err(Error::DuplicateSigner);
                }
            }
        }

        let config = Config {
            signers,
            threshold,
            delay: delay_seconds,
        };
        save_config(&env, &config);

        EventInitialized {
            threshold,
            delay: delay_seconds,
        }
        .publish(&env);

        Ok(())
    }

    // -----------------------------------------------------------------------
    // deposit
    // -----------------------------------------------------------------------

    pub fn deposit(
        env: Env,
        from: Address,
        token: Address,
        amount: i128,
    ) -> Result<(), Error> {
        if amount <= 0 {
            return Err(Error::InvalidAmount);
        }

        from.require_auth();

        // Touch config TTL.
        let config = load_config(&env)?;
        save_config(&env, &config);

        let client = token::Client::new(&env, &token);
        client.transfer(&from, &env.current_contract_address(), &amount);

        EventDeposit {
            from,
            token,
            amount,
        }
        .publish(&env);

        Ok(())
    }

    // -----------------------------------------------------------------------
    // propose
    // -----------------------------------------------------------------------

    pub fn propose(
        env: Env,
        proposer: Address,
        token: Address,
        to: Address,
        amount: i128,
    ) -> Result<u32, Error> {
        if amount <= 0 {
            return Err(Error::InvalidAmount);
        }

        proposer.require_auth();

        let config = load_config(&env)?;

        if !is_signer(&config, &proposer) {
            return Err(Error::NotSigner);
        }

        // Proposer's approval counts automatically.
        let mut approvals: Vec<Address> = Vec::new(&env);
        approvals.push_back(proposer.clone());

        // If threshold == 1, the timelock starts immediately.
        let threshold_ts = if config.threshold == 1 {
            Some(env.ledger().timestamp())
        } else {
            None
        };

        let id = next_proposal_id(&env);

        let proposal = Proposal {
            token: token.clone(),
            to: to.clone(),
            amount,
            approvals,
            threshold_ts,
            executed: false,
            cancelled: false,
        };
        save_proposal(&env, id, &proposal);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_TTL, INSTANCE_TTL);

        EventProposed {
            id,
            proposer,
            token,
            to,
            amount,
        }
        .publish(&env);

        Ok(id)
    }

    // -----------------------------------------------------------------------
    // approve
    // -----------------------------------------------------------------------

    pub fn approve(env: Env, signer: Address, proposal_id: u32) -> Result<(), Error> {
        signer.require_auth();

        let config = load_config(&env)?;

        if !is_signer(&config, &signer) {
            return Err(Error::NotSigner);
        }

        let mut proposal = load_proposal(&env, proposal_id)?;

        if proposal.executed {
            return Err(Error::AlreadyExecuted);
        }
        if proposal.cancelled {
            return Err(Error::AlreadyCancelled);
        }

        // Reject double approvals.
        if proposal.approvals.iter().any(|a| a == signer) {
            return Err(Error::AlreadyApproved);
        }

        proposal.approvals.push_back(signer.clone());

        // Record the timestamp at which threshold is first reached.
        if proposal.threshold_ts.is_none()
            && proposal.approvals.len() >= config.threshold
        {
            proposal.threshold_ts = Some(env.ledger().timestamp());
        }

        save_proposal(&env, proposal_id, &proposal);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_TTL, INSTANCE_TTL);

        EventApproved {
            id: proposal_id,
            signer,
        }
        .publish(&env);

        Ok(())
    }

    // -----------------------------------------------------------------------
    // revoke
    // -----------------------------------------------------------------------

    pub fn revoke(env: Env, signer: Address, proposal_id: u32) -> Result<(), Error> {
        signer.require_auth();

        let config = load_config(&env)?;

        if !is_signer(&config, &signer) {
            return Err(Error::NotSigner);
        }

        let mut proposal = load_proposal(&env, proposal_id)?;

        if proposal.executed {
            return Err(Error::AlreadyExecuted);
        }
        if proposal.cancelled {
            return Err(Error::AlreadyCancelled);
        }

        // Find and remove the signer's approval.
        let pos = proposal.approvals.iter().position(|a| a == signer);
        let pos = match pos {
            Some(p) => p,
            None => return Err(Error::NotApproved),
        };

        proposal.approvals.remove(pos as u32);

        // If approvals drop below threshold, clear the timestamp so the
        // timelock cannot be satisfied until threshold is reached again.
        if proposal.approvals.len() < config.threshold {
            proposal.threshold_ts = None;
        }

        save_proposal(&env, proposal_id, &proposal);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_TTL, INSTANCE_TTL);

        EventRevoked {
            id: proposal_id,
            signer,
        }
        .publish(&env);

        Ok(())
    }

    // -----------------------------------------------------------------------
    // execute
    // -----------------------------------------------------------------------

    pub fn execute(env: Env, caller: Address, proposal_id: u32) -> Result<(), Error> {
        caller.require_auth();

        let config = load_config(&env)?;

        let mut proposal = load_proposal(&env, proposal_id)?;

        // --- checks ---

        if proposal.executed {
            return Err(Error::AlreadyExecuted);
        }
        if proposal.cancelled {
            return Err(Error::AlreadyCancelled);
        }
        if proposal.approvals.len() < config.threshold {
            return Err(Error::BelowThreshold);
        }

        let ts = proposal.threshold_ts.ok_or(Error::BelowThreshold)?;

        let now = env.ledger().timestamp();
        if now < ts + config.delay {
            return Err(Error::TimelockNotElapsed);
        }

        // --- effects (before the external call) ---

        proposal.executed = true;
        save_proposal(&env, proposal_id, &proposal);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_TTL, INSTANCE_TTL);

        // --- interactions ---

        let client = token::Client::new(&env, &proposal.token);
        client.transfer(
            &env.current_contract_address(),
            &proposal.to,
            &proposal.amount,
        );

        EventExecuted {
            id: proposal_id,
            caller,
            to: proposal.to,
            amount: proposal.amount,
        }
        .publish(&env);

        Ok(())
    }

    // -----------------------------------------------------------------------
    // cancel
    // -----------------------------------------------------------------------

    pub fn cancel(env: Env, signer: Address, proposal_id: u32) -> Result<(), Error> {
        signer.require_auth();

        let config = load_config(&env)?;

        if !is_signer(&config, &signer) {
            return Err(Error::NotSigner);
        }

        let mut proposal = load_proposal(&env, proposal_id)?;

        if proposal.executed {
            return Err(Error::AlreadyExecuted);
        }
        if proposal.cancelled {
            return Err(Error::AlreadyCancelled);
        }

        proposal.cancelled = true;
        save_proposal(&env, proposal_id, &proposal);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_TTL, INSTANCE_TTL);

        EventCancelled {
            id: proposal_id,
            signer,
        }
        .publish(&env);

        Ok(())
    }

    // -----------------------------------------------------------------------
    // Read-only
    // -----------------------------------------------------------------------

    pub fn get_proposal(env: Env, proposal_id: u32) -> Result<Proposal, Error> {
        load_proposal(&env, proposal_id)
    }

    pub fn get_signers(env: Env) -> Result<Vec<Address>, Error> {
        Ok(load_config(&env)?.signers)
    }

    pub fn get_threshold(env: Env) -> Result<u32, Error> {
        Ok(load_config(&env)?.threshold)
    }

    pub fn get_balance(env: Env, token: Address) -> i128 {
        token::Client::new(&env, &token).balance(&env.current_contract_address())
    }
}
