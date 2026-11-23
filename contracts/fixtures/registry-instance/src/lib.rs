//! Deliberately overflows instance storage: every member is pushed onto one
//! `Vec<Address>` kept in the contract instance entry, which cannot exceed
//! `contract_data_entry_size_bytes`.
#![no_std]
use soroban_sdk::{contract, contractimpl, symbol_short, Address, Env, Symbol, Vec};

const MEMBERS: Symbol = symbol_short!("MEMBERS");

#[contract]
pub struct RegistryInstance;

#[contractimpl]
impl RegistryInstance {
    /// Append one member.
    pub fn register(env: Env, member: Address) -> u32 {
        let mut members = Self::load(&env);
        members.push_back(member);
        env.storage().instance().set(&MEMBERS, &members);
        members.len()
    }

    /// Append several members in one transaction (used to build state on a live network).
    pub fn register_many(env: Env, new_members: Vec<Address>) -> u32 {
        let mut members = Self::load(&env);
        members.append(&new_members);
        env.storage().instance().set(&MEMBERS, &members);
        members.len()
    }

    pub fn count(env: Env) -> u32 {
        Self::load(&env).len()
    }

    fn load(env: &Env) -> Vec<Address> {
        env.storage()
            .instance()
            .get(&MEMBERS)
            .unwrap_or_else(|| Vec::new(env))
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use soroban_sdk::testutils::Address as _;

    #[test]
    fn register_appends_in_order() {
        let env = Env::default();
        let id = env.register(RegistryInstance, ());
        let client = RegistryInstanceClient::new(&env, &id);
        let a = Address::generate(&env);
        let b = Address::generate(&env);
        assert_eq!(client.register(&a), 1);
        assert_eq!(client.register(&b), 2);
        assert_eq!(client.count(), 2);
    }

    #[test]
    fn register_many_appends_a_batch() {
        let env = Env::default();
        let id = env.register(RegistryInstance, ());
        let client = RegistryInstanceClient::new(&env, &id);
        let batch = Vec::from_array(
            &env,
            [
                Address::generate(&env),
                Address::generate(&env),
                Address::generate(&env),
            ],
        );
        assert_eq!(client.register_many(&batch), 3);
        assert_eq!(client.register(&Address::generate(&env)), 4);
    }
}
