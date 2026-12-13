//! Bounded text renderings of selector expressions, constants and locals.
use super::{
    Source,
    facts::{Facts, Node, NodeId, Trace},
};

impl<'a> Facts<'a> {
    pub(super) fn render(&self, id: NodeId, depth: u8) -> String {
        if depth > 4 {
            return "...".into();
        }
        match &self.nodes[id] {
            Node::Unknown => "?".into(),
            Node::Const(value) if *value < 0 => {
                format!("-{}", self.render_constant(value.unsigned_abs()))
            }
            Node::Const(value) => self.render_constant(value.unsigned_abs()),
            Node::Local(local) => self.render_local(*local),
            Node::Global(global) => format!("global{global}"),
            Node::Load {
                op, addr, offset, ..
            } => {
                let addr = self.render(*addr, depth + 1);
                if *offset > 0 {
                    format!("{op}[{addr} + {offset}]")
                } else {
                    format!("{op}[{addr}]")
                }
            }
            Node::Bin { op, a, b }
                if op.ends_with(".add")
                    && matches!(self.nodes[*b], Node::Const(value) if value < 0) =>
            {
                let Node::Const(value) = self.nodes[*b] else {
                    unreachable!("matched a negative constant")
                };
                format!(
                    "({} - {})",
                    self.render(*a, depth + 1),
                    self.render_constant(value.unsigned_abs())
                )
            }
            Node::Bin { op, a, b } => {
                let symbol = match op.split('.').nth(1).unwrap_or(op) {
                    "add" => "+",
                    "sub" => "-",
                    "mul" => "*",
                    "and" => "&",
                    "or" => "|",
                    "xor" => "^",
                    "shl" => "<<",
                    "shr_u" | "shr_s" => ">>",
                    "eq" => "==",
                    "ne" => "!=",
                    other => other,
                };
                format!(
                    "({} {symbol} {})",
                    self.render(*a, depth + 1),
                    self.render(*b, depth + 1)
                )
            }
            Node::Un { op, a } => format!("{op}({})", self.render(*a, depth + 1)),
            Node::Call {
                callee: Some(callee),
                ..
            } => format!("call f{callee}(...)"),
            Node::Call { callee: None, .. } => "call_indirect(...)".into(),
        }
    }

    pub(super) fn selector_text(&self, selector: NodeId, trace: &Trace) -> String {
        let text = self.render(selector, 0);
        let core = self.strip(selector);
        let mut text = match (&self.nodes[core], trace.definition) {
            (Node::Local(local), Some(definition)) => {
                let assignment = format!(
                    "{} = {}",
                    self.render_local(*local),
                    self.render(definition, 0)
                );
                if core == selector {
                    assignment
                } else {
                    format!("{text}; {assignment}")
                }
            }
            _ => text,
        };
        if let Some(helper) = trace.helper {
            text.push_str(&format!(
                "; f{helper} returns a fetch at a cursor it advances"
            ));
        } else if trace.chained {
            text.push_str("; each reachable handler returns a fetch at a cursor it advances");
        } else if trace.source == Source::FrameSlot
            && let Some((local, (base, offset))) = trace.slots.first()
        {
            let carrier = local.map_or_else(|| "selector".into(), |local| self.render_local(local));
            text.push_str(&format!("; {carrier} reloaded from [{base} + {offset}]"));
        }
        text
    }

    fn render_constant(&self, value: u64) -> String {
        if value > 255 {
            format!("{value:#x}")
        } else {
            value.to_string()
        }
    }

    fn render_local(&self, local: u32) -> String {
        if local < self.params {
            format!("param{local}")
        } else {
            format!("local{local}")
        }
    }
}
