//! What the log says of a message that a machine passes on as another's. Alone in this file, because it takes the
//! terminal of the whole process.

mod common;

use std::fs::{self, File};

use bark_proto::{MessageId, Refusal, SigningKey};

use common::*;

#[tokio::test]
async fn the_log_names_a_message_that_its_machine_did_not_sign_with_files_too() {
    for has_files in [false, true] {
        let computer = Computer::new("").await;
        let mut giver = Giver::of(&computer, "raw").await;
        let _web = computer.session("web").await;
        let files = match has_files {
            true => sent(&giver.makes(&some()).1),
            false => Vec::new(),
        };
        let log = giver.work.path().join("log");
        rustix::stdio::dup2_stderr(File::create(&log).unwrap()).unwrap();
        giver.signs = SigningKey::generate();
        let id = MessageId::random();
        giver.offers("web", id, files).await;
        assert_eq!(giver.hears().await, refused(id, Refusal::BadSignature));
        let log = fs::read_to_string(log).unwrap();
        assert!(log.contains(&format!("handed over message {id}")), "{log}");
    }
}
