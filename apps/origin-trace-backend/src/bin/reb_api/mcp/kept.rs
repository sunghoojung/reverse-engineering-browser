//! Cut answers of calls with effects. Such a call is not sent again to read
//! the rest of its answer, and a Console poll has already taken its messages
//! out of the page, so the connection keeps the whole answer and reads the
//! parts from it. What is kept is what the connection may read: content is
//! withheld before an answer comes here.
use super::polled::Polled;
use super::summary::read_part;
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

/// `x-reb-mcp.kept_answers`: how many answers stay, and how many bytes of
/// them. The newest one stays whatever its size.
#[derive(Clone, Copy)]
pub(super) struct Room {
    pub(super) answers: usize,
    pub(super) bytes: usize,
}

struct Answer {
    name: String,
    tool: String,
    json: Vec<u8>,
}

#[derive(Default)]
struct Answers {
    /// Counts every answer that was ever kept, so no name comes twice.
    named: u64,
    kept: VecDeque<Answer>,
}

pub(super) struct Kept {
    answers: Mutex<Answers>,
    pub(super) polled: Polled,
}

impl Kept {
    pub(super) const fn new() -> Self {
        Self {
            answers: Mutex::new(Answers {
                named: 0,
                kept: VecDeque::new(),
            }),
            polled: Polled::new(),
        }
    }

    /// Keeps an answer of `tool`. Returns its name, and the names of the ones
    /// that made room for it.
    pub(super) fn keep(&self, tool: &str, answer: &Value, room: Room) -> (String, Vec<String>) {
        let json = serde_json::to_vec(answer).unwrap_or_default();
        let mut answers = self.answers.lock().unwrap_or_else(PoisonError::into_inner);
        answers.named += 1;
        let name = format!("kept{}", answers.named);
        answers.kept.push_back(Answer {
            name: name.clone(),
            tool: tool.to_owned(),
            json,
        });
        let mut dropped = Vec::new();
        while answers.kept.len() > 1
            && (answers.kept.len() > room.answers
                || answers
                    .kept
                    .iter()
                    .map(|answer| answer.json.len())
                    .sum::<usize>()
                    > room.bytes)
        {
            dropped.extend(answers.kept.pop_front().map(|answer| answer.name));
        }
        (name, dropped)
    }

    /// The part `NAME:POINTER@OFFSET` of an answer of `tool`, with the answer.
    pub(super) fn part(
        &self,
        tool: &str,
        part: &str,
        limit: usize,
    ) -> Result<(Value, Value), String> {
        let (name, rest) = part.split_once(':').ok_or(
            "A call with effects reads only the parts that its own cut answer names, such as kept1:/result@50. No request was sent",
        )?;
        let answer = {
            let answers = self.answers.lock().unwrap_or_else(PoisonError::into_inner);
            let kept = answers.kept.iter().map(|answer| answer.name.as_str());
            let kept = kept.collect::<Vec<_>>().join(", ");
            let answer = answers
                .kept
                .iter()
                .find(|answer| answer.name == name && answer.tool == tool)
                .ok_or_else(|| {
                    format!(
                        "This connection does not keep an answer {name} of {tool}. It keeps {}. No request was sent",
                        if kept.is_empty() { "none" } else { &kept }
                    )
                })?;
            serde_json::from_slice::<Value>(&answer.json).map_err(|error| error.to_string())?
        };
        let read = read_part(&answer, limit, &format!("{name}:"), rest)
            .map_err(|error| format!("{error}. No request was sent"))?;
        Ok((read, answer))
    }
}

/// The arguments of a call that is not sent again, with its long texts cut to
/// their first `chars` characters.
pub(super) fn shortened(value: &Value, chars: usize) -> Value {
    match value {
        Value::String(text) => match text.char_indices().nth(chars) {
            Some((end, _)) => Value::String(text[..end].to_owned()),
            None => value.clone(),
        },
        Value::Array(items) => items.iter().map(|item| shortened(item, chars)).collect(),
        Value::Object(fields) => fields
            .iter()
            .map(|(name, field)| (name.clone(), shortened(field, chars)))
            .collect::<serde_json::Map<_, _>>()
            .into(),
        other => other.clone(),
    }
}
