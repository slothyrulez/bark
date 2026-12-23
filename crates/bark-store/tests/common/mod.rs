use std::time::Duration;

use bark_proto::Verified;
use bark_store::{Limits, Received, Store, StoreError};

/// For tests that are not about who hands a message over.
pub trait Handed {
    /// Handed over by the machine that signed it, to the one it is for.
    async fn handed(
        &mut self,
        message: &Verified,
        expires_in: Duration,
        limits: &Limits,
    ) -> Result<Received, StoreError>;
}

impl Handed for Store {
    async fn handed(
        &mut self,
        message: &Verified,
        expires_in: Duration,
        limits: &Limits,
    ) -> Result<Received, StoreError> {
        let (own, by) = (message.message().to_machine, message.message().from_machine);
        self.receive(&own, &by, message, expires_in, limits).await
    }
}
