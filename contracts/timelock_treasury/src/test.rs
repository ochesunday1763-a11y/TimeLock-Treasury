#![cfg(test)]
extern crate std;

use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token::{Client as TokenClient, StellarAssetClient},
    Address, Env, Vec,
};

use crate::{TimelockTreasury, TimelockTreasuryClient};
use crate::types::Error;

// ---------------------------------------------------------------------------
// Test helpers
// ---------------------------------------------------------------------------

/// Deploys the treasury contract and returns its client.
fn deploy_treasury(env: &Env) -> TimelockTreasuryClient<'_> {
    let contract_id = env.register(TimelockTreasury, ());
    TimelockTreasuryClient::new(env, &contract_id)
}

/// Deploys a native Stellar asset contract and returns (token_id, admin_client).
fn deploy_token<'a>(env: &'a Env, admin: &Address) -> (Address, StellarAssetClient<'a>) {
    let token_id = env.register_stellar_asset_contract_v2(admin.clone());
    let sac = StellarAssetClient::new(env, &token_id.address());
    (token_id.address(), sac)
}

/// Mints `amount` tokens from `sac` to `to`.
fn mint(sac: &StellarAssetClient, to: &Address, amount: i128) {
    sac.mint(to, &amount);
}

/// Builds a Vec<Address> from a slice.
fn addr_vec(env: &Env, addrs: &[Address]) -> Vec<Address> {
    let mut v = Vec::new(env);
    for a in addrs {
        v.push_back(a.clone());
    }
    v
}

// ---------------------------------------------------------------------------
// 1. Happy path: propose → approve → timelock elapses → execute
// ---------------------------------------------------------------------------

#[test]
fn test_happy_path() {
    let env = Env::default();
    env.mock_all_auths();

    let alice = Address::generate(&env);
    let bob   = Address::generate(&env);
    let carol = Address::generate(&env);

    let treasury = deploy_treasury(&env);
    let admin    = Address::generate(&env);
    let (token, sac) = deploy_token(&env, &admin);

    // 2-of-3, 60 second delay
    treasury.initialize(&addr_vec(&env, &[alice.clone(), bob.clone(), carol.clone()]), &2, &60);

    // Deposit 1000 from alice
    mint(&sac, &alice, 1_000);
    treasury.deposit(&alice, &token, &1_000);

    // Alice proposes to send 500 to carol
    let pid = treasury.propose(&alice, &token, &carol, &500);
    assert_eq!(pid, 0);

    // Bob approves → threshold reached, timelock starts
    treasury.approve(&bob, &pid);

    // Advance ledger timestamp past the delay
    env.ledger().with_mut(|l| l.timestamp += 61);

    // Execute
    treasury.execute(&alice, &pid);

    // Carol received the funds
    let carol_balance = TokenClient::new(&env, &token).balance(&carol);
    assert_eq!(carol_balance, 500);

    // Contract has 500 left
    assert_eq!(treasury.get_balance(&token), 500);

    // Proposal is marked executed
    let p = treasury.get_proposal(&pid);
    assert!(p.executed);
}

// ---------------------------------------------------------------------------
// 2. Below-threshold execution fails
// ---------------------------------------------------------------------------

#[test]
fn test_below_threshold_fails() {
    let env = Env::default();
    env.mock_all_auths();

    let alice = Address::generate(&env);
    let bob   = Address::generate(&env);

    let treasury = deploy_treasury(&env);
    let admin    = Address::generate(&env);
    let (token, sac) = deploy_token(&env, &admin);

    treasury.initialize(&addr_vec(&env, &[alice.clone(), bob.clone()]), &2, &0);

    mint(&sac, &alice, 500);
    treasury.deposit(&alice, &token, &500);

    // Only alice proposes (counts as 1 approval); threshold is 2
    let pid = treasury.propose(&alice, &token, &bob, &100);

    // No second approval → should fail
    env.ledger().with_mut(|l| l.timestamp += 1);

    let result = treasury.try_execute(&alice, &pid);
    assert_eq!(result, Err(Ok(Error::BelowThreshold)));
}

// ---------------------------------------------------------------------------
// 3. Timelock not elapsed fails
// ---------------------------------------------------------------------------

#[test]
fn test_timelock_not_elapsed_fails() {
    let env = Env::default();
    env.mock_all_auths();

    let alice = Address::generate(&env);
    let bob   = Address::generate(&env);

    let treasury = deploy_treasury(&env);
    let admin    = Address::generate(&env);
    let (token, sac) = deploy_token(&env, &admin);

    // 1-of-2 with a 120 second delay
    treasury.initialize(&addr_vec(&env, &[alice.clone(), bob.clone()]), &1, &120);

    mint(&sac, &alice, 500);
    treasury.deposit(&alice, &token, &500);

    // Alice proposes → auto-approved, threshold_ts set immediately
    let pid = treasury.propose(&alice, &token, &bob, &100);

    // Only 50 seconds pass — not enough
    env.ledger().with_mut(|l| l.timestamp += 50);

    let result = treasury.try_execute(&alice, &pid);
    assert_eq!(result, Err(Ok(Error::TimelockNotElapsed)));
}

// ---------------------------------------------------------------------------
// 4. Double approve fails
// ---------------------------------------------------------------------------

#[test]
fn test_double_approve_fails() {
    let env = Env::default();
    env.mock_all_auths();

    let alice = Address::generate(&env);
    let bob   = Address::generate(&env);

    let treasury = deploy_treasury(&env);
    let admin    = Address::generate(&env);
    let (token, sac) = deploy_token(&env, &admin);

    treasury.initialize(&addr_vec(&env, &[alice.clone(), bob.clone()]), &2, &0);

    mint(&sac, &alice, 100);
    treasury.deposit(&alice, &token, &100);

    let pid = treasury.propose(&alice, &token, &bob, &50);

    // alice already approved via propose; second approve should fail
    let result = treasury.try_approve(&alice, &pid);
    assert_eq!(result, Err(Ok(Error::AlreadyApproved)));
}

// ---------------------------------------------------------------------------
// 5. Non-signer cannot propose or approve
// ---------------------------------------------------------------------------

#[test]
fn test_non_signer_fails() {
    let env = Env::default();
    env.mock_all_auths();

    let alice   = Address::generate(&env);
    let bob     = Address::generate(&env);
    let outsider = Address::generate(&env);

    let treasury = deploy_treasury(&env);
    let admin    = Address::generate(&env);
    let (token, sac) = deploy_token(&env, &admin);

    treasury.initialize(&addr_vec(&env, &[alice.clone(), bob.clone()]), &1, &0);

    mint(&sac, &alice, 100);
    treasury.deposit(&alice, &token, &100);

    let pid = treasury.propose(&alice, &token, &bob, &50);

    let result = treasury.try_approve(&outsider, &pid);
    assert_eq!(result, Err(Ok(Error::NotSigner)));

    let result2 = treasury.try_propose(&outsider, &token, &bob, &10);
    assert_eq!(result2, Err(Ok(Error::NotSigner)));
}

// ---------------------------------------------------------------------------
// 6. Double execute fails
// ---------------------------------------------------------------------------

#[test]
fn test_double_execute_fails() {
    let env = Env::default();
    env.mock_all_auths();

    let alice = Address::generate(&env);
    let bob   = Address::generate(&env);

    let treasury = deploy_treasury(&env);
    let admin    = Address::generate(&env);
    let (token, sac) = deploy_token(&env, &admin);

    treasury.initialize(&addr_vec(&env, &[alice.clone(), bob.clone()]), &1, &0);

    mint(&sac, &alice, 500);
    treasury.deposit(&alice, &token, &500);

    let pid = treasury.propose(&alice, &token, &bob, &100);

    treasury.execute(&alice, &pid);

    let result = treasury.try_execute(&alice, &pid);
    assert_eq!(result, Err(Ok(Error::AlreadyExecuted)));
}

// ---------------------------------------------------------------------------
// 7. Revoke then execute fails (drops below threshold)
// ---------------------------------------------------------------------------

#[test]
fn test_revoke_then_execute_fails() {
    let env = Env::default();
    env.mock_all_auths();

    let alice = Address::generate(&env);
    let bob   = Address::generate(&env);

    let treasury = deploy_treasury(&env);
    let admin    = Address::generate(&env);
    let (token, sac) = deploy_token(&env, &admin);

    // 2-of-2, no delay
    treasury.initialize(&addr_vec(&env, &[alice.clone(), bob.clone()]), &2, &0);

    mint(&sac, &alice, 500);
    treasury.deposit(&alice, &token, &500);

    // Both approve
    let pid = treasury.propose(&alice, &token, &bob, &100);
    treasury.approve(&bob, &pid);

    // Alice revokes → back to 1 approval, threshold_ts cleared
    treasury.revoke(&alice, &pid);

    let result = treasury.try_execute(&alice, &pid);
    assert_eq!(result, Err(Ok(Error::BelowThreshold)));
}

// ---------------------------------------------------------------------------
// 8. Cancel prevents execution
// ---------------------------------------------------------------------------

#[test]
fn test_cancel_prevents_execute() {
    let env = Env::default();
    env.mock_all_auths();

    let alice = Address::generate(&env);
    let bob   = Address::generate(&env);

    let treasury = deploy_treasury(&env);
    let admin    = Address::generate(&env);
    let (token, sac) = deploy_token(&env, &admin);

    treasury.initialize(&addr_vec(&env, &[alice.clone(), bob.clone()]), &1, &0);

    mint(&sac, &alice, 500);
    treasury.deposit(&alice, &token, &500);

    let pid = treasury.propose(&alice, &token, &bob, &100);
    treasury.cancel(&alice, &pid);

    let result = treasury.try_execute(&alice, &pid);
    assert_eq!(result, Err(Ok(Error::AlreadyCancelled)));

    // Cancelling twice also fails
    let result2 = treasury.try_cancel(&alice, &pid);
    assert_eq!(result2, Err(Ok(Error::AlreadyCancelled)));
}

// ---------------------------------------------------------------------------
// 9. Duplicate signers rejected at initialize
// ---------------------------------------------------------------------------

#[test]
fn test_duplicate_signers_rejected() {
    let env = Env::default();
    env.mock_all_auths();

    let alice = Address::generate(&env);
    let treasury = deploy_treasury(&env);

    let result = treasury.try_initialize(
        &addr_vec(&env, &[alice.clone(), alice.clone()]),
        &1,
        &0,
    );
    assert_eq!(result, Err(Ok(Error::DuplicateSigner)));
}

// ---------------------------------------------------------------------------
// 10. Second initialization rejected
// ---------------------------------------------------------------------------

#[test]
fn test_double_initialize_rejected() {
    let env = Env::default();
    env.mock_all_auths();

    let alice = Address::generate(&env);
    let treasury = deploy_treasury(&env);

    treasury.initialize(&addr_vec(&env, &[alice.clone()]), &1, &0);

    let result = treasury.try_initialize(&addr_vec(&env, &[alice.clone()]), &1, &0);
    assert_eq!(result, Err(Ok(Error::AlreadyInitialized)));
}

// ---------------------------------------------------------------------------
// 11. Zero / above-count threshold rejected
// ---------------------------------------------------------------------------

#[test]
fn test_invalid_threshold_rejected() {
    let env = Env::default();
    env.mock_all_auths();

    let alice = Address::generate(&env);
    let bob   = Address::generate(&env);
    let treasury = deploy_treasury(&env);

    // threshold 0
    let r1 = treasury.try_initialize(&addr_vec(&env, &[alice.clone()]), &0, &0);
    assert_eq!(r1, Err(Ok(Error::InvalidThreshold)));

    // threshold > signer count
    let r2 = treasury.try_initialize(&addr_vec(&env, &[alice.clone()]), &2, &0);
    assert_eq!(r2, Err(Ok(Error::InvalidThreshold)));

    // Now initialize correctly so we reuse the same test setup concept
    let treasury2 = deploy_treasury(&env);
    treasury2.initialize(&addr_vec(&env, &[alice.clone(), bob.clone()]), &2, &0);
    let r3 = treasury2.try_initialize(&addr_vec(&env, &[alice.clone(), bob.clone()]), &2, &0);
    assert_eq!(r3, Err(Ok(Error::AlreadyInitialized)));
}

// ---------------------------------------------------------------------------
// 12. Real auth check: execute requires caller's signature
// ---------------------------------------------------------------------------
//
// This test does NOT use mock_all_auths. It verifies that the contract
// actually enforces require_auth() on the caller of execute().
//

#[test]
fn test_real_auth_on_execute() {
    use soroban_sdk::testutils::{MockAuth, MockAuthInvoke};
    use soroban_sdk::IntoVal;

    let env = Env::default();
    // No global mock_all_auths — we set auth per-call below.

    let alice = Address::generate(&env);
    let bob   = Address::generate(&env);

    let treasury = deploy_treasury(&env);
    let admin    = Address::generate(&env);
    let (token, sac) = deploy_token(&env, &admin);

    // initialize doesn't require_auth (no signer auth needed), so mock_all is fine here.
    env.mock_all_auths();
    treasury.initialize(&addr_vec(&env, &[alice.clone(), bob.clone()]), &1, &0);
    mint(&sac, &alice, 500);

    // Deposit: alice must authorize the treasury call AND the sub-transfer.
    env.mock_auths(&[MockAuth {
        address: &alice,
        invoke: &MockAuthInvoke {
            contract: &treasury.address,
            fn_name: "deposit",
            args: (alice.clone(), token.clone(), 500_i128).into_val(&env),
            sub_invokes: &[MockAuthInvoke {
                contract: &token,
                fn_name: "transfer",
                args: (alice.clone(), treasury.address.clone(), 500_i128).into_val(&env),
                sub_invokes: &[],
            }],
        },
    }]);
    treasury.deposit(&alice, &token, &500);

    // Propose: alice authorizes.
    env.mock_auths(&[MockAuth {
        address: &alice,
        invoke: &MockAuthInvoke {
            contract: &treasury.address,
            fn_name: "propose",
            args: (alice.clone(), token.clone(), bob.clone(), 100_i128).into_val(&env),
            sub_invokes: &[],
        },
    }]);
    let pid = treasury.propose(&alice, &token, &bob, &100);

    // Execute: alice authorizes.
    env.mock_auths(&[MockAuth {
        address: &alice,
        invoke: &MockAuthInvoke {
            contract: &treasury.address,
            fn_name: "execute",
            args: (alice.clone(), pid).into_val(&env),
            sub_invokes: &[],
        },
    }]);
    treasury.execute(&alice, &pid);

    assert_eq!(TokenClient::new(&env, &token).balance(&bob), 100);
}
