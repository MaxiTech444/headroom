//! Three-party escrow bookkeeping with one persistent entry per escrow.
//! Token movement is out of scope: the fixture measures state, not transfers.
#![no_std]
use soroban_sdk::{contract, contracterror, contractimpl, contracttype, Address, Env};

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Status {
    Open,
    Released,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Escrow {
    pub buyer: Address,
    pub seller: Address,
    pub arbiter: Address,
    pub amount: i128,
    pub status: Status,
}

#[contracttype]
pub enum DataKey {
    Escrow(u64),
}

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Error {
    Exists = 1,
    NotFound = 2,
    NotOpen = 3,
    InvalidAmount = 4,
}

#[contract]
pub struct EscrowContract;

#[contractimpl]
impl EscrowContract {
    pub fn create(
        env: Env,
        id: u64,
        buyer: Address,
        seller: Address,
        arbiter: Address,
        amount: i128,
    ) -> Result<(), Error> {
        buyer.require_auth();
        if amount <= 0 {
            return Err(Error::InvalidAmount);
        }
        let key = DataKey::Escrow(id);
        if env.storage().persistent().has(&key) {
            return Err(Error::Exists);
        }
        let escrow = Escrow {
            buyer,
            seller,
            arbiter,
            amount,
            status: Status::Open,
        };
        env.storage().persistent().set(&key, &escrow);
        Ok(())
    }

    /// The buyer, or the arbiter, releases the escrow to the seller.
    pub fn release(env: Env, id: u64, by: Address) -> Result<(), Error> {
        by.require_auth();
        let key = DataKey::Escrow(id);
        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(Error::NotFound)?;
        if escrow.status != Status::Open {
            return Err(Error::NotOpen);
        }
        if by != escrow.buyer && by != escrow.arbiter {
            panic!("only the buyer or arbiter may release");
        }
        escrow.status = Status::Released;
        env.storage().persistent().set(&key, &escrow);
        Ok(())
    }

    pub fn get(env: Env, id: u64) -> Option<Escrow> {
        env.storage().persistent().get(&DataKey::Escrow(id))
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use soroban_sdk::testutils::Address as _;

    fn setup() -> (
        Env,
        EscrowContractClient<'static>,
        Address,
        Address,
        Address,
    ) {
        let env = Env::default();
        env.mock_all_auths();
        let id = env.register(EscrowContract, ());
        let client = EscrowContractClient::new(&env, &id);
        let (b, s, a) = (
            Address::generate(&env),
            Address::generate(&env),
            Address::generate(&env),
        );
        (env, client, b, s, a)
    }

    #[test]
    fn create_then_release_by_buyer() {
        let (_env, client, buyer, seller, arbiter) = setup();
        client.create(&1, &buyer, &seller, &arbiter, &100);
        assert_eq!(client.get(&1).unwrap().status, Status::Open);
        client.release(&1, &buyer);
        assert_eq!(client.get(&1).unwrap().status, Status::Released);
        assert_eq!(client.try_release(&1, &buyer), Err(Ok(Error::NotOpen)));
    }

    #[test]
    fn rejects_duplicates_and_bad_amounts() {
        let (_env, client, buyer, seller, arbiter) = setup();
        client.create(&7, &buyer, &seller, &arbiter, &1);
        assert_eq!(
            client.try_create(&7, &buyer, &seller, &arbiter, &1),
            Err(Ok(Error::Exists))
        );
        assert_eq!(
            client.try_create(&8, &buyer, &seller, &arbiter, &0),
            Err(Ok(Error::InvalidAmount))
        );
        assert_eq!(client.try_release(&9, &buyer), Err(Ok(Error::NotFound)));
    }

    #[test]
    #[should_panic(expected = "only the buyer or arbiter may release")]
    fn seller_cannot_release() {
        let (_env, client, buyer, seller, arbiter) = setup();
        client.create(&1, &buyer, &seller, &arbiter, &100);
        client.release(&1, &seller);
    }
}
