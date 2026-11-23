//! The fix for `registry-instance`: one persistent entry per member, plus a
//! counter in instance storage. No single entry grows with the population.
#![no_std]
use soroban_sdk::{
    contract, contracterror, contractimpl, contracttype, symbol_short, Address, Env, Symbol,
};

const COUNT: Symbol = symbol_short!("COUNT");

#[contracttype]
pub enum DataKey {
    Member(Address),
}

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Error {
    AlreadyRegistered = 1,
}

#[contract]
pub struct RegistryPersistent;

#[contractimpl]
impl RegistryPersistent {
    pub fn register(env: Env, member: Address) -> Result<u32, Error> {
        let key = DataKey::Member(member);
        if env.storage().persistent().has(&key) {
            return Err(Error::AlreadyRegistered);
        }
        env.storage().persistent().set(&key, &true);
        let count: u32 = env.storage().instance().get(&COUNT).unwrap_or(0) + 1;
        env.storage().instance().set(&COUNT, &count);
        Ok(count)
    }

    pub fn is_member(env: Env, member: Address) -> bool {
        env.storage().persistent().has(&DataKey::Member(member))
    }

    pub fn count(env: Env) -> u32 {
        env.storage().instance().get(&COUNT).unwrap_or(0)
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use soroban_sdk::testutils::Address as _;

    #[test]
    fn registers_each_member_once() {
        let env = Env::default();
        let id = env.register(RegistryPersistent, ());
        let client = RegistryPersistentClient::new(&env, &id);
        let a = Address::generate(&env);
        assert_eq!(client.register(&a), 1);
        assert!(client.is_member(&a));
        assert_eq!(client.try_register(&a), Err(Ok(Error::AlreadyRegistered)));
        assert_eq!(client.register(&Address::generate(&env)), 2);
        assert_eq!(client.count(), 2);
    }
}
