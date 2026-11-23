//! Batch payout: one call credits `count` recipients, each a persistent entry.
//! `payout` writes only; `payout_notify` also emits one event per recipient,
//! so the two methods expose different binding limits.
#![no_std]
use soroban_sdk::{contract, contractevent, contractimpl, contracttype, Env};

#[contracttype]
pub enum DataKey {
    Credit(u32),
}

#[contractevent(topics = ["paid"])]
pub struct Paid {
    #[topic]
    pub recipient: u32,
    pub amount: i128,
}

#[contract]
pub struct Payout;

#[contractimpl]
impl Payout {
    /// Credit recipients `0..count` with `amount` each.
    pub fn payout(env: Env, count: u32, amount: i128) -> u32 {
        for recipient in 0..count {
            Self::credit(&env, recipient, amount);
        }
        count
    }

    /// As `payout`, and emit a `paid` event for every recipient.
    pub fn payout_notify(env: Env, count: u32, amount: i128) -> u32 {
        for recipient in 0..count {
            Self::credit(&env, recipient, amount);
            Paid { recipient, amount }.publish(&env);
        }
        count
    }

    pub fn credit_of(env: Env, recipient: u32) -> i128 {
        env.storage()
            .persistent()
            .get(&DataKey::Credit(recipient))
            .unwrap_or(0)
    }

    fn credit(env: &Env, recipient: u32, amount: i128) {
        let key = DataKey::Credit(recipient);
        let current: i128 = env.storage().persistent().get(&key).unwrap_or(0);
        env.storage().persistent().set(&key, &(current + amount));
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use soroban_sdk::testutils::Events as _;

    #[test]
    fn payout_credits_every_recipient() {
        let env = Env::default();
        let id = env.register(Payout, ());
        let client = PayoutClient::new(&env, &id);
        assert_eq!(client.payout(&3, &5), 3);
        assert_eq!(client.payout(&2, &5), 2);
        assert_eq!(client.credit_of(&0), 10);
        assert_eq!(client.credit_of(&2), 5);
        assert_eq!(client.credit_of(&3), 0);
    }

    #[test]
    fn payout_notify_emits_one_event_per_recipient() {
        let env = Env::default();
        let id = env.register(Payout, ());
        let client = PayoutClient::new(&env, &id);
        client.payout_notify(&4, &1);
        assert_eq!(env.events().all().events().len(), 4);
    }
}
