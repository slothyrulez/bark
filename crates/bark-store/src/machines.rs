use std::net::SocketAddr;
use std::time::Duration;

use bark_proto::{MachineKey, MachineName, SessionName};
use data_encoding::HEXLOWER;
use serde::{Deserialize, Serialize};
use turso::{Connection, Row};

use crate::history::{self, Subject, Way, change};
use crate::outbox::expire_queued;
use crate::store::whole;
use crate::values::{milliseconds, parsed, unreadable, word};
use crate::{Reason, Sent, Step, Store, StoreError};

/// How long an invite can be used.
pub const INVITED: Duration = Duration::from_secs(10 * 60);

/// Of the hash of an invite's secret.
const LABEL: &[u8] = b"bark invite 1\0";

/// What another machine has shown about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Partner {
    /// What its messages are signed with. This is the machine: with another one it is another machine.
    pub machine: MachineKey,
    /// What it proves on the link who it is with.
    pub link: [u8; 32],
    /// Where its link listens.
    pub address: SocketAddr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paired {
    /// What the user calls it. Only this machine knows it by that name.
    pub label: MachineName,
    pub partner: Partner,
    /// Of the last pairing with another label or link key, in milliseconds since 1970.
    pub since: i64,
}

/// Whether a machine is paired now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pairing {
    /// `before` is the link key that it had until now, if it was another one. The link must not let
    /// that in any more.
    Done {
        before: Option<[u8; 32]>,
    },
    /// Or there is no invite.
    WrongSecret,
    TooOld,
    /// By another machine.
    Used,
    /// It signs with the key of this machine, so its messages would pass for those from here.
    Itself,
    /// Another machine has this label or this link key. The label of that one is in it: the user has
    /// to end that pairing first.
    Taken(MachineName),
}

/// What became of a pairing. Every mailbox hears it once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingNews {
    pub change: Change,
    /// What the user calls that machine.
    pub label: MachineName,
    pub machine: MachineKey,
    /// In milliseconds since 1970, by this machine's clock.
    pub at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    Paired,
    /// It was paired before, and has another name or link key now.
    Again,
    Unpaired,
}

/// The paired machines, and the invite. There is at most one, and it does not outlive the node: its
/// code names a port that is closed then.
impl Store {
    /// Whoever shows the secret soon can be paired, once. Ends the invite before it.
    pub async fn invite(
        &mut self,
        label: &MachineName,
        secret: &[u8; 16],
    ) -> Result<(), StoreError> {
        let sql = "INSERT OR REPLACE INTO invite (one, label, secret, until)
            VALUES (1, ?1, ?2, ?3)";
        let until = self.now() + milliseconds(INVITED);
        let row = (label.to_string(), hash(secret), until);
        self.connection.execute(sql, row).await?;
        Ok(())
    }

    /// The other side has stored the pairing, or nobody waits for it any more.
    pub async fn invite_ended(&mut self) -> Result<(), StoreError> {
        self.connection.execute("DELETE FROM invite", ()).await?;
        Ok(())
    }

    /// Uses the invite up and stores the pairing, or does nothing. The machine that used it may do it
    /// again: the answer may have been lost. `own` is this machine.
    pub async fn spend(
        &mut self,
        own: &MachineKey,
        secret: &[u8; 16],
        partner: &Partner,
    ) -> Result<Pairing, StoreError> {
        let now = self.now();
        whole(&mut self.connection, async |step| {
            let sql = "SELECT label, until, machine, link FROM invite WHERE secret = ?1";
            let mut rows = step.query(sql, (hash(secret),)).await?;
            let Some(row) = rows.next().await? else {
                return Ok(Pairing::WrongSecret);
            };
            if row.get::<i64>(1)? <= now {
                return Ok(Pairing::TooOld);
            }
            let used: (Option<String>, Option<Vec<u8>>) = (row.get(2)?, row.get(3)?);
            let by = (partner.machine.to_string(), partner.link.to_vec());
            if let (Some(machine), Some(link)) = used
                && (machine, link) != by
            {
                return Ok(Pairing::Used);
            }
            let label = parsed(row.get(0)?)?;
            drop(rows);
            let pairing = keep(step, now, own, &label, partner).await?;
            if let Pairing::Done { .. } = pairing {
                let sql = "UPDATE invite SET machine = ?1, link = ?2";
                step.execute(sql, by).await?;
            }
            Ok(pairing)
        })
        .await
    }

    /// For the side that was invited, before it confirms. `own` is this machine.
    pub async fn pair(
        &mut self,
        own: &MachineKey,
        label: &MachineName,
        partner: &Partner,
    ) -> Result<Pairing, StoreError> {
        let now = self.now();
        whole(&mut self.connection, async |step| {
            keep(step, now, own, label, partner).await
        })
        .await
    }

    /// Ends every message to that machine that has not ended, and tells its sender. What came from it
    /// can still be read, and its receipts wait: if the machines pair again, the other one may still
    /// need them. Returns the machine's link key, which the link must not let in any more, or
    /// `None` if no machine has this label.
    pub async fn unpair(&mut self, label: &MachineName) -> Result<Option<[u8; 32]>, StoreError> {
        let now = self.now();
        whole(&mut self.connection, async |step| {
            let sql = "SELECT machine, link FROM machines WHERE label = ?1";
            let mut rows = step.query(sql, (label.to_string(),)).await?;
            let Some(row) = rows.next().await? else {
                return Ok(None);
            };
            let (machine, link): (String, _) = (row.get(0)?, link_in(&row, 1)?);
            drop(rows);
            expire_queued(step, now).await?;
            let sql = "UPDATE outbox SET state = ?2, ended_at = ?3, reason = ?4, message = NULL
                WHERE to_machine = ?1 AND ended_at IS NULL";
            let reason = Reason::Unpaired;
            let row = (machine.as_str(), word(Sent::Refused), now, word(reason));
            change(step, now, Step::Refused(Some(reason)), Way::Sent, sql, row).await?;
            // It could pair again with it.
            let sql = "DELETE FROM invite WHERE machine = ?1";
            step.execute(sql, (machine.as_str(),)).await?;
            let sql = "DELETE FROM machines WHERE machine = ?1";
            step.execute(sql, (machine.as_str(),)).await?;
            note(step, now, "unpaired", "", machine, &link, label).await?;
            Ok(Some(link))
        })
        .await
    }

    /// What became of pairings since this mailbox was last told. From now on it counts as told.
    pub async fn pairings(&mut self, of: &SessionName) -> Result<Vec<PairingNews>, StoreError> {
        let of = of.to_string();
        whole(&mut self.connection, async |step| {
            let news = unheard(step, &of).await?;
            if let Some((last, _)) = news.last() {
                let sql = "UPDATE mailboxes SET pairings_seen = ?2 WHERE name = ?1";
                step.execute(sql, (of.as_str(), *last)).await?;
            }
            Ok(news.into_iter().map(|(_, news)| news).collect())
        })
        .await
    }

    /// By label.
    pub async fn machines(&self) -> Result<Vec<Paired>, StoreError> {
        let sql = "SELECT label, machine, link, address, since FROM machines ORDER BY label";
        let mut rows = self.connection.query(sql, ()).await?;
        let mut machines = Vec::new();
        while let Some(row) = rows.next().await? {
            machines.push(Paired {
                label: parsed(row.get(0)?)?,
                partner: Partner {
                    machine: parsed(row.get(1)?)?,
                    link: link_in(&row, 2)?,
                    address: parsed(row.get(3)?)?,
                },
                since: row.get(4)?,
            });
        }
        Ok(machines)
    }
}

/// A message is signed for one machine key, so a machine with another one never takes the place of a
/// paired one: it could not read what waits.
async fn keep(
    connection: &Connection,
    now: i64,
    own: &MachineKey,
    label: &MachineName,
    partner: &Partner,
) -> Result<Pairing, StoreError> {
    if partner.machine == *own {
        return Ok(Pairing::Itself);
    }
    let machine = partner.machine.to_string();
    let (name, link) = (label.to_string(), partner.link.to_vec());
    let sql = "SELECT label FROM machines WHERE machine <> ?1 AND (label = ?2 OR link = ?3)
        ORDER BY label LIMIT 1";
    let row = (machine.as_str(), name.as_str(), link.clone());
    let mut rows = connection.query(sql, row).await?;
    if let Some(row) = rows.next().await? {
        return Ok(Pairing::Taken(parsed(row.get(0)?)?));
    }
    drop(rows);

    let sql = "SELECT label, link FROM machines WHERE machine = ?1";
    let mut rows = connection.query(sql, (machine.as_str(),)).await?;
    let known: Option<(String, [u8; 32])> = match rows.next().await? {
        Some(row) => Some((row.get(0)?, link_in(&row, 1)?)),
        None => None,
    };
    drop(rows);
    let row = (
        machine.as_str(),
        name.as_str(),
        link,
        partner.address.to_string(),
    );
    // Another link key may be another device in its place, so the pairing counts as new.
    let again = known
        .as_ref()
        .is_some_and(|known| *known != (name.clone(), partner.link));
    if known.is_some() {
        let sql = "UPDATE machines SET label = ?2, link = ?3, address = ?4,
            since = CASE WHEN ?6 THEN ?5 ELSE since END WHERE machine = ?1";
        let row = (row.0, row.1, row.2, row.3, now, again);
        connection.execute(sql, row).await?;
    } else {
        let sql = "INSERT INTO machines (machine, label, link, address, since)
            VALUES (?1, ?2, ?3, ?4, ?5)";
        let row = (row.0, row.1, row.2, row.3, now);
        connection.execute(sql, row).await?;
    }
    if known != Some((name, partner.link)) {
        let reason = if known.is_some() { "again" } else { "" };
        note(
            connection,
            now,
            "paired",
            reason,
            machine,
            &partner.link,
            label,
        )
        .await?;
    }
    let before = known.map(|(_, link)| link);
    Ok(Pairing::Done {
        before: before.filter(|link| *link != partner.link),
    })
}

/// In the history. The row of a pairing has the link key where others have a message's id.
async fn note(
    connection: &Connection,
    now: i64,
    kind: &str,
    reason: &str,
    machine: String,
    link: &[u8; 32],
    label: &MachineName,
) -> Result<(), StoreError> {
    let subject = Subject {
        id: HEXLOWER.encode(link),
        machine,
        to: label.to_string(),
        ..Subject::default()
    };
    history::add(connection, now, kind, reason, vec![subject]).await
}

/// With the position of each step in the history. Turso would read the history from that position on,
/// so this names the index, which has the same words.
pub async fn unheard(
    connection: &Connection,
    of: &str,
) -> Result<Vec<(i64, PairingNews)>, StoreError> {
    let sql = "SELECT position, at, kind, reason, machine, to_session FROM history INDEXED BY history_pairings
        WHERE kind IN ('paired', 'unpaired')
        AND position > (SELECT pairings_seen FROM mailboxes WHERE name = ?1) ORDER BY position";
    let mut rows = connection.query(sql, (of,)).await?;
    let mut news = Vec::new();
    while let Some(row) = rows.next().await? {
        let (kind, reason): (String, String) = (row.get(2)?, row.get(3)?);
        let change = match (kind.as_str(), reason.as_str()) {
            ("unpaired", _) => Change::Unpaired,
            (_, "again") => Change::Again,
            _ => Change::Paired,
        };
        let pairing = PairingNews {
            change,
            label: parsed(row.get(5)?)?,
            machine: parsed(row.get(4)?)?,
            at: row.get(1)?,
        };
        news.push((row.get(0)?, pairing));
    }
    Ok(news)
}

/// The secret is random and long, so nobody finds it from this.
fn hash(secret: &[u8; 16]) -> Vec<u8> {
    let mut hasher = blake3::Hasher::new();
    hasher.update(LABEL);
    hasher.update(secret);
    hasher.finalize().as_bytes().to_vec()
}

fn link_in(row: &Row, column: usize) -> Result<[u8; 32], StoreError> {
    row.get::<Vec<u8>>(column)?
        .try_into()
        .map_err(|_| unreadable())
}
