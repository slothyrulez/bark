//! How values are written in the database and read back.

use std::str::FromStr;
use std::time::Duration;

use bark_proto::Message;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use turso::{Connection, IntoParams, Rows};

use crate::StoreError;

pub fn to_json(message: &Message) -> String {
    serde_json::to_string(message).expect("a message holds only what JSON can")
}

pub fn from_json(json: String) -> Result<Message, StoreError> {
    serde_json::from_str(&json).map_err(|_| unreadable())
}

/// Of its text and of what it passes on, in bytes.
pub fn length(message: &Message) -> i64 {
    i64::try_from(message.bytes()).unwrap_or(i64::MAX)
}

/// Messages from rows that hold one in their first column.
pub async fn read_messages(mut rows: Rows) -> Result<Vec<Message>, StoreError> {
    let mut messages = Vec::new();
    while let Some(row) = rows.next().await? {
        messages.push(from_json(row.get(0)?)?);
    }
    Ok(messages)
}

/// The number in the first row, if there is a row.
pub async fn first(mut rows: Rows) -> Result<Option<i64>, StoreError> {
    match rows.next().await? {
        Some(row) => Ok(Some(row.get(0)?)),
        None => Ok(None),
    }
}

pub async fn count(
    connection: &Connection,
    sql: &str,
    values: impl IntoParams,
) -> Result<i64, StoreError> {
    let count = first(connection.query(sql, values).await?).await?;
    count.ok_or_else(unreadable)
}

/// An enum's value as the one word that frames use for it too.
pub fn word(value: impl Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(Value::String(word)) => word,
        other => unreachable!("not one word: {other:?}"),
    }
}

pub fn from_word<T: DeserializeOwned>(word: String) -> Result<T, StoreError> {
    serde_json::from_value(Value::String(word)).map_err(|_| unreadable())
}

/// Of a type that is written as text, such as a name.
pub fn parsed<T: FromStr>(text: String) -> Result<T, StoreError> {
    text.parse().map_err(|_| unreadable())
}

pub fn size(number: i64) -> usize {
    usize::try_from(number).unwrap_or(0)
}

pub fn milliseconds(time: Duration) -> i64 {
    i64::try_from(time.as_millis()).unwrap_or(i64::MAX)
}

pub fn unreadable() -> StoreError {
    StoreError::Failed("a stored message cannot be read".into())
}
