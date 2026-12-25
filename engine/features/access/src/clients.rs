//! Keys of programs and devices: made once, kept as a hash, used as `Authorization: Bearer`, and
//! taken away at any time.

use sha2::{Digest, Sha256};
use tokio::sync::broadcast;
use xd_api_kit::Actor;
use xd_store_kit::StoreError;

use crate::domain::client::{self, Kind, RoleName, Scope};
use crate::sessions::{Accounts, Refused};
use crate::store::{self, Client};

/// The key that a request came with: the id of its client. The activity log shows which key did
/// what; the actor of the request is the user who made the key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyId(pub String);

/// A client that a key belongs to.
pub struct Found {
    /// Who the request is for: the user who made the key, with the role and way of the key.
    pub actor: Actor,
    /// The id of the client.
    pub id: String,
    /// What the key may do besides its role.
    pub scope: Scope,
}

/// The longest name of a client, in characters.
const NAME: usize = 128;

fn hash(key: &str) -> [u8; 32] {
    Sha256::digest(key.as_bytes()).into()
}

impl Accounts {
    /// Makes a client and its key. The key is in the answer and nowhere else: only its hash is kept.
    pub async fn add_client(
        &self,
        name: &str,
        kind: Kind,
        role: RoleName,
        scope: Scope,
        owner: &str,
    ) -> Result<(Client, String), Refused> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > NAME {
            return Err(Refused::Invalid);
        }
        let key = client::new_key();
        let client = Client {
            id: client::new_id(),
            name: name.to_string(),
            kind: kind.text().to_string(),
            role: role.text().to_string(),
            scope: scope.text().to_string(),
            owner: owner.to_string(),
            created_at: self.now(),
            last_used_at: None,
        };
        store::add_client(&self.pool, client.clone(), hash(&key)).await?;
        Ok((client, key))
    }

    /// Every client.
    pub async fn clients(&self) -> Result<Vec<Client>, StoreError> {
        store::clients(&self.pool).await
    }

    /// Deletes a client: its key is refused from now on and the streams that it opened end.
    pub async fn delete_client(&self, id: &str) -> Result<(), Refused> {
        if !store::delete_client(&self.pool, id.to_string()).await? {
            return Err(Refused::Missing);
        }
        // No stream may be open; then nobody listens and there is nothing to tell.
        self.revoked.send(id.to_string()).ok();
        Ok(())
    }

    /// Who a key is, when it is the key of a client; the time of its last use moves forward.
    pub async fn by_key(&self, key: &str) -> Result<Option<Found>, StoreError> {
        if !client::is_key(key) {
            return Ok(None);
        }
        let found = store::find_client(&self.pool, hash(key), self.now()).await?;
        Ok(found.map(|client| Found {
            actor: Actor {
                user: client.owner,
                role: RoleName::read(&client.role).role(),
                via: Kind::read(&client.kind).via(),
            },
            scope: Scope::read(&client.scope),
            id: client.id,
        }))
    }

    /// Tells when a client is deleted. Take it before the request runs, so no deletion is missed.
    #[must_use]
    pub fn watch(&self) -> broadcast::Receiver<String> {
        self.revoked.subscribe()
    }
}

/// Waits until the client `id` is deleted. A missed message or a closed channel ends the
/// stream too: the client comes back with its key and is told the truth.
pub async fn gone(revoked: &mut broadcast::Receiver<String>, id: &str) {
    loop {
        match revoked.recv().await {
            Ok(deleted) if deleted != id => {}
            _ => return,
        }
    }
}
