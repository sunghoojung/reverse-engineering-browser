//! Pages of the source text of recorded JavaScript functions: one function, or
//! every function a dispatcher chose. This is captured content, so only the
//! route that the MCP projection lists with `--allow-content` returns it.
use super::{
    error::Result,
    reader::{Progress, StreamReader},
    script_text::SourceRange,
    walk::FuncKey,
};
use serde::Serialize;

/// Bytes of text, as JSON writes them, that one page holds unless asked.
pub const DEFAULT_TEXT: usize = 65_536;
/// The most a page may hold, so that the whole answer fits the 128 KiB an MCP
/// client inlines.
pub const MAX_TEXT: usize = 98_304;
/// The least, so that a page always moves on.
pub const MIN_TEXT: usize = 1024;

#[derive(Clone, Debug, Serialize)]
pub struct FunctionSource {
    /// The function number, `id` of the other recording reads.
    pub id: u32,
    /// `function`, `handler`, or `dispatcher`: the function that holds the
    /// `at:` handlers.
    pub role: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_range: Option<SourceRange>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_unavailable: Option<&'static str>,
    /// The byte of the script where `source_text` starts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_byte: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_text: Option<String>,
    /// `source_text` reaches the function's end.
    pub complete: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct SourcePage {
    pub functions: Vec<FunctionSource>,
    /// Functions the request names, on this page or not.
    pub total_functions: usize,
    /// Handlers that are Wasm functions, which have no source text.
    pub wasm_handlers: usize,
    pub next_cursor: Option<String>,
    /// The function is not in the index, and can still come.
    #[serde(skip)]
    pub not_yet: bool,
    #[serde(skip)]
    pub progress: Progress,
}

/// `<function number>.<byte of its script>`.
pub fn parse_cursor(text: &str) -> Option<(u32, u64)> {
    let (number, byte) = text.split_once('.')?;
    Some((number.parse().ok()?, byte.parse().ok()?))
}

/// How many bytes JSON writes for a character.
fn written(c: char) -> usize {
    match c {
        '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
        c if c < ' ' => 6,
        c => c.len_utf8(),
    }
}

impl StreamReader {
    /// Source text from `cursor` on: of the function `key`, or, with `offset`,
    /// of every handler of the dispatcher at that offset of `key`, in the
    /// order of their function numbers.
    pub fn source_page(
        &self,
        key: FuncKey,
        offset: Option<u32>,
        cursor: Option<(u32, u64)>,
        budget: usize,
    ) -> Result<SourcePage> {
        let indexed = self.indexed()?;
        if !self.defines(&indexed, key)? {
            return Ok(SourcePage {
                functions: Vec::new(),
                total_functions: 0,
                wasm_handlers: 0,
                next_cursor: None,
                not_yet: true,
                progress: indexed.progress,
            });
        }
        let (wanted, wasm_handlers) = match offset {
            None => (vec![(key.id, "function")], 0),
            Some(offset) => self.dispatcher_functions(&indexed, key, offset)?,
        };
        let total_functions = wanted.len();
        let mut left = budget.clamp(MIN_TEXT, MAX_TEXT);
        let mut functions = Vec::new();
        let mut next_cursor = None;
        for (id, role) in wanted {
            let resume = match cursor {
                Some((number, _)) if id < number => continue,
                Some((number, byte)) if id == number => Some(byte),
                _ => None,
            };
            let mut item = FunctionSource {
                id,
                role,
                source_range: None,
                source_unavailable: None,
                from_byte: None,
                source_text: None,
                complete: true,
            };
            match self.function_text(&indexed.reg, id)? {
                Err(why) => item.source_unavailable = Some(why),
                Ok((text, range)) => {
                    let (start, end) = (range.start_byte as usize, range.end_byte as usize);
                    let from = resume.map_or(start, |byte| (byte as usize).clamp(start, end));
                    let piece = text.slice(from, end);
                    let mut taken = piece.len();
                    for (at, c) in piece.char_indices() {
                        if written(c) > left {
                            taken = at;
                            break;
                        }
                        left -= written(c);
                    }
                    if taken == 0 && from < end {
                        next_cursor = Some(format!("{id}.{from}"));
                        break;
                    }
                    item.from_byte = Some(from as u64);
                    item.source_text = Some(piece[..taken].to_string());
                    item.complete = taken == piece.len();
                    item.source_range = Some(range);
                    if !item.complete {
                        next_cursor = Some(format!("{id}.{}", from + taken));
                    }
                }
            }
            functions.push(item);
            if next_cursor.is_some() {
                break;
            }
        }
        Ok(SourcePage {
            functions,
            total_functions,
            wasm_handlers,
            next_cursor,
            not_yet: false,
            progress: indexed.progress,
        })
    }
}
