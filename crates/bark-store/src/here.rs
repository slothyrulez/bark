//! Between two sessions of one machine, the store is both the sender's and the receiver's. The messages take the same
//! steps as between two machines, but all of them at once with what the session asked for: on a slow disk each time
//! that something is saved may take seconds, and the node answers nobody meanwhile.

use std::time::Duration;

use bark_proto::{Acked, MachineKey, MessageId, Refusal, SessionName, Verified};
use turso::Connection;

use crate::mailbox::{
    Received, acknowledge, authors, confirmed, expire_received, most, receipts, take,
};
use crate::outbox::{Offer, accepted, ended, keep, offered, refused, told};
use crate::store::whole;
use crate::{FilesFrom, Limits, Store, StoreError};

/// This machine, and what it takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Here {
    pub machine: MachineKey,
    pub limits: Limits,
    /// How many forwards deep a message may be.
    pub hops_max: usize,
}

/// What a session asked for is saved. Whether what waits for this machine was handed over with it: if not, it still
/// waits, and [`Store::deliver`] tries it again.
#[derive(Debug)]
pub struct Done<T> {
    pub done: T,
    pub delivered: Result<(), StoreError>,
}

/// What the session asked for does not fail with the delivery: then it is saved alone. If it is what failed, it does so
/// again.
impl Store {
    /// [`Store::queue`], or [`Store::queue_copies`] for a broadcast, with [`Store::deliver`].
    pub async fn send(
        &mut self,
        here: &Here,
        broadcast: Option<MessageId>,
        messages: &[Verified],
        expires_in: Duration,
    ) -> Result<Done<Option<Acked>>, StoreError> {
        self.send_from(here, broadcast, messages, expires_in, None)
            .await
    }

    /// The same for messages with files. Those to other machines are read from this folder later.
    pub async fn send_with_files(
        &mut self,
        here: &Here,
        messages: &[Verified],
        expires_in: Duration,
        from: &FilesFrom,
    ) -> Result<Done<Option<Acked>>, StoreError> {
        self.send_from(here, None, messages, expires_in, Some(from))
            .await
    }

    async fn send_from(
        &mut self,
        here: &Here,
        broadcast: Option<MessageId>,
        messages: &[Verified],
        expires_in: Duration,
        from: Option<&FilesFrom>,
    ) -> Result<Done<Option<Acked>>, StoreError> {
        let now = self.now();
        let ended = &mut self.ended;
        let both = whole(&mut self.connection, async |step| {
            let answered = keep(step, now, broadcast, messages, expires_in, from).await?;
            *ended |= deliver(step, now, here).await?;
            Ok(answered)
        });
        let (done, delivered) = match both.await {
            Ok(answered) => (answered, Ok(())),
            Err(why) => {
                let alone = self.keep(broadcast, messages, expires_in, from);
                (alone.await?, Err(why))
            }
        };
        Ok(Done { done, delivered })
    }

    /// The session `by` is done with these, each a message or a notice, with [`Store::deliver`]. It says what that did
    /// to each.
    pub async fn done_with(
        &mut self,
        here: &Here,
        by: &SessionName,
        ids: &[MessageId],
    ) -> Result<Done<Vec<Acked>>, StoreError> {
        let now = self.now();
        let ended = &mut self.ended;
        let both = whole(&mut self.connection, async |step| {
            let acked = end(step, now, by, ids).await?;
            *ended |= deliver(step, now, here).await?;
            Ok(acked)
        });
        let (done, delivered) = match both.await {
            Ok(acked) => (acked, Ok(())),
            Err(why) => {
                let alone = whole(&mut self.connection, async |step| {
                    end(step, now, by, ids).await
                });
                (alone.await?, Err(why))
            }
        };
        Ok(Done { done, delivered })
    }

    /// Hands over what is for this machine, and tells the senders here how their messages ended.
    pub async fn deliver(&mut self, here: &Here) -> Result<(), StoreError> {
        let now = self.now();
        let ended = &mut self.ended;
        whole(&mut self.connection, async |step| {
            *ended |= deliver(step, now, here).await?;
            Ok(())
        })
        .await
    }
}

/// Two machines may have used the same id: the session has seen all that this ends.
async fn end(
    connection: &Connection,
    now: i64,
    by: &SessionName,
    ids: &[MessageId],
) -> Result<Vec<Acked>, StoreError> {
    let mut all = Vec::new();
    for id in ids {
        let mut acked = told(connection, by, *id).await?;
        for from in authors(connection, by, *id).await? {
            acked = most(acked, acknowledge(connection, now, by, &from, *id).await?);
        }
        all.push(acked);
    }
    Ok(all)
}

/// Whether received messages ended by their time.
async fn deliver(connection: &Connection, now: i64, here: &Here) -> Result<bool, StoreError> {
    let own = &here.machine;
    let any_ended = expire_received(connection, now).await?;
    loop {
        let mut moved = false;
        for offer in offered(connection, now, own, u32::MAX).await? {
            let id = offer.id;
            match receive(connection, now, here, offer).await? {
                Received::Accepted => {
                    accepted(connection, now, own, id).await?;
                    moved = true;
                }
                Received::Refused(reason) => {
                    refused(connection, now, own, id, reason).await?;
                    moved |= !reason.is_retryable();
                }
            }
        }
        if !moved {
            break;
        }
    }
    loop {
        let receipts = receipts(connection, own, 64).await?;
        if receipts.is_empty() {
            return Ok(any_ended);
        }
        for receipt in receipts {
            ended(connection, now, own, receipt).await?;
            confirmed(connection, own, receipt.id).await?;
        }
    }
}

async fn receive(
    connection: &Connection,
    now: i64,
    here: &Here,
    offer: Offer,
) -> Result<Received, StoreError> {
    let refused = |why| Ok(Received::Refused(why));
    let message = match offer.message.verify() {
        Ok(message) => message,
        Err(why) => return refused(why.into()),
    };
    if message.message().hops() > here.hops_max {
        return refused(Refusal::TooDeep);
    }
    if message.message().id != offer.id {
        return refused(Refusal::BadSignature);
    }
    let own = &here.machine;
    take(
        connection,
        now,
        [own, own],
        &message,
        offer.expires_in,
        &here.limits,
    )
    .await
}
