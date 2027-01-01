//! The MCP server of one session. It keeps nothing but a connection to the node, and how the last messages
//! of the session began.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use bark_node::{
    AgentName, Client, ClientError, Folders, NOT_KNOWN, Renamed, Reply, Request, SessionName,
    Starters, Unwoken, Writer, named_now, unexpected, went_to,
};
use rmcp::RoleServer;
use rmcp::service::RequestContext;
use tokio::sync::Mutex;
use tokio::time::{sleep, timeout};

use crate::{agents, starter};

mod arrival;
mod files;
mod input;
mod look_up;
mod own;
mod shown;
mod tools;
mod wake;

/// How long the node may take to start.
const PATIENCE: Duration = Duration::from_secs(10);

/// What the first handshake of a session said about its agent program: bark's word for it, or `None` for a
/// program that bark does not know. Empty before the handshake. A later handshake changes nothing.
type Said = Arc<OnceLock<Option<AgentName>>>;

/// What the agent does not know yet about its mailbox. Not in `Session`, because that is locked while the node
/// is asked, and an answer that is ready must not wait for the next one.
#[derive(Clone, Default)]
struct News(Arc<std::sync::Mutex<Unheard>>);

#[derive(Default)]
struct Unheard {
    /// The session moved to the background with it.
    went_on: bool,
    /// Its mailbox has another name now, in words for the agent.
    named: Option<String>,
}

impl News {
    fn unheard(&self) -> MutexGuard<'_, Unheard> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[tokio::main(flavor = "current_thread")]
pub async fn serve() -> Result<(), Box<dyn std::error::Error>> {
    let news = News::default();
    let said = Said::default();
    let seen = Arc::new(wake::Seen::default());
    let closed = input::Closed::default();
    let folders = Folders::locate(|name| std::env::var_os(name))?;
    let folder = starter::folder()?;
    let works_in = files::WorksIn::now(folder.clone());
    let session = Arc::new(Mutex::new(Session {
        folders: folders.clone(),
        program: std::env::current_exe()?,
        folder,
        starters: starter::starters(),
        closed: closed.clone(),
        name: None,
        moved: None,
        conversation: Conversation::default(),
        news: news.clone(),
        agent: Arc::clone(&said),
        wake: Arc::clone(&seen),
        used_after: None,
        client: None,
    }));
    // `claude -p` gets a mailbox when it calls a tool. Before, it could take the one of a session that
    // is closed now.
    if starter::is_interactive() {
        tokio::spawn(stay(Arc::clone(&session), Arc::clone(&seen)));
    }
    let served = tools::serve(
        session,
        folders,
        works_in,
        news,
        said,
        Arc::clone(&seen),
        closed,
    )
    .await;
    seen.end().await;
    served
}

/// Keeps the session in its mailbox, before it calls a tool and after the node was started again.
/// Otherwise nothing could wake it. If this fails, the next call tells why.
///
/// It does not wait for the handshake, which may come seconds later: until it has entered, nobody can
/// wake the session or write to it, and a message to everybody passes it by.
async fn stay(session: Arc<Mutex<Session>>, seen: Arc<wake::Seen>) {
    loop {
        let mut node = watch(&session).await;
        seen.says_that_no_hook_came(&mut node).await;
        node.closed().await;
        sleep(AGAIN).await;
    }
}

/// Before a session without a mailbox tries again by itself. When a call of it got one meanwhile, that is sooner.
const PAUSE: Duration = Duration::from_secs(30);
/// After the connection was lost.
const AGAIN: Duration = Duration::from_secs(1);

/// Waits until the session is in its mailbox, and gives a connection to the node that is not the one of the
/// session: that one is in use during calls.
async fn watch(session: &Mutex<Session>) -> Client {
    // From before it tries, so that no mailbox is missed.
    let mut entered = session.lock().await.wake.enters();
    loop {
        if let Some(node) = enters(session).await {
            return node;
        }
        tokio::select! {
            _ = entered.changed() => {}
            () = sleep(PAUSE) => {}
        }
    }
}

/// `None` if the session has no mailbox now, or if it moved away.
async fn enters(session: &Mutex<Session>) -> Option<Client> {
    // Nobody works here any more then, and other sessions would write to nobody.
    let moved_to = moved_to().await;
    let mut session = session.lock().await;
    if moved_to.is_some() && moved_to != session.used_after {
        return None;
    }
    let entered = match session.ask(&Request::Who, || false).await {
        Ok(_) => true,
        Err(Failure::Moved { to, .. }) => {
            session.moved = Some(to);
            true
        }
        Err(_) => false,
    };
    match entered {
        true => Client::connect(&session.folders).await.ok(),
        false => None,
    }
}

const HELP: &str = "You can call it again. If it keeps failing, ask your user to run `bark status`. \
It names the log of the node. If none runs, `bark node` in a terminal shows why.";

/// For the user, because no agent can do it.
const RECONNECT: &str = "Ask your user to reconnect bark's MCP server in this session (in Claude Code: \
`/mcp reconnect bark`)";

fn why(error: &ClientError) -> String {
    match error {
        ClientError::OtherVersion => format!(
            "the node and the bark tools of this session are different versions. No message is lost. \
            {RECONNECT}. If that does not help, the node is the older one, and `bark restart` starts the new one"
        ),
        error => format!("{error}. {HELP}"),
    }
}

/// Why a request has no answer.
#[derive(Debug, thiserror::Error)]
enum Failure {
    #[error("Nothing was done: {}", why(.0))]
    Undone(ClientError),
    #[error("It is not certain whether this was done: {}", why(.0))]
    Uncertain(ClientError),
    /// The node said that it does not know the request. `asked` if another one had heard it before.
    #[error("{}: the node that runs is an older bark than the tools of this session, and does not know this call. \
        Calling again does not help. Ask your user to run `bark restart`. No message is lost.", match asked {
        true => "It is not certain whether this was done",
        false => "Nothing was done",
    })]
    Older { asked: bool },
    #[error("The call was cancelled, and nothing was done.")]
    Cancelled,
    #[error("Another session has your mailbox now, with the messages in it. You are {to}, and cannot answer or \
        acknowledge what you listed before. {}", match asked {
        true => "It is not certain whether this was done. If you were sending a message, it may have \
            arrived, and another call could send it twice. Otherwise call the tool again.",
        false => "Nothing was done. Call the tool again if you still want it.",
    })]
    Moved { to: SessionName, asked: bool },
}

/// Which conversation the session goes on with, for a program whose calls say that.
#[derive(Default)]
struct Conversation {
    /// By its last call.
    now: Option<String>,
    /// What the node heard last. When it was started again it hears that first, to give the same mailbox back.
    heard: Option<String>,
    /// The node has to hear it over this connection.
    is_new: bool,
}

struct Session {
    folders: Folders,
    program: PathBuf,
    /// Where the session works.
    folder: PathBuf,
    /// As they were when this began.
    starters: Option<Starters>,
    /// Its input. The session is over then.
    closed: input::Closed,
    /// The mailbox it had last, to get the same one back.
    name: Option<SessionName>,
    /// It came back to another mailbox, and the agent does not know yet.
    moved: Option<SessionName>,
    conversation: Conversation,
    news: News,
    /// Shared, because the handshake does not wait for `Session` either.
    agent: Said,
    /// Hears when the session has got a mailbox.
    wake: Arc<wake::Seen>,
    /// The job to which its session had moved when it last got a mailbox. So somebody uses it again.
    used_after: Option<String>,
    client: Option<Client>,
}

impl Session {
    /// Its call says that it is from this conversation. It may change while the session runs. Where a hook says it too, the
    /// node may have heard of another one since the last call, so it hears it before each: a call must not get the mail of
    /// another conversation.
    fn is_in(&mut self, conversation: String, hook_names: bool) {
        let conversation = Some(conversation);
        if hook_names || self.conversation.now != conversation {
            self.conversation.now = conversation;
            self.conversation.is_new = true;
        }
    }

    /// For the agent.
    async fn call(
        &mut self,
        request: &Request,
        context: &RequestContext<RoleServer>,
    ) -> Result<Reply, Failure> {
        if context.ct.is_cancelled() {
            return Err(Failure::Cancelled);
        }
        if let Some(to) = self.moved.take() {
            return Err(Failure::Moved { to, asked: false });
        }
        // Any other request is done at once. Files are copied for a while, and must not go out after a stop.
        let stops = async {
            match request {
                Request::SendFiles { .. } => context.ct.cancelled().await,
                _ => std::future::pending().await,
            }
        };
        let answer = tokio::select! {
            answer = self.ask(request, || context.ct.is_cancelled()) => Some(answer),
            () = stops => None,
        };
        match answer {
            Some(answer) => answer,
            None => Err(self.hangs_up().await),
        }
    }

    /// After a call that was cut short, which has closed the connection: so the node drops what it was doing. The session
    /// goes back to its mailbox at once, since nothing wakes it without.
    async fn hangs_up(&mut self) -> Failure {
        if let Err(Failure::Moved { to, .. }) = self.ask(&Request::Who, || false).await {
            self.moved = Some(to);
        }
        // It may have been done just before.
        failed(std::io::Error::other("the call was cancelled").into(), true)
    }

    /// If the node is gone, it is started again and asked again. No request does more when it is
    /// carried out twice. A cancelled call stops before it asks.
    async fn ask(
        &mut self,
        request: &Request,
        cancelled: impl Fn() -> bool,
    ) -> Result<Reply, Failure> {
        let mut asked = false;
        let mut older = None;
        // Then it does not matter whether a node has done it.
        let reads = only_reads(request);
        // Not in `self` meanwhile, so that after a failure or a cancelled call it is closed.
        if let Some(client) = self.client.take() {
            if cancelled() {
                self.client = Some(client);
                return Err(Failure::Cancelled);
            }
            match self.names(client).await {
                Ok(client) => match self.ask_over(client, request, &mut older).await {
                    Ok(reply) => return known(reply, asked),
                    // It would say the same again.
                    Err(error @ ClientError::OtherVersion) => return Err(failed(error, !reads)),
                    Err(_) => asked = !reads,
                },
                Err(error @ ClientError::OtherVersion) => return Err(failed(error, false)),
                Err(_) => {}
            }
        }
        let before = self.name.clone();
        // The next session of the conversation may have its mailbox now. This one would get another one, and nobody would
        // read there. Nobody reads this answer either.
        if before.is_some() && self.closed.is_so() {
            let why = std::io::ErrorKind::BrokenPipe.into();
            return Err(failed(ClientError::Lost(why), asked));
        }
        let entered = self.enter().await;
        let (mut client, name) = entered.map_err(|error| failed(error, asked))?;
        if cancelled() {
            self.client = Some(client);
            return Err(Failure::Cancelled);
        }
        // What was asked was meant for the other mailbox. Unless it was renamed just before the node
        // stopped.
        let renamed = matches!(request, Request::Rename(to) if *to == name);
        if let Some(before) = before
            && before != name
            && !renamed
        {
            if !is_back(&mut client).await {
                self.client = Some(client);
                return Err(Failure::Moved { to: name, asked });
            }
            // A hook would have told the agent, but the node may have stopped before that.
            self.news.unheard().named = Some(named_now(&name));
        }
        let named = self.names(client).await;
        let client = named.map_err(|error| failed(error, asked))?;
        let request = older.as_ref().unwrap_or(request);
        match self.ask_over(client, request, &mut None).await {
            Ok(reply) => known(reply, asked),
            Err(error) => Err(failed(error, !reads)),
        }
    }

    /// Before a request the node hears from which conversation it comes, if it has not yet. That may have another
    /// mailbox, and what is asked is meant for that one.
    async fn names(&mut self, mut client: Client) -> Result<Client, ClientError> {
        if !self.conversation.is_new {
            return Ok(client);
        }
        let Some(conversation) = self.conversation.now.clone() else {
            return Ok(client);
        };
        let asked = Request::Conversation(conversation.clone());
        // An older node says that it does not know this, and the session stays where it is.
        if let Reply::Entered(name) = client.ask(&asked).await? {
            self.name = Some(name.clone());
            self.news.unheard().named = Some(went_to(&name));
        }
        self.conversation.heard = Some(conversation);
        self.conversation.is_new = false;
        Ok(client)
    }

    /// Goes on with this connection, unless it is lost. Then `older` is the request as an older node may have kept it.
    async fn ask_over(
        &mut self,
        mut client: Client,
        request: &Request,
        older: &mut Option<Request>,
    ) -> Result<Reply, ClientError> {
        let asked = client.ask(request).await;
        match asked {
            Ok(_) | Err(ClientError::OtherVersion) => self.client = Some(client),
            Err(_) => *older = client.older(),
        }
        let reply = asked?;
        // The old name would find the mailbox too, but only for some days.
        if let (Request::Rename(name), Reply::Renamed(Renamed::Done)) = (request, &reply) {
            self.name = Some(name.clone());
        }
        // A hook may have renamed it.
        if let Reply::Who { name, .. } | Reply::Mailboxes { own: (name, _), .. } = &reply {
            self.name = Some(name.clone());
        }
        Ok(reply)
    }

    /// The first handshake has come. A session that entered before it has a mailbox that does not say
    /// yet which agent program it is: the node hears it now, over the connection that has the mailbox.
    /// Whatever the node answers: an older one says that it does not know the request, and reads on.
    /// Without a connection there is nothing to do, since the session says it when it enters.
    async fn says(&mut self) {
        let Some(agent) = self.agent.get().cloned().flatten() else {
            return;
        };
        let Some(client) = self.client.take() else {
            return;
        };
        let _ = self
            .ask_over(client, &Request::Agent(agent), &mut None)
            .await;
    }

    async fn enter(&mut self) -> Result<(Client, SessionName), ClientError> {
        let mut client = Client::connect_or_start(&self.folders, &self.program, PATIENCE).await?;
        let window = tokio::task::spawn_blocking(starter::window)
            .await
            .ok()
            .flatten();
        // If the handshake comes later, `says` tells this node.
        let agent = self.agent.get().cloned().flatten();
        let Conversation { now, heard, .. } = &self.conversation;
        let first = heard.as_ref().or(now.as_ref()).cloned();
        let conversation = first.or_else(starter::conversation);
        self.conversation.is_new = true;
        let enter = Request::Enter {
            folder: self.folder.clone().into(),
            before: self.name.clone(),
            is_certain: starter::is_only_for(conversation.as_deref()),
            conversation,
            window,
            shares_parent: agent.as_ref().is_some_and(agents::shares_parent),
            starters: self.starters,
            agent,
        };
        let name = match client.ask(&enter).await? {
            Reply::Entered(name) => name,
            Reply::WentOn(name) => {
                self.news.unheard().went_on = true;
                name
            }
            other => return Err(unexpected(other)),
        };
        self.used_after = moved_to().await;
        self.name = Some(name.clone());
        self.wake.entered();
        Ok((client, name))
    }
}

/// How long an answer waits for what only makes it better.
const ASIDE: Duration = Duration::from_secs(1);

/// The sessions that nothing wakes. None from a node that is too old to say it, or that does not say it soon: it may
/// be writing, and what the agent asked for is done. Over a connection of its own, because one that is cut short is
/// of no use any more, and the session has its mailbox over the other.
async fn unwoken(folders: &Folders) -> HashMap<SessionName, Unwoken> {
    let asked = async {
        let mut node = Client::connect(folders).await?;
        node.ask(&Request::Unwoken).await
    };
    match timeout(ASIDE, asked).await {
        Ok(Ok(Reply::Unwoken(all))) => all.into_iter().collect(),
        _ => HashMap::new(),
    }
}

/// Those of them whose name belongs to another mailbox now. None if the node cannot say it soon, or is too old to know. Over
/// a connection of its own, as [`unwoken`]. The node itself waits for other machines as long as `ASIDE`.
async fn new_owners(folders: &Folders, writers: Vec<Writer>) -> Vec<Writer> {
    if writers.is_empty() {
        return Vec::new();
    }
    let asked = async {
        let mut node = Client::connect(folders).await?;
        node.ask(&Request::NewOwners(writers)).await
    };
    match timeout(ASIDE * 2, asked).await {
        Ok(Ok(Reply::NewOwners(all))) => all,
        _ => Vec::new(),
    }
}

/// Whether it may have been done, if it was `asked`.
fn failed(error: ClientError, asked: bool) -> Failure {
    match asked {
        true => Failure::Uncertain(error),
        false => Failure::Undone(error),
    }
}

fn known(reply: Reply, asked: bool) -> Result<Reply, Failure> {
    match reply {
        Reply::Failed(why) if why.starts_with(NOT_KNOWN) => Err(Failure::Older { asked }),
        reply => Ok(reply),
    }
}

/// Not `Inbox`: it notes what it has listed.
fn only_reads(request: &Request) -> bool {
    matches!(
        request,
        Request::Who | Request::Mailboxes | Request::Elsewhere | Request::MailboxesElsewhere
    )
}

async fn moved_to() -> Option<String> {
    let moved_to = tokio::task::spawn_blocking(starter::moved_to).await;
    moved_to.ok().flatten()
}

/// Whether it is in a mailbox of its own, which a hook has renamed meanwhile.
async fn is_back(client: &mut Client) -> bool {
    matches!(client.ask(&Request::IsBack).await, Ok(Reply::IsBack(true)))
}
