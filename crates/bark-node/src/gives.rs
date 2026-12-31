//! The files that other machines fetch from this one. They are read when they are asked for, from the folder that the
//! session worked in, beside the node.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use bark_files::{Fault, Folder, FolderId, Found, Given, Refusal, Rules, length};
use bark_link::{Giving, LinkError, No};
use bark_proto::{MachineKey, MessageId};
use bark_store::FilesFrom;
use tokio::sync::{Mutex, OwnedMutexGuard};
use tokio::task::{JoinSet, spawn_blocking};
use tokio::time::{Instant, sleep_until, timeout};

/// How often the other machine hears that the next piece takes a while. More often than once a second ends it.
const NOT_YET: Duration = Duration::from_secs(5);

/// What was made for the last message that a machine asked for. To make the hashes of a file takes as long as to read all
/// of it. So they stay when a connection breaks, and nobody makes them twice at once, however often a machine dials.
type Made = Arc<Mutex<Option<(MessageId, Given)>>>;

/// The files of a message, as they were when it was sent.
pub struct Files {
    pub message: MessageId,
    pub files: Vec<Found>,
    pub from: FilesFrom,
    pub rules: Rules,
}

#[derive(Default)]
pub struct Gives {
    made: HashMap<MachineKey, Made>,
    /// Each says whether the files are not any more what was sent.
    tasks: JoinSet<Option<(MachineKey, MessageId)>>,
}

impl Gives {
    /// Gives what is asked for, for as long as the message lives.
    pub fn give(&mut self, to: MachineKey, giving: Giving, files: Files, left: Duration) {
        let made = Arc::clone(self.made.entry(to).or_default());
        self.tasks.spawn(async move {
            let message = files.message;
            // Whoever takes a byte now and then would be waited for without an end.
            let gave = timeout(left, give(giving, files, made)).await;
            matches!(gave, Ok(Ok(End::Changed))).then_some((to, message))
        });
    }

    pub fn no(&mut self, giving: Giving, why: No) {
        self.tasks.spawn(async move {
            giving.no(why).await;
            None
        });
    }

    /// Nobody asks any more.
    pub fn stop(&mut self, machine: &MachineKey) {
        self.made.remove(machine);
    }

    /// The next message whose files have changed since it was sent. It can never arrive.
    pub async fn changed(&mut self) -> (MachineKey, MessageId) {
        loop {
            match self.tasks.join_next().await {
                Some(Ok(Some(changed))) => return changed,
                Some(_) => {}
                None => std::future::pending().await,
            }
        }
    }
}

enum End {
    Gave,
    Changed,
}

async fn give(mut giving: Giving, files: Files, made: Made) -> Result<End, LinkError> {
    let mut clock = Clock(Instant::now() + NOT_YET);
    let made = clock.waits(&mut giving, made.lock_owned()).await?;
    let files = Arc::new(files);
    let its = Arc::clone(&files);
    let opened = spawn_blocking(move || open(made, &its));
    let mut made = match clock
        .waits(&mut giving, opened)
        .await?
        .unwrap_or_else(|_| Err(None))
    {
        Ok(made) => made,
        Err(refusal) => return refused(giving, refusal).await,
    };
    while let Some(run) = giving.asked().await? {
        let file = usize::try_from(run.file).ok();
        let file = file.and_then(|file| files.files.get(file));
        for count in 0..run.pieces {
            let number = run.first.checked_add(count);
            let is_there =
                |number: &u32| file.is_some_and(|it| length(it.bytes, *number).is_some());
            // It asks for what was never offered. That is no fault of the files.
            let Some(number) = number.filter(is_there) else {
                return Ok(End::Gave);
            };
            let read = spawn_blocking(move || {
                let (_, given) = made.as_mut().ok_or(None)?;
                let piece = given.piece(run.file, number).map_err(Some)?;
                Ok((made, piece))
            });
            let read = clock.waits(&mut giving, read).await?;
            let piece;
            (made, piece) = match read.unwrap_or_else(|_| Err(None)) {
                Ok(read) => read,
                Err(refusal) => return refused(giving, refusal).await,
            };
            giving.give(&piece).await?;
        }
    }
    // The other machine has all of it.
    *made = None;
    Ok(End::Gave)
}

type Opened = OwnedMutexGuard<Option<(MessageId, Given)>>;

/// The error is none if bark is at fault.
fn open(mut made: Opened, files: &Files) -> Result<Opened, Option<Refusal>> {
    if made.as_ref().is_some_and(|(id, _)| *id == files.message) {
        return Ok(made);
    }
    *made = None;
    let from = &files.from;
    let folder = Folder::open(&from.folder, files.rules.clone()).map_err(Some)?;
    let is = FolderId {
        disk: from.disk,
        number: from.number,
    };
    // Asked of the open one: at its path there may be another by now.
    if folder.id().map_err(Some)? != is {
        return Err(Some(Fault::Changed.into()));
    }
    *made = Some((files.message, Given::new(folder, files.files.clone())));
    Ok(made)
}

/// What can be over soon only ends the connection: the other machine asks again.
async fn refused(giving: Giving, refusal: Option<Refusal>) -> Result<End, LinkError> {
    match refusal.map(|it| it.fault()) {
        Some(fault) if !fault.is_passing() => {
            giving.no(No::Changed).await;
            Ok(End::Changed)
        }
        _ => Ok(End::Gave),
    }
}

/// When to say next that it takes a while. One for the whole transfer, since the other machine counts that way.
struct Clock(Instant);

impl Clock {
    async fn waits<T>(
        &mut self,
        giving: &mut Giving,
        what: impl Future<Output = T>,
    ) -> Result<T, LinkError> {
        tokio::pin!(what);
        loop {
            tokio::select! {
                biased;
                done = &mut what => return Ok(done),
                () = sleep_until(self.0) => {
                    giving.not_yet().await?;
                    self.0 = Instant::now() + NOT_YET;
                }
            }
        }
    }
}
