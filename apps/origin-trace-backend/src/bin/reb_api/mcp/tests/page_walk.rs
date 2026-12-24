//! Every tool that pages, walked from its first page to its last: the pages
//! hold exactly the rows of the whole answer, whatever the size of the rows.
use super::super::schema::input_schema;
use super::*;
use serde_json::{Map, Value};
use std::sync::{Arc, Mutex};

/// One list of an answer: the query parameter that says where its page starts,
/// the one that says how long it is, and where the answer names the next page.
struct List {
    cursor: String,
    limit: Option<String>,
    next: String,
    /// The position of the first row: lines count from 1.
    first: usize,
}

/// A backend that pages `rows` the way one `next` rule of an operation says.
struct Book {
    rule: Value,
    lists: Vec<List>,
    /// Cursor parameters that hold a position inside a row, here always 0.
    fixed: Vec<String>,
    defaults: BTreeMap<String, usize>,
    /// How the operation spells a cursor: what stands before and after the
    /// position.
    spelling: BTreeMap<String, (&'static str, &'static str)>,
    rows: Mutex<Vec<Value>>,
}

const SPELLINGS: [(&str, &str); 4] = [
    ("", ""),
    ("", ".7"),
    ("", ".0123456789abcdef"),
    ("0:", ":0"),
];

impl Book {
    fn position(&self, query: &BTreeMap<String, String>, list: &List) -> usize {
        let (before, after) = self.spelling[&list.cursor];
        let position = query.get(&list.cursor).map(|value| {
            let value = value.strip_prefix(before).unwrap();
            value.strip_suffix(after).unwrap().parse().unwrap()
        });
        position.unwrap_or(list.first) - list.first
    }

    fn page(&self, query: &BTreeMap<String, String>) -> Value {
        let rows = self.rows.lock().unwrap();
        // A filtered read echoes its filters.
        let mut answer = json!({"query": {}});
        let mut more = false;
        for (index, list) in self.lists.iter().enumerate() {
            let start = self.position(query, list).min(rows.len());
            let limit = match &list.limit {
                Some(name) => match query.get(name) {
                    Some(value) => value.parse().unwrap(),
                    None => self.defaults[name],
                },
                None => 7,
            };
            let end = rows.len().min(start + limit);
            answer[format!("rows_{index}")] = json!(rows[start..end]);
            let next = if end < rows.len() {
                more = true;
                let (before, after) = self.spelling[&list.cursor];
                json!(format!("{before}{}{after}", end + list.first))
            } else {
                Value::Null
            };
            place(&mut answer, &list.next, next);
            if let Some(total) = self.rule["end"][&list.cursor].as_str() {
                place(&mut answer, total, json!(rows.len() + list.first));
            }
        }
        if more {
            for name in &self.fixed {
                place(&mut answer, pointer(&self.rule["cursor"][name]), json!(0));
            }
        }
        for (pointer, value) in self.rule["when"].as_object().into_iter().flatten() {
            place(&mut answer, pointer, value.clone());
        }
        if let Some(flag) = self.rule["more"][0].as_str() {
            place(&mut answer, flag, json!(more));
        }
        answer
    }
}

fn pointer(cursor: &Value) -> &str {
    cursor.as_str().or(cursor[0].as_str()).unwrap()
}

/// Sets the value at a JSON pointer, with the objects that lead to it. A field
/// below a null stays away: the list has ended.
fn place(answer: &mut Value, pointer: &str, value: Value) {
    let (parents, name) = pointer.rsplit_once('/').unwrap();
    let mut at = answer;
    for step in parents.split('/').skip(1) {
        at = at
            .as_object_mut()
            .unwrap()
            .entry(step)
            .or_insert_with(|| json!({}));
    }
    at[name] = value;
}

/// Serves `book` until the test ends.
fn serve(book: Arc<Book>) -> String {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let book = book.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                loop {
                    let mut first = String::new();
                    if reader.read_line(&mut first).unwrap_or(0) == 0 {
                        return;
                    }
                    let mut header = String::new();
                    while reader.read_line(&mut header).unwrap_or(0) > 2 {
                        header.clear();
                    }
                    let target = first.split(' ').nth(1).unwrap();
                    let query = target
                        .split_once('?')
                        .map(|(_, query)| {
                            url::form_urlencoded::parse(query.as_bytes())
                                .into_owned()
                                .collect()
                        })
                        .unwrap_or_default();
                    let body = book.page(&query).to_string();
                    if write!(
                        stream,
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                        body.len()
                    )
                    .is_err()
                    {
                        return;
                    }
                }
            });
        }
    });
    base
}

fn number(value: &Value) -> Option<usize> {
    let text = value.as_str().map(str::to_owned);
    text.unwrap_or_else(|| value.to_string()).parse().ok()
}

/// A value the parameter takes, for the ones an operation requires.
fn sample(schema: &Value) -> Value {
    if let Some(first) = schema["enum"].get(0) {
        return first.clone();
    }
    let validator = super::super::schema_validator(schema).unwrap();
    [json!(1), json!("1"), json!("a".repeat(64)), json!("a")]
        .into_iter()
        .find(|value| validator.is_valid(value))
        .unwrap_or_else(|| panic!("no sample for {schema}"))
}

struct Walk<'a> {
    spec: &'a Value,
    ops: &'a BTreeMap<String, super::super::Operation>,
    base: String,
    name: &'a str,
}

impl Walk<'_> {
    async fn call(&self, arguments: &Value) -> Value {
        let call = json!({"name": self.name, "arguments": arguments});
        let connection = Connection {
            base: &self.base,
            admission: Admission::flags(true, true, true),
            timeout: 60.0,
            expected_instance: None,
            kept: &KEPT,
        };
        let result = call_tool(self.spec, self.ops, connection, &call).await;
        assert_eq!(result["isError"], false, "{arguments}: {result}");
        let text = result["content"][0]["text"].as_str().unwrap();
        assert!(text.len() <= 131_072, "{} {}", self.name, text.len());
        result["structuredContent"].clone()
    }

    /// The whole value of one part of a cut answer.
    async fn part(&self, arguments: &Value, pointer: &str) -> Value {
        let mut list = Vec::new();
        let mut text = String::new();
        let mut part = json!(format!("{pointer}@0"));
        while let Some(at) = part.as_str() {
            let mut arguments = arguments.clone();
            arguments["part"] = json!(at);
            let read = self.call(&arguments).await;
            if let Some(rows) = read["rows"].as_array() {
                for row in rows {
                    let index = list.len();
                    let mut row = row.clone();
                    if row["text"].is_object() {
                        let pointer = format!("{pointer}/{index}/text");
                        row["text"] = Box::pin(self.part(&arguments, &pointer)).await;
                    }
                    list.push(row);
                }
            } else {
                text.push_str(read["text"].as_str().unwrap());
            }
            part = read["next_part"].clone();
        }
        if text.is_empty() {
            Value::Array(list)
        } else {
            json!(text)
        }
    }

    /// The rows of every page, one list after the other.
    async fn rows(&self, first: &Value, lists: usize) -> Vec<Vec<Value>> {
        let mut rows = vec![Vec::new(); lists];
        let mut arguments = first.clone();
        for _ in 0..2_000 {
            let answer = self.call(&arguments).await;
            for (index, rows) in rows.iter_mut().enumerate() {
                let field = format!("rows_{index}");
                let page = if answer["mcp_projection"] == "structural_summary" {
                    // Only a page that cannot be smaller is cut: `next` goes on
                    // after its rows, so any other row would be passed over.
                    let limits = answer["mcp_page"]["limits"].as_object().unwrap();
                    assert!(
                        limits.values().all(|limit| *limit == 1),
                        "{} cut a page that could be smaller: {answer}",
                        self.name
                    );
                    self.part(&answer["arguments"], &format!("/{field}")).await
                } else {
                    answer[&field].clone()
                };
                rows.extend(page.as_array().unwrap().iter().cloned());
            }
            arguments = answer["mcp_page"]["next"].clone();
            if arguments.is_null() {
                return rows;
            }
        }
        panic!("{} does not end", self.name);
    }
}

/// Three pages of `count` rows, each `over` bytes past the limit or short of it.
fn even_rows(count: usize, over: i64) -> Vec<Value> {
    let row = |index: usize, text: String| json!({"index": index, "text": text});
    let empty = (0..count).map(|index| row(10 + index, String::new()));
    let page = json!({"query": {}, "rows_0": empty.collect::<Vec<_>>()});
    let room = (131_072 - compact_len(&page) as i64 + over) as usize;
    (0..3 * count)
        .map(|index| {
            let extra = usize::from(index % count < room % count);
            row(10 + index, "x".repeat(room / count + extra))
        })
        .collect()
}

/// Rows of very different sizes, some larger than one answer.
fn mixed_rows(seed: u64) -> Vec<Value> {
    let mut state = seed;
    (0..24)
        .map(|index| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            let size = match (state >> 33) % 16 {
                0 => 140_000,
                1 => 131_072 - 200 + (state >> 40) as usize % 400,
                2..=5 => 30_000,
                _ => (state >> 40) as usize % 3_000,
            };
            json!({"index": index, "text": "é\"".repeat(size / 5)})
        })
        .collect()
}

/// Walks the pages of one operation, as one of its rules leads from page to
/// page, for rows of several sizes.
async fn walk_rule(
    spec: &Value,
    ops: &BTreeMap<String, super::super::Operation>,
    name: &str,
    rule: &Value,
    seed: i64,
) {
    let (_, _, definition) = &ops[name];
    let extension = &definition["x-reb-mcp-page"];
    let cursors = rule["cursor"].as_object().unwrap();
    let schema = input_schema(spec, definition).unwrap();
    let limits = extension["parameters"]
        .as_array()
        .unwrap()
        .iter()
        .map(|name| name.as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    // Several lists have a limit each, whose name starts like the cursor's.
    let limit_of = |cursor: &str| match limits.as_slice() {
        [] => None,
        [limit] => Some(limit.clone()),
        limits => {
            let list = cursor.split('_').next().unwrap();
            limits.iter().find(|limit| limit.starts_with(list)).cloned()
        }
    };
    let (fixed, listed): (Vec<_>, Vec<_>) = cursors
        .keys()
        .partition(|name| ["skip", "before_skip"].contains(&name.as_str()));
    let mut first = Map::new();
    for required in schema["required"].as_array().unwrap() {
        let required = required.as_str().unwrap();
        first.insert(required.to_owned(), sample(&schema["properties"][required]));
    }
    let mut spelling = BTreeMap::new();
    for name in &listed {
        let property = &schema["properties"][name.as_str()];
        let validator = super::super::schema_validator(property).unwrap();
        let spelled = SPELLINGS
            .into_iter()
            .find(|(before, after)| {
                property["type"] == "integer"
                    || validator.is_valid(&json!(format!("{before}1{after}")))
            })
            .unwrap_or_else(|| panic!("{name} {property}"));
        spelling.insert((*name).clone(), spelled);
        if rule["given"][name.as_str()] == true {
            first.insert((*name).clone(), json!("0"));
        }
        // One that every call has to name starts at the first row here.
        if property["type"] == "integer" && first.contains_key(name.as_str()) {
            first.insert((*name).clone(), json!(0));
        }
    }
    let book = Arc::new(Book {
        rule: rule.clone(),
        lists: listed
            .iter()
            .map(|name| List {
                cursor: (*name).clone(),
                limit: limit_of(name),
                next: pointer(&cursors[name.as_str()]).to_owned(),
                first: number(&schema["properties"][name.as_str()]["default"]).unwrap_or(0),
            })
            .collect(),
        fixed: fixed.into_iter().cloned().collect(),
        defaults: limits
            .iter()
            .map(|name| {
                let default = &schema["properties"][name.as_str()]["default"];
                (name.clone(), number(default).unwrap_or(100))
            })
            .collect(),
        spelling,
        rows: Mutex::new(Vec::new()),
    });
    let walk = Walk {
        spec,
        ops,
        base: serve(book.clone()),
        name,
    };
    let lists = book.lists.len();
    let mut shapes = [(2, -400), (5, -120), (9, -70), (2, -50), (5, -20), (9, 40)]
        .map(|(count, over)| (count, even_rows(count, over + seed % 10)))
        .to_vec();
    if name == "get_requests" {
        shapes.extend((0..60).map(|step| (4, even_rows(4, step * 7 - 380))));
    }
    shapes.push((20, mixed_rows(seed as u64 + 1)));
    for (count, rows) in shapes {
        let mut first = first.clone();
        for limit in &limits {
            first.insert(limit.clone(), json!(count));
        }
        let first = Value::Object(first);
        *book.rows.lock().unwrap() = rows.clone();
        let read = walk.rows(&first, lists).await;
        for list in read {
            let index = |rows: &[Value]| {
                rows.iter()
                    .map(|row| row["index"].clone())
                    .collect::<Vec<_>>()
            };
            assert_eq!(index(&list), index(&rows), "{name} {rule}");
            assert!(list == rows, "{name} {rule}: a row is not whole");
        }
    }
}

/// The property: a walk over all pages gives the rows of the unpaged read, no
/// row twice and none left out, in every tool that pages and for rows of many
/// sizes around the limit. A page just under the limit used to pass it once its
/// own mcp_page was added, and was cut while `next` went on after its rows.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_page_walk_gives_the_rows_of_the_whole_answer() {
    let spec = Arc::new(specification().unwrap());
    let ops = Arc::new(operations(&spec).unwrap());
    let mut walks = tokio::task::JoinSet::new();
    for (name, (_, _, definition)) in ops.iter() {
        for rule in definition["x-reb-mcp-page"]["next"]
            .as_array()
            .into_iter()
            .flatten()
        {
            // The joins of a page are lists inside its rows.
            let cursors = rule["cursor"].as_object().unwrap();
            if cursors.values().any(|next| pointer(next).contains('*')) {
                continue;
            }
            let (spec, ops) = (spec.clone(), ops.clone());
            let (name, rule, seed) = (name.clone(), rule.clone(), walks.len() as i64);
            walks.spawn(async move { walk_rule(&spec, &ops, &name, &rule, seed).await });
        }
    }
    assert!(walks.len() >= 30, "{}", walks.len());
    while let Some(walked) = walks.join_next().await {
        walked.unwrap();
    }
}
