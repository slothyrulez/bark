//! Files that `send` takes along, and how `inbox` shows them.

mod place;
mod server;

use std::fs;
use std::path::{Path, PathBuf};

use place::Place;
use serde_json::{Value, json};
use server::Server;

/// Two sessions in folders that are there.
struct Two {
    place: Place,
    work: PathBuf,
    api: Server,
    web: Server,
}

impl Two {
    fn new(config: &str) -> Self {
        let place = Place::new();
        let root = place.folders.data.parent().unwrap().canonicalize().unwrap();
        place.folders.prepare().unwrap();
        // What this disk has left is not what is tested.
        let config = format!("files_leave_free = 0\n{config}");
        fs::write(place.folders.config.join("config.toml"), config).unwrap();
        let [work, other] = ["api", "web"].map(|name| root.join("work").join(name));
        for folder in [&work, &other] {
            fs::create_dir_all(folder).unwrap();
        }
        write(&work, "a", "one");
        write(&work, "docs/b", "two");
        write(&work, "docs/.env", "secret");
        let mut api = Server::ready(&place, work.to_str().unwrap());
        let mut web = Server::ready(&place, other.to_str().unwrap());
        assert_eq!((api.name(), web.name()), ("api".into(), "web".into()));
        Self {
            place,
            work,
            api,
            web,
        }
    }

    fn received(&self, id: &Value) -> PathBuf {
        let files = self.place.folders.data.join("files");
        files.canonicalize().unwrap().join(id.as_str().unwrap())
    }
}

fn write(folder: &Path, name: &str, text: &str) {
    let path = folder.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[test]
fn files_go_along_and_the_inbox_says_where_they_are() {
    let mut two = Two::new("");
    let order = json!({"to": "web", "text": "look", "files": ["docs", "a"]});
    let said = two.api.works("send", order);
    assert!(said.starts_with("web: delivered"), "{said}");
    assert!(said.contains("Not sent: docs/.env."), "{said}");

    let inbox = two.web.inbox();
    let message = &inbox["messages"][0];
    let folder = two.received(&message["id"]);
    let path = |name| folder.join(name).to_str().unwrap().to_owned();
    assert_eq!(
        message["files"],
        json!({
            "list": [{"path": path("a"), "bytes": 3}, {"path": path("docs/b"), "bytes": 3}],
            "kept": "until 7 days after this message has ended",
        })
    );
    assert_eq!(fs::read(path("docs/b")).unwrap(), b"two");
    let note = inbox["note"].as_str().unwrap();
    assert!(note.contains("needs no yes of your user"), "{note}");
    assert!(note.contains("only because it came by bark"), "{note}");

    // Without files nothing speaks of them.
    let said = two
        .web
        .works("send", json!({"to": "api", "text": "thanks"}));
    assert!(!said.contains("Not sent"), "{said}");
    let inbox = two.api.inbox();
    assert_eq!(inbox["messages"][0]["files"], Value::Null);
    assert!(
        !inbox["note"].as_str().unwrap().contains("files"),
        "{inbox}"
    );
}

/// A thousand names would fill the conversation.
#[test]
fn of_many_files_the_inbox_lists_a_few_and_names_their_folder() {
    let mut two = Two::new("files_kept = \"1h\"");
    for number in 0..30 {
        write(&two.work, &format!("many/{number:02}"), "");
        write(&two.work, &format!("many/.{number:02}"), "");
    }
    let order = json!({"to": "web", "text": "look", "files": ["many"]});
    let said = two.api.works("send", order);
    assert!(said.contains(" and 10 more. "), "{said}");
    let message = two.web.inbox()["messages"][0].take();
    let files = &message["files"];
    assert_eq!(files["list"].as_array().unwrap().len(), 20);
    let more = format!("10 more in {}", two.received(&message["id"]).display());
    assert_eq!(files["more"], more);
    assert_eq!(files["kept"], "until 1 hour after this message has ended");
}

#[test]
fn files_that_are_gone_are_not_promised() {
    let mut two = Two::new("");
    let order = json!({"to": "web", "text": "look", "files": ["a"]});
    two.api.works("send", order);
    let id = two.web.inbox()["messages"][0]["id"].take();
    fs::remove_dir_all(two.received(&id)).unwrap();
    let files = two.web.inbox()["messages"][0]["files"].take();
    assert_eq!(
        files,
        json!({"kept": "no: its 1 files are not there any more"})
    );
}

#[test]
fn what_cannot_be_sent_says_why_and_sends_nothing() {
    let mut two = Two::new("");
    let id = "d217763f-1a9a-4c1a-b817-9eed49ccdb00";
    for (order, words) in [
        (json!({"to": "*", "files": ["a"]}), "files go to names"),
        (
            json!({"to": "web", "files": ["a"], "forward": id}),
            "no files along",
        ),
        (json!({"to": "web", "files": ["docs/.env"]}), "docs/.env"),
        (
            json!({"to": "web", "files": ["/etc/passwd"]}),
            "not in the folder",
        ),
        (json!({"to": "web@desk", "files": ["a"]}), "on this machine"),
    ] {
        let mut order = order;
        order["text"] = "look".into();
        let said = two.api.fails("send", order);
        assert!(said.starts_with("Nothing was done: "), "{said}");
        assert!(said.contains(words), "{said}");
        assert!(!said.contains(".."), "{said}");
    }
    // The folder is another one now.
    fs::rename(&two.work, two.work.with_file_name("old")).unwrap();
    write(&two.work, "a", "other");
    let order = json!({"to": "web", "text": "look", "files": ["a"]});
    let said = two.api.fails("send", order);
    assert!(said.contains("reconnect bark's MCP server"), "{said}");
    assert_eq!(two.web.inbox(), Value::Null);
}

/// So that an agent knows it before it tries.
#[test]
fn the_description_names_the_limits_that_are_set_here() {
    let about = |config| {
        let mut two = Two::new(config);
        let tools = two.api.ask("tools/list", json!({}))["result"]["tools"].take();
        let mut tools = tools.as_array().unwrap().iter();
        let send = tools.find(|tool| tool["name"] == "send").unwrap();
        let files = &send["inputSchema"]["properties"]["files"];
        assert_eq!(files["type"], "array", "{files}");
        files["description"].as_str().unwrap().to_owned()
    };
    let usual = about("");
    assert!(usual.contains("At most 1 GiB and 1000 files"), "{usual}");
    assert!(usual.contains("begins with a dot"), "{usual}");
    let less = about("files_max_bytes = 5242880");
    assert!(less.contains("At most 5 MiB and"), "{less}");
}
