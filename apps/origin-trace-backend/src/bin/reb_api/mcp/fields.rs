//! What the contract declares about each field of an operation's answer. The
//! omission rules walk an answer beside this, so a field is judged by what it
//! means where it stands, not by its bare name.
use serde_json::Value;
use std::cell::{OnceCell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

/// The marker a schema carries: true for captured content, false for a value
/// that is never content whatever its name or length.
pub(super) const CONTENT_MARK: &str = "x-reb-content";

/// Every schema that can describe one place in an answer: the declared one,
/// what it references and each branch of its unions. Places are resolved on
/// first use and shared by the items of an array.
pub(super) struct Field<'a> {
    spec: &'a Value,
    schemas: Vec<&'a Value>,
    members: RefCell<BTreeMap<&'a str, Rc<Field<'a>>>>,
    open_member: OnceCell<Rc<Field<'a>>>,
    item: OnceCell<Rc<Field<'a>>>,
}

/// One member of an object: its declaration, and whether the key is data (an
/// entry of a declared map) instead of the name of a field.
pub(super) struct Member<'a> {
    pub field: Rc<Field<'a>>,
    pub map_entry: bool,
}

impl<'a> Field<'a> {
    /// The JSON answer of `definition` with HTTP status `status`.
    pub(super) fn answer(spec: &'a Value, definition: &'a Value, status: u16) -> Rc<Self> {
        let responses = &definition["responses"];
        let response = responses
            .get(status.to_string())
            .unwrap_or(&responses["200"]);
        let response = super::resolve(spec, response).unwrap_or(response);
        Self::new(
            spec,
            [&response["content"]["application/json"]["schema"]].into_iter(),
        )
    }

    fn new(spec: &'a Value, roots: impl Iterator<Item = &'a Value>) -> Rc<Self> {
        let mut schemas: Vec<&Value> = Vec::new();
        let mut open = roots.collect::<Vec<_>>();
        while let Some(schema) = open.pop() {
            if !schema.is_object() || schemas.iter().any(|seen| std::ptr::eq(*seen, schema)) {
                continue;
            }
            schemas.push(schema);
            if let Some(reference) = schema["$ref"].as_str() {
                open.extend(super::reference_target(spec, reference));
            }
            for union in ["oneOf", "anyOf", "allOf"] {
                open.extend(schema[union].as_array().into_iter().flatten());
            }
            for branch in ["then", "else"] {
                open.extend(schema.get(branch));
            }
        }
        Rc::new(Self {
            spec,
            schemas,
            members: RefCell::default(),
            open_member: OnceCell::new(),
            item: OnceCell::new(),
        })
    }

    pub(super) fn member(&self, name: &str) -> Member<'a> {
        let named = |field| Member {
            field,
            map_entry: false,
        };
        if let Some(field) = self.members.borrow().get(name) {
            return named(field.clone());
        }
        let declared = self
            .schemas
            .iter()
            .filter_map(|schema| schema["properties"].as_object()?.get_key_value(name))
            .collect::<Vec<_>>();
        if let Some((name, _)) = declared.first() {
            let field = Self::new(self.spec, declared.iter().map(|(_, schema)| *schema));
            self.members
                .borrow_mut()
                .insert(name.as_str(), field.clone());
            return named(field);
        }
        let field = self.open_member.get_or_init(|| {
            Self::new(
                self.spec,
                self.schemas
                    .iter()
                    .filter_map(|schema| schema.get("additionalProperties")),
            )
        });
        Member {
            field: field.clone(),
            map_entry: !field.schemas.is_empty(),
        }
    }

    pub(super) fn item(&self) -> Rc<Self> {
        self.item
            .get_or_init(|| {
                Self::new(
                    self.spec,
                    self.schemas.iter().flat_map(|schema| {
                        schema
                            .get("items")
                            .into_iter()
                            .chain(schema["prefixItems"].as_array().into_iter().flatten())
                    }),
                )
            })
            .clone()
    }

    /// What the contract says of this place. A place one branch calls content
    /// is content, whatever another says.
    pub(super) fn content(&self) -> Option<bool> {
        self.schemas
            .iter()
            .filter_map(|schema| schema[CONTENT_MARK].as_bool())
            .reduce(|one, other| one || other)
    }

    /// Whether `value` is one of the values the contract lists for this place.
    /// Such a value is a label of ours, not something a page wrote.
    pub(super) fn lists(&self, value: &Value) -> bool {
        self.schemas.iter().any(|schema| {
            schema.get("const") == Some(value)
                || schema["enum"]
                    .as_array()
                    .is_some_and(|values| values.contains(value))
        })
    }
}

#[cfg(test)]
impl Field<'_> {
    /// Calls `visit` with the dotted path of every named place below this
    /// one. A schema already on the path is not entered again.
    pub(super) fn each_named(&self, visit: &mut impl FnMut(&str, &Field)) {
        self.walk("", &mut Vec::new(), visit);
    }

    fn walk(
        &self,
        path: &str,
        open: &mut Vec<Vec<*const Value>>,
        visit: &mut impl FnMut(&str, &Field),
    ) {
        let place = self
            .schemas
            .iter()
            .map(|schema| std::ptr::from_ref(*schema))
            .collect::<Vec<_>>();
        if place.is_empty() || open.contains(&place) {
            return;
        }
        open.push(place);
        let names = self
            .schemas
            .iter()
            .filter_map(|schema| schema["properties"].as_object())
            .flat_map(|members| members.keys())
            .collect::<std::collections::BTreeSet<_>>();
        for name in names {
            let field = self.member(name).field;
            let path = format!("{path}.{name}");
            visit(&path, &field);
            field.walk(&path, open, visit);
        }
        self.member("\0")
            .field
            .walk(&format!("{path}.*"), open, visit);
        let item = self.item();
        let path = format!("{path}[]");
        if !item.schemas.is_empty() {
            visit(&path, &item);
        }
        item.walk(&path, open, visit);
        open.pop();
    }

    /// Whether the contract lets this place hold a JSON `kind`; a place with
    /// no declared type can hold any.
    pub(super) fn can_be(&self, kind: &str) -> bool {
        let mut types = self
            .schemas
            .iter()
            .filter_map(|schema| schema.get("type"))
            .peekable();
        types.peek().is_none()
            || types.any(|declared| {
                let is = |name: &Value| name == kind || (kind == "number" && name == "integer");
                is(declared)
                    || declared
                        .as_array()
                        .is_some_and(|names| names.iter().any(is))
            })
    }

    pub(super) fn lists_values(&self) -> bool {
        self.schemas
            .iter()
            .any(|schema| schema.get("const").is_some() || schema.get("enum").is_some())
    }
}
