//! Generated statements: branches with their values, try_table and its
//! catch clauses, deep loop nests and the other control shapes.
use super::{Gen, Label, Ty, types};

impl Gen {
    /// Extra catch clauses aimed at labels outside the try_table: catch_all to
    /// any label with no values (blocks, loops), catch 0 to any [i32] label
    /// (the function label too).
    pub(super) fn extra_catches(&mut self, outside: &[Label], clauses: &mut Vec<String>) {
        for _ in 0..self.r.below(3) {
            let empty: Vec<usize> = (0..outside.len())
                .filter(|d| outside[outside.len() - 1 - d].is_empty())
                .collect();
            let one: Vec<usize> = (0..outside.len())
                .filter(|d| outside[outside.len() - 1 - d] == vec!["i32"])
                .collect();
            if self.r.chance(0.5) && !empty.is_empty() {
                let d = self.pick(&empty);
                clauses.push(format!("(catch_all {d})"));
            } else if !one.is_empty() {
                let d = self.pick(&one);
                clauses.push(format!("(catch 0 {d})"));
            }
        }
    }
    /// An arm that keeps one value of `ty` on the stack: identity, combine or
    /// replace.
    pub(super) fn arm(&mut self, ty: Ty, labels: &[Label], depth: u32) {
        let count = self.r.range(0, 2) as usize;
        self.stmts(labels, depth, Some(count));
        match self.r.below(3) {
            0 => {}
            1 => {
                self.expr(ty, labels, depth);
                self.emit(match ty {
                    Ty::I32 => "i32.add",
                    Ty::I64 => "i64.mul",
                    Ty::F32 => "f32.add",
                    Ty::F64 => "f64.sub",
                });
            }
            _ => {
                self.emit("drop");
                self.expr(ty, labels, depth);
            }
        }
    }
    fn branch_values(&mut self, labels: &[Label], target: usize, depth: u32) {
        let label = labels[labels.len() - 1 - target].clone();
        for name in label {
            match name {
                "i32" => self.expr(Ty::I32, labels, depth + 1),
                "i64" => self.expr(Ty::I64, labels, depth + 1),
                "f32" => self.expr(Ty::F32, labels, depth + 1),
                "f64" => self.expr(Ty::F64, labels, depth + 1),
                "exnref" => self.emit("ref.null exn"),
                other => panic!("{other}"),
            }
        }
    }
    fn deep_loops(&mut self, labels: &[Label], depth: u32) {
        let levels = self.r.range(3, 6) as usize;
        let mut inner = labels.to_vec();
        for _ in 0..levels {
            self.emit("loop");
            inner.push(vec![]);
            let ty = self.ty();
            self.expr(ty, &inner, depth + 1);
            let local = self.pick(ty.locals());
            self.emit(format!("local.set {local}"));
        }
        // br_table over the loop nest, then fall out of every loop.
        let empty: Vec<usize> = (0..inner.len())
            .filter(|d| inner[inner.len() - 1 - d].is_empty())
            .collect();
        let count = self.r.range(1, 4) as usize;
        let chosen: Vec<String> = (0..count).map(|_| self.pick(&empty).to_string()).collect();
        self.expr(Ty::I32, &inner, depth + 1);
        // a conditional to avoid the br_table always running: if (...) br_table end
        self.emit("if");
        let mut in_if = inner.clone();
        in_if.push(vec![]);
        self.expr(Ty::I32, &in_if, depth + 1);
        let shifted: Vec<String> = chosen
            .iter()
            .map(|d| (d.parse::<usize>().unwrap() + 1).to_string())
            .collect();
        self.emit(format!("br_table {}", shifted.join(" ")));
        self.emit("end");
        for _ in 0..levels {
            let ty = self.ty();
            self.expr(ty, &inner, depth + 1);
            let local = self.pick(ty.locals());
            self.emit(format!("local.set {local}"));
            self.emit("end");
            inner.pop();
        }
    }
    pub(super) fn stmt(&mut self, labels: &[Label], depth: u32) {
        let mut choices = vec!["set", "set", "drop", "store", "gset", "storeload"];
        if depth < 4 && !self.small() {
            choices.extend([
                "block",
                "loop",
                "if",
                "ifelse",
                "br",
                "brif",
                "brif",
                "brtable",
                "ret",
                "retcall",
                "throw",
                "try",
                "try",
                "atomicstmt",
                "bulk",
                "tset",
                "deep",
            ]);
        }
        let d = depth + 1;
        match self.pick(&choices) {
            "set" => {
                let ty = self.ty();
                self.expr(ty, labels, d);
                let local = self.pick(ty.locals());
                self.emit(format!("local.set {local}"));
            }
            "drop" => {
                let ty = self.ty();
                self.expr(ty, labels, d);
                self.emit("drop");
            }
            "store" => {
                let ty = self.ty();
                self.expr(Ty::I32, labels, d);
                self.expr(ty, labels, d);
                self.emit(format!("{}.store", ty.name()));
            }
            "gset" => {
                if self.r.chance(0.5) {
                    self.expr(Ty::I32, labels, d);
                    self.emit("global.set 0");
                } else {
                    self.expr(Ty::I64, labels, d);
                    self.emit("global.set 1");
                }
            }
            "storeload" => {
                let ty = self.ty();
                let a = self.pick(&[0, 4, 8]);
                let b = if self.r.chance(0.8) {
                    a
                } else {
                    self.pick(&[0, 4, 8])
                };
                let lty = if self.r.chance(0.85) { ty } else { self.ty() };
                self.emit(format!("i32.const {a}"));
                self.expr(ty, labels, d);
                let narrow = ty == Ty::I64 && self.r.chance(0.2);
                self.emit(if narrow {
                    "i64.store32".to_owned()
                } else {
                    format!("{}.store", ty.name())
                });
                let k = self.r.range(0, 9);
                if k < 2 {
                    self.stmt(labels, d);
                } else if k < 3 {
                    self.emit("atomic.fence");
                }
                self.emit(format!("i32.const {b}"));
                if self.r.chance(0.1) {
                    self.emit(format!("{}.load offset=4", lty.name()));
                } else {
                    self.emit(format!("{}.load", lty.name()));
                }
                let local = self.pick(lty.locals());
                self.emit(format!("local.set {local}"));
            }
            "block" => {
                self.emit("block");
                self.stmts(&Self::with(labels, vec![]), d, None);
                self.emit("end");
            }
            "loop" => {
                self.emit("loop");
                let inner = Self::with(labels, vec![]);
                self.stmts(&inner, d, None);
                self.expr(Ty::I32, &inner, d);
                self.emit("br_if 0");
                let count = self.r.range(0, 2) as usize;
                self.stmts(&inner, d, Some(count));
                self.emit("end");
            }
            "if" => {
                self.expr(Ty::I32, labels, d);
                self.emit("if");
                self.stmts(&Self::with(labels, vec![]), d, None);
                self.emit("end");
            }
            "ifelse" => {
                self.expr(Ty::I32, labels, d);
                self.emit("if");
                self.stmts(&Self::with(labels, vec![]), d, None);
                self.emit("else");
                self.stmts(&Self::with(labels, vec![]), d, None);
                self.emit("end");
            }
            "br" => {
                let target = self.r.below(labels.len());
                self.branch_values(labels, target, depth);
                self.emit(format!("br {target}"));
                if self.r.chance(0.7) {
                    let count = self.r.range(1, 2) as usize;
                    self.stmts(labels, d, Some(count));
                }
            }
            "brif" => {
                let target = self.r.below(labels.len());
                self.branch_values(labels, target, depth);
                self.expr(Ty::I32, labels, d);
                self.emit(format!("br_if {target}"));
                for _ in 0..labels[labels.len() - 1 - target].len() {
                    self.emit("drop");
                }
            }
            "brtable" => {
                let target = self.r.below(labels.len());
                let label = labels[labels.len() - 1 - target].clone();
                let targets: Vec<usize> = (0..labels.len())
                    .filter(|t| labels[labels.len() - 1 - t] == label)
                    .collect();
                let count = self.r.range(1, 3) as usize;
                let chosen: Vec<String> = (0..count)
                    .map(|_| self.pick(&targets).to_string())
                    .collect();
                self.branch_values(labels, target, depth);
                self.expr(Ty::I32, labels, d);
                self.emit(format!("br_table {}", chosen.join(" ")));
                if self.r.chance(0.5) {
                    self.stmts(labels, d, Some(1));
                }
            }
            "ret" => {
                self.expr(Ty::I32, labels, d);
                self.emit("return");
                if self.r.chance(0.5) {
                    self.stmts(labels, d, Some(1));
                }
            }
            "retcall" => {
                if self.r.chance(0.5) {
                    self.expr(Ty::I32, labels, d);
                    self.emit("return_call 1");
                } else {
                    self.expr(Ty::I32, labels, d);
                    self.expr(Ty::I32, labels, d);
                    self.emit("return_call_indirect (type 0)");
                }
                if self.r.chance(0.5) {
                    self.stmts(labels, d, Some(1));
                }
            }
            "throw" => {
                if self.r.chance(0.6) {
                    self.expr(Ty::I32, labels, d);
                    self.emit("throw 0");
                } else {
                    self.expr(Ty::I64, labels, d);
                    self.expr(Ty::I32, labels, d);
                    self.emit("throw 1");
                }
                if self.r.chance(0.4) {
                    self.stmts(labels, d, Some(1));
                }
            }
            "try" => self.try_stmt(labels, d),
            "atomicstmt" => {
                self.expr(Ty::I32, labels, d);
                self.expr(Ty::I32, labels, d);
                self.emit("i32.atomic.store");
            }
            "bulk" => {
                self.expr(Ty::I32, labels, d);
                self.expr(Ty::I32, labels, d);
                self.expr(Ty::I32, labels, d);
                let fill = self.r.chance(0.5);
                self.emit(if fill { "memory.fill" } else { "memory.copy" });
            }
            "tset" => {
                self.expr(Ty::I32, labels, d);
                self.refexpr(labels, d);
                self.emit("table.set 0");
            }
            "deep" => self.deep_loops(labels, d),
            other => panic!("{other}"),
        }
    }
    fn try_stmt(&mut self, labels: &[Label], d: u32) {
        // block $out
        //   block $h (result H)
        //     try_table (catch.. 0) [extra]
        //       body
        //     end
        //     br 1
        //   end
        //   handler consuming H
        // end
        let (clause, handler): (&str, Label) = match self.r.below(5) {
            0 | 1 => ("(catch 0 0)", vec!["i32"]),
            2 => ("(catch 1 0)", vec!["i64", "i32"]),
            3 => ("(catch_ref 0 0)", vec!["i32", "exnref"]),
            _ => {
                if self.r.chance(0.5) {
                    ("(catch_all_ref 0)", vec!["exnref"])
                } else {
                    ("(catch_all 0)", vec![])
                }
            }
        };
        self.emit("block");
        let out = Self::with(labels, vec![]);
        if handler.is_empty() {
            self.emit("block");
        } else {
            self.emit(format!("block (result {})", types(&handler)));
        }
        let h = Self::with(&out, handler.clone());
        let mut clauses = vec![clause.to_owned()];
        self.extra_catches(&h, &mut clauses);
        self.emit(format!("try_table {}", clauses.join(" ")));
        let body = Self::with(&h, vec![]);
        self.stmts(&body, d, None);
        self.emit("end");
        self.emit("br 1");
        self.emit("end");
        let mut stack = handler.clone();
        while let Some(top) = stack.pop() {
            match top {
                "exnref" => {
                    if self.r.chance(0.4) {
                        self.emit("throw_ref");
                        break;
                    }
                    self.emit("drop");
                }
                "i32" => {
                    let local = self.pick(Ty::I32.locals());
                    self.emit(format!("local.set {local}"));
                }
                "i64" => {
                    if self.r.chance(0.5) {
                        self.emit("drop");
                    } else {
                        self.emit("local.set 4");
                    }
                }
                other => panic!("{other}"),
            }
        }
        self.emit("end");
    }
}
