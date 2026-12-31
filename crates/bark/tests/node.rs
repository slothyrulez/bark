//! The node as a real process: started on demand, stopped, killed.

mod place;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use bark_node::{ALREADY_RUNNING, Client, ClientError, Presence, Reply, Request, Sent, Waiting};
use bark_proto::{MessageId, SessionName, Text};
use bark_testkit::process;
use bark_testkit::wait::{DEADLINE, poll_for, poll_until};
use place::{BARK, Place, ask};
use rustix::process::{Pid, Signal, getpgid, getsid, kill_process, test_kill_process};

async fn enter(place: &Place, folder: &str) -> (Client, SessionName) {
    let mut client = Client::connect(&place.folders).await.unwrap();
    let request = Request::Enter {
        folder: folder.into(),
        before: None,
        conversation: None,
        window: None,
        agent: None,
        shares_parent: false,
        starters: None,
        is_certain: false,
    };
    match ask(&mut client, &request).await {
        Reply::Entered(name) => (client, name),
        other => panic!("{other:?}"),
    }
}

async fn send(client: &mut Client, to: &str, text: &str) -> Sent {
    let request = Request::Send {
        to: vec![(to.parse().unwrap(), MessageId::random())],
        text: Text::from(text),
        content_type: None,
        in_reply_to: None,
        forward: None,
        no_hurry: false,
        quiet: Vec::new(),
    };
    match ask(client, &request).await {
        Reply::Sent { outcomes, .. } => outcomes[0].state,
        other => panic!("{other:?}"),
    }
}

async fn inbox(client: &mut Client) -> Vec<Waiting> {
    match ask(client, &Request::Inbox { after: 0 }).await {
        Reply::Inbox { page, .. } => page.messages,
        other => panic!("{other:?}"),
    }
}

fn pid(child: &Child) -> Pid {
    Pid::from_child(child)
}

#[tokio::test]
async fn several_first_clients_start_one_node_together() {
    let place = Place::new();
    let (a, b, c, d) = tokio::join!(
        place.session("/src/a"),
        place.session("/src/b"),
        place.session("/src/c"),
        place.session("/src/d"),
    );
    place.the_node();
    let mut clients = [a, b, c, d];
    for client in &mut clients {
        assert_eq!(send(client, "a", "hello").await, Sent::Delivered);
    }
    assert_eq!(inbox(&mut clients[0]).await.len(), 4);
}

#[tokio::test]
#[cfg_attr(not(target_os = "linux"), ignore = "it reads /proc")]
async fn a_node_started_on_demand_leaves_its_starter() {
    let place = Place::new();
    let client = place.session("/src/web").await;
    let node = place.the_node();
    let own = getsid(None).unwrap();
    assert_eq!(getsid(Some(node)).unwrap(), node);
    assert_eq!(getpgid(Some(node)).unwrap(), node);
    assert_ne!(getsid(Some(node)).unwrap(), own);
    let folder = fs::read_link(format!("/proc/{}/cwd", node.as_raw_nonzero())).unwrap();
    assert_eq!(folder, Path::new("/"));
    drop(client);
    assert!(Client::connect(&place.folders).await.is_ok());
}

/// As under systemd. There is nothing to leave.
#[tokio::test]
#[cfg_attr(not(target_os = "linux"), ignore = "it needs setsid")]
async fn in_the_background_one_that_leads_its_session_stays_in_it() {
    let place = Place::new();
    let mut command = Command::new("setsid");
    command.args([BARK, "node", "--background"]);
    command.envs(place.environment());
    let mut node = command.stderr(Stdio::null()).spawn().unwrap();
    let until = Instant::now() + DEADLINE;
    while Client::connect(&place.folders).await.is_err() {
        assert!(Instant::now() < until, "the node did not start");
        tokio::time::sleep(bark_testkit::wait::INTERVAL).await;
    }
    assert_eq!(place.the_node(), pid(&node), "this one, and no other");
    assert_eq!(getsid(Some(pid(&node))).unwrap(), pid(&node));
    kill_process(pid(&node), Signal::TERM).unwrap();
    process::ended(&mut node);
}

/// As when somebody types it in a shell. It cannot leave the terminal, so it says so and does not run on in it.
#[test]
fn in_the_background_one_that_cannot_leave_its_session_does_not_run() {
    let place = Place::new();
    let mut command = Command::new(BARK);
    command
        .args(["node", "--background"])
        .envs(place.environment());
    command.process_group(0);
    let ran = process::run(&mut command);
    assert_eq!(ran.status.code(), Some(1), "{ran:?}");
    let said = String::from_utf8(ran.stderr).unwrap();
    assert!(said.contains("not permitted"), "{said}");
    assert!(!place.folders.socket().exists());
}

/// As in some containers. For the kernel its session has the number 0 there, which is no process.
#[test]
#[ignore = "it needs bubblewrap, and a kernel that lets it make namespaces"]
fn in_the_background_it_runs_where_the_leader_of_its_session_is_not_seen() {
    let place = Place::new();
    place.folders.prepare().unwrap();
    let mut command = Command::new("bwrap");
    command.args(["--dev-bind", "/", "/", "--unshare-pid", "--die-with-parent"]);
    command.args([BARK, "node", "--background"]);
    let mut node = command.envs(place.environment()).spawn().unwrap();
    // Nobody out here can connect: a node trusts only processes that it sees.
    let socket = place.folders.socket();
    poll_until("the node listens", || {
        let ended = node.try_wait().unwrap();
        assert_eq!(ended, None, "it does not run");
        socket.exists()
    });
    node.kill().unwrap();
    node.wait().unwrap();
}

/// There, as a job of a shell: it leads its group, so it cannot leave the session.
#[test]
#[ignore = "it needs bubblewrap, and a kernel that lets it make namespaces"]
fn in_the_background_a_job_of_a_shell_does_not_run_there_either() {
    let place = Place::new();
    let mut command = Command::new("bwrap");
    command.args(["--dev-bind", "/", "/", "--unshare-pid", "--die-with-parent"]);
    let job = "set -m; \"$0\" node --background & wait $!";
    command.args(["bash", "-c", job, BARK]);
    let ran = process::run(command.envs(place.environment()));
    assert_eq!(ran.status.code(), Some(1), "{ran:?}");
    let said = String::from_utf8(ran.stderr).unwrap();
    assert!(said.contains("not permitted"), "{said}");
}

/// It cannot tell who asks, or whether that has ended.
#[tokio::test]
#[ignore = "it needs bubblewrap, and a kernel that lets it make namespaces"]
async fn a_node_that_cannot_look_at_processes_lets_everybody_in() {
    let place = Place::new();
    place.folders.prepare().unwrap();
    let mut command = Command::new("bwrap");
    command.args([
        "--dev-bind",
        "/",
        "/",
        "--tmpfs",
        "/proc",
        "--die-with-parent",
    ]);
    command.args([BARK, "node"]);
    let mut node = command.envs(place.environment()).spawn().unwrap();
    poll_until("the node listens", || {
        assert_eq!(node.try_wait().unwrap(), None, "it does not run");
        place.folders.socket().exists()
    });
    let _web = place.session("/src/web").await;
    node.kill().unwrap();
    node.wait().unwrap();
}

#[tokio::test]
async fn a_second_node_says_why_it_stops() {
    let place = Place::new();
    let mut first = place.node().await;
    let Output { status, stderr, .. } = process::run(&mut place.command());
    let said = String::from_utf8_lossy(&stderr);
    assert_eq!(status.code(), Some(ALREADY_RUNNING.into()), "{said}");
    assert!(said.contains("another node runs already"), "{said}");
    assert!(first.try_wait().unwrap().is_none());
    assert!(Client::connect(&place.folders).await.is_ok());
    first.kill().unwrap();
    first.wait().unwrap();
}

#[tokio::test]
async fn a_signal_stops_it_cleanly() {
    for signal in [Signal::TERM, Signal::INT, Signal::HUP] {
        let place = Place::new();
        let mut node = place.node().await;
        let _client = place.session("/src/web").await;
        kill_process(pid(&node), signal).unwrap();
        assert!(process::ended(&mut node).success(), "{signal:?}");
        assert!(!place.folders.socket().exists(), "{signal:?}");
    }
}

#[tokio::test]
async fn after_a_hard_kill_the_next_client_starts_it_again_and_nothing_is_lost() {
    let place = Place::new();
    let mut node = place.node().await;
    let mut api = place.session("/src/api").await;
    let web = place.session("/src/web").await;
    assert_eq!(send(&mut api, "web", "hello").await, Sent::Delivered);
    node.kill().unwrap();
    node.wait().unwrap();
    assert!(place.folders.socket().exists(), "nobody could tidy up");
    drop((api, web));

    let mut web = place.session("/src/web").await;
    let waiting = inbox(&mut web).await;
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].message.text.as_str(), "hello");
}

/// A client is killed at any moment of a request: the others go on, and what the node took is whole.
#[tokio::test]
async fn a_client_killed_in_the_middle_of_a_request_harms_nobody() {
    let place = Place::new();
    let mut web = place.session("/src/web").await;
    let hello = r#"{"enter":{"folder":{"Unix":[47,97]},"before":null}}"#;
    let send = Request::Send {
        to: vec![("web".parse().unwrap(), MessageId::random())],
        text: Text::from("hello"),
        content_type: None,
        in_reply_to: None,
        forward: None,
        no_hurry: false,
        quiet: Vec::new(),
    };
    let request = serde_json::to_string(&send).unwrap() + "\n";
    // Like the real client, it waits for the answer to one request before it sends the next.
    let script = "import socket,sys,time\ns=socket.socket(socket.AF_UNIX)\ns.settimeout(20)\ns.connect(sys.argv[1])\n\
        s.sendall(sys.argv[2].encode()+b'\\n')\ns.makefile().readline()\n\
        s.sendall(sys.argv[3].encode())\nprint('asked',flush=True)\ntime.sleep(60)";
    for cut in [0, 10, request.len() - 1, request.len()] {
        let mut client = Command::new("python3")
            .args(["-c", script])
            .arg(place.folders.socket())
            .arg(hello)
            .arg(&request[..cut])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut said = client.stdout.take().unwrap();
        std::io::Read::read_exact(&mut said, &mut [0; 5]).unwrap();
        client.kill().unwrap();
        client.wait().unwrap();
        // The node sees that it has left after it has done everything the client had asked for.
        let until = Instant::now() + process::LIMIT;
        let left = Reply::Who {
            name: "web".parse().unwrap(),
            others: vec![("a".parse().unwrap(), Presence::Away)],
        };
        while ask(&mut web, &Request::Who).await != left {
            assert!(Instant::now() < until, "it is still there");
            tokio::time::sleep(bark_testkit::wait::INTERVAL).await;
        }
        let expected = usize::from(cut == request.len());
        assert_eq!(inbox(&mut web).await.len(), expected, "cut at {cut}");
    }
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

/// Whoever started it is not there any more to read what it says.
#[tokio::test]
#[cfg_attr(not(target_os = "linux"), ignore = "it reads /proc")]
async fn in_the_background_it_keeps_its_log_in_a_file() {
    let place = Place::new();
    place.folders.prepare().unwrap();
    let open = fs::Permissions::from_mode(0o755);
    fs::set_permissions(&place.folders.config, open).unwrap();
    place.session("/src/web").await;
    let log = place.folders.log();
    let said = poll_for("it says that others can open a folder", || {
        Some(read(&log)).filter(|said| said.contains("other users can open"))
    });
    assert!(said.starts_with("20"), "it begins with the time: {said}");
    let mode = fs::metadata(&log).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    // So the words of a crash get there too.
    let node = place.the_node().as_raw_nonzero();
    let stderr = fs::read_link(format!("/proc/{node}/fd/2")).unwrap();
    assert_eq!(stderr, log.canonicalize().unwrap());
}

#[tokio::test]
#[cfg_attr(not(target_os = "linux"), ignore = "it reads /proc")]
async fn its_log_does_not_grow_without_end() {
    const MIB: usize = 1024 * 1024;
    let place = Place::new();
    place.folders.prepare().unwrap();
    let (log, old) = (place.folders.log(), place.folders.old_log());
    let length = |path: &Path| fs::metadata(path).map_or(0, |file| file.len() as usize);
    let fill = |with: &str| {
        let mut file = bark_node::open_private(&log).unwrap();
        file.set_len(0).unwrap();
        std::io::Write::write_all(&mut file, with.repeat(MIB + 1).as_bytes()).unwrap();
    };
    fill("a");
    let _web = place.session("/src/web").await;
    poll_until("it begins a new file when it starts", || {
        length(&old) > MIB && length(&log) < MIB
    });
    let node = place.the_node();
    poll_until("it writes there", || {
        let its = fs::read_link(format!("/proc/{}/fd/2", node.as_raw_nonzero())).unwrap();
        log.canonicalize().is_ok_and(|log| log == its)
    });

    fill("b");
    // Then it can accept no more connections, and says so.
    let files = fs::read_dir(format!("/proc/{}/fd", node.as_raw_nonzero())).unwrap();
    let limited = Command::new("prlimit")
        .args(["--pid", &node.as_raw_nonzero().to_string()])
        .arg(format!("--nofile={}:", files.count()))
        .status();
    assert!(limited.unwrap().success());
    let _more = tokio::net::UnixStream::connect(place.folders.socket()).await;
    // Without a file to spare, too.
    poll_until("it begins again while it runs", || {
        let said = read(&log);
        said.len() < MIB && said.contains("cannot accept a connection")
    });
}

/// A program in a folder of its own that ends with `code`: at once, or as soon as the file is there.
fn ends_with(folder: &Path, code: u8, waits: bool) -> (PathBuf, PathBuf) {
    let (program, go) = (folder.join("bark"), folder.join("bark.go"));
    let waits = match waits {
        true => r#"while [ ! -e "$0.go" ]; do sleep 0.01; done"#,
        false => "",
    };
    process::write_program(&program, &format!("#!/bin/sh\n{waits}\nexit {code}\n"));
    (program, go)
}

/// Two start a node at the same moment, in a place that never had one. One node gets the lock. The other
/// one ends and says that a node runs already, before the first one listens. Whoever asked has a node all
/// the same.
#[tokio::test]
async fn a_node_that_another_one_was_faster_than_counts_as_started() {
    let place = Place::new();
    place.folders.prepare().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let (program, _) = ends_with(folder.path(), ALREADY_RUNNING, false);
    let socket = place.folders.socket();
    let other = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        std::os::unix::net::UnixListener::bind(socket).unwrap()
    });
    let launched = bark_node::launch(&place.folders, &program).await;
    assert!(launched.unwrap().success());
    drop(other.join().unwrap());
}

/// Not for ever: a node that holds the lock and never listens is as good as none.
#[tokio::test]
async fn a_node_that_ended_for_another_one_that_never_answers_did_not_start() {
    let place = Place::new();
    place.folders.prepare().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let (program, _) = ends_with(folder.path(), ALREADY_RUNNING, false);
    let began = std::time::Instant::now();
    let launched = bark_node::launch(&place.folders, &program).await;
    assert_eq!(launched.unwrap().code(), Some(ALREADY_RUNNING.into()));
    let took = began.elapsed();
    assert!(took >= Duration::from_millis(1900), "{took:?}");
}

/// It said why on its way out. That another node answers, maybe an old one, does not make this one a success.
#[tokio::test]
async fn a_node_that_failed_did_not_start_also_when_another_one_answers() {
    let place = Place::new();
    place.folders.prepare().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let (program, go) = ends_with(folder.path(), 1, true);
    let mut launched = std::pin::pin!(bark_node::launch(&place.folders, &program));
    // It has started the program and waits, since no node answers.
    tokio::select! {
        biased;
        ended = &mut launched => panic!("{ended:?}"),
        () = std::future::ready(()) => {}
    }
    // Nothing of it runs while this thread sleeps. So it sees both at once: the program has ended, and
    // the other node answers.
    fs::write(go, "").unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let _other = std::os::unix::net::UnixListener::bind(place.folders.socket()).unwrap();
    assert_eq!(launched.await.unwrap().code(), Some(1));
}

/// The runtime folder may be wiped while the node runs.
#[tokio::test]
async fn a_client_that_cannot_reach_the_running_node_is_told_that_there_is_one() {
    let place = Place::new();
    let mut node = place.node().await;
    fs::remove_file(place.folders.socket()).unwrap();
    // The node that it starts looks for the other one for two seconds before it gives up.
    let mut patience = Duration::from_secs(3);
    let error = loop {
        match Client::connect_or_start(&place.folders, Path::new(BARK), patience).await {
            // The second one needs longer to start on a busy machine, and has not said anything yet.
            Err(ClientError::Silent) if patience < process::LIMIT => patience *= 2,
            Err(error) => break error.to_string(),
            Ok(_) => break format!("a second one runs, and the first: {:?}", node.try_wait()),
        }
    };
    assert!(error.contains("another node runs already"), "{error}");
    node.kill().unwrap();
    node.wait().unwrap();
}

#[tokio::test]
#[cfg_attr(not(target_os = "linux"), ignore = "it reads /proc")]
async fn when_no_more_connections_fit_the_others_are_not_slowed_down() {
    let place = Place::new();
    let mut node = place.node().await;
    let mut api = place.session("/src/api").await;
    // What programs get by default, and enough for the test itself.
    for (process, files) in [(node.id(), "1024"), (std::process::id(), "4096")] {
        let limited = Command::new("prlimit")
            .args(["--pid", &process.to_string(), &format!("--nofile={files}:")])
            .status();
        assert!(limited.unwrap().success());
    }
    let mut others = Vec::new();
    for _ in 0..1100 {
        let other = tokio::net::UnixStream::connect(place.folders.socket());
        others.push(other.await.unwrap());
    }
    for _ in 0..50 {
        assert!(inbox(&mut api).await.is_empty());
    }
    drop(others);
    place.session("/src/web").await;
    node.kill().unwrap();
    // Not by the clock, which a busy computer slows down too. The node takes fewer connections than it
    // has files for, and the rest wait their turn. If it took all, it would run out of files, and say so.
    let mut said = String::new();
    let mut log = node.stderr.take().unwrap();
    std::io::Read::read_to_string(&mut log, &mut said).unwrap();
    node.wait().unwrap();
    assert!(!said.contains("cannot accept a connection"), "{said}");
}

#[tokio::test]
async fn a_node_that_cannot_start_tells_its_client_why() {
    let place = Place::new();
    place.folders.prepare().unwrap();
    fs::write(place.folders.config.join("config.toml"), "no_such_key = 1").unwrap();
    let client = Client::connect_or_start(&place.folders, Path::new(BARK), DEADLINE);
    let error = client.await.unwrap_err();
    assert!(matches!(error, ClientError::Broken(_)), "{error}");
    assert!(error.to_string().contains("no_such_key"), "{error}");
    assert!(place.nodes().is_empty());
}

/// ssh waits until nobody holds them any more, and so does a script that reads what a command says.
#[tokio::test]
#[cfg_attr(not(target_os = "linux"), ignore = "it reads /proc")]
async fn a_node_in_the_background_does_not_keep_the_pipes_of_its_starter() {
    for has_log in [true, false] {
        let place = Place::new();
        place.folders.prepare().unwrap();
        if !has_log {
            fs::create_dir(place.folders.log()).unwrap();
        }
        let mut command = Command::new(BARK);
        command.arg("start-node").envs(place.environment());
        command.stdin(Stdio::piped());
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        // Waits for the end of the output, not only of the command.
        let ran = process::output(command.spawn().unwrap());
        assert!(ran.status.success(), "{ran:?}");
        let node = place.the_node().as_raw_nonzero();
        let is = |number| fs::read_link(format!("/proc/{node}/fd/{number}")).unwrap();
        let null = Path::new("/dev/null");
        let log = place.folders.log().canonicalize().unwrap_or_default();
        assert_eq!([is(0), is(1)], [null, null]);
        assert_eq!(is(2), if has_log { &log } else { null });
        assert!(Client::connect(&place.folders).await.is_ok());
    }
}

/// See `Place::environment`.
#[tokio::test]
async fn large_messages_need_no_temporary_folder() {
    let place = Place::new();
    let mut node = place.node().await;
    let (mut web, _) = enter(&place, "/src/web").await;
    let text = "x".repeat(100_000);
    for _ in 0..3 {
        assert_eq!(send(&mut web, "web", &text).await, Sent::Delivered);
    }
    let first = inbox(&mut web).await;
    assert_eq!(first[0].message.text, Text::from(text));
    node.kill().unwrap();
    node.wait().unwrap();
}

#[test]
fn the_helper_sees_processes() {
    assert!(test_kill_process(rustix::process::getpid()).is_ok());
    assert!(Place::new().nodes().is_empty());
}

/// Claude Code ends its hooks with all that they started, and one of them may start the node.
#[tokio::test]
#[cfg_attr(not(target_os = "linux"), ignore = "it reads /proc")]
async fn the_node_is_no_child_of_the_one_that_started_it() {
    let place = Place::new();
    let _client = place.session("/src/web").await;
    let node = place.the_node();
    poll_until("it belongs to nobody here", || {
        let mut pid = node.as_raw_nonzero().get();
        while pid > 1 && pid != std::process::id() as i32 {
            let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
            let (_, rest) = stat.rsplit_once(") ").unwrap();
            pid = rest.split(' ').nth(1).unwrap().parse().unwrap();
        }
        pid <= 1
    });
}

/// A user, or whatever starts bark, may let new files be open for everybody.
#[tokio::test]
async fn whatever_the_umask_is_nobody_else_can_open_what_it_makes() {
    fn all(folder: &Path, found: &mut Vec<(PathBuf, u32)>) {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let its = fs::symlink_metadata(&path).unwrap();
            found.push((path.clone(), its.permissions().mode() & 0o777));
            if its.is_dir() {
                all(&path, found);
            }
        }
    }
    let place = Place::new();
    let mut open = Command::new("sh");
    open.args(["-c", "umask 000; exec \"$0\" node --background", BARK]);
    open.envs(place.environment());
    open.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut node = open.spawn().unwrap();
    // A client that may start a node would start another one meanwhile, with the umask of the test.
    let until = Instant::now() + DEADLINE;
    while Client::connect(&place.folders).await.is_err() {
        assert!(Instant::now() < until, "the node did not start");
        tokio::time::sleep(bark_testkit::wait::INTERVAL).await;
    }
    let (mut web, _) = enter(&place, "/src/web").await;
    assert_eq!(send(&mut web, "web", "hello").await, Sent::Delivered);
    assert_eq!(place.the_node(), pid(&node), "this one, and no other");

    let folders = &place.folders;
    let mut found = Vec::new();
    for folder in [&folders.config, &folders.data, &folders.runtime] {
        let mode = fs::metadata(folder).unwrap().permissions().mode() & 0o777;
        found.push((folder.clone(), mode));
        all(folder, &mut found);
    }
    for file in [
        "store.key",
        "signing.key",
        "bark.db",
        "bark.db-wal",
        "node.sock",
    ] {
        assert!(
            found.iter().any(|(path, _)| path.ends_with(file)),
            "{file}: {found:?}"
        );
    }
    let open: Vec<_> = found.iter().filter(|(_, mode)| mode & 0o077 != 0).collect();
    assert!(open.is_empty(), "{open:?}");
    kill_process(pid(&node), Signal::TERM).unwrap();
    process::ended(&mut node);
}
