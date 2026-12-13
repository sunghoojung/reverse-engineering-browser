//! The typed generator of valid modules: a seeded walk over statements and
//! expressions that keeps every stack height and label arity valid, printed
//! as one function's WAT.
use super::NLOC;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    /// Inclusive.
    fn range(&mut self, low: i64, high: i64) -> i64 {
        low + (self.next() % (high - low + 1) as u64) as i64
    }
    fn chance(&mut self, p: f64) -> bool {
        ((self.next() >> 11) as f64 / (1u64 << 53) as f64) < p
    }
}

struct Gen {
    r: Rng,
    out: Vec<String>,
}

impl Gen {
    fn emit(&mut self, line: impl Into<String>) {
        self.out.push(line.into());
    }
    fn stmts(&mut self, labels: &[u8], depth: u32, count: Option<usize>) {
        let count = count.unwrap_or_else(|| self.r.range(1, 4) as usize);
        for _ in 0..count {
            self.stmt(labels, depth);
        }
    }
    fn with(labels: &[u8], arity: u8) -> Vec<u8> {
        let mut inner = labels.to_vec();
        inner.push(arity);
        inner
    }
    fn expr(&mut self, labels: &[u8], depth: u32) {
        let mut choices = vec!["const", "get", "get", "global"];
        if depth < 4 {
            choices.extend([
                "add", "add", "tee", "select", "load", "loadc", "call", "callg", "blockr", "ifr",
                "loopr",
            ]);
        }
        let d = depth + 1;
        match choices[self.r.below(choices.len())] {
            "const" => {
                let random = self.r.range(-50, 50);
                let value = [0, 4, 8, random][self.r.below(4)];
                self.emit(format!("i32.const {value}"));
            }
            "get" => {
                let local = self.r.below(NLOC);
                self.emit(format!("local.get {local}"));
            }
            "global" => self.emit("global.get 0"),
            "add" => {
                self.expr(labels, d);
                self.expr(labels, d);
                self.emit("i32.add");
            }
            "tee" => {
                self.expr(labels, d);
                let local = self.r.below(NLOC);
                self.emit(format!("local.tee {local}"));
            }
            "select" => {
                self.expr(labels, d);
                self.expr(labels, d);
                self.expr(labels, d);
                self.emit("select");
            }
            "load" => {
                self.expr(labels, d);
                self.emit("i32.load");
            }
            "loadc" => {
                let address = [0, 4, 8][self.r.below(3)];
                self.emit(format!("i32.const {address}"));
                self.emit("i32.load");
            }
            "call" => {
                self.expr(labels, d);
                self.emit("call 0");
            }
            "callg" => {
                self.expr(labels, d);
                self.emit("call 1");
            }
            "blockr" => {
                self.emit("block (result i32)");
                let inner = Self::with(labels, 1);
                let count = self.r.range(0, 3) as usize;
                self.stmts(&inner, d, Some(count));
                self.expr(&inner, d);
                self.emit("end");
            }
            "ifr" => {
                self.expr(labels, d);
                self.emit("if (result i32)");
                let inner = Self::with(labels, 1);
                let count = self.r.range(0, 2) as usize;
                self.stmts(&inner, d, Some(count));
                self.expr(&inner, d);
                self.emit("else");
                let count = self.r.range(0, 2) as usize;
                self.stmts(&inner, d, Some(count));
                self.expr(&inner, d);
                self.emit("end");
            }
            _ => {
                self.emit("loop (result i32)");
                let inner = Self::with(labels, 0);
                let count = self.r.range(1, 3) as usize;
                self.stmts(&inner, d, Some(count));
                self.expr(&inner, d);
                self.emit("end");
            }
        }
    }
    fn branch_value(&mut self, labels: &[u8], target: usize, depth: u32) {
        if labels[labels.len() - 1 - target] == 1 {
            self.expr(labels, depth + 1);
        }
    }
    fn stmt(&mut self, labels: &[u8], depth: u32) {
        let mut choices = vec!["set", "set", "drop", "store", "gset", "storeload"];
        if depth < 4 {
            choices.extend([
                "block", "loop", "if", "ifelse", "br", "brif", "brif", "brtable", "ret",
            ]);
        }
        let d = depth + 1;
        match choices[self.r.below(choices.len())] {
            "set" => {
                self.expr(labels, d);
                let local = self.r.below(NLOC);
                self.emit(format!("local.set {local}"));
            }
            "drop" => {
                self.expr(labels, d);
                self.emit("drop");
            }
            "store" => {
                self.expr(labels, d);
                self.expr(labels, d);
                self.emit("i32.store");
            }
            "gset" => {
                self.expr(labels, d);
                self.emit("global.set 0");
            }
            "storeload" => {
                let a = [0, 4, 8][self.r.below(3)];
                let b = if self.r.chance(0.8) {
                    a
                } else {
                    [0, 4, 8][self.r.below(3)]
                };
                self.emit(format!("i32.const {a}"));
                self.expr(labels, d);
                self.emit("i32.store");
                let k = self.r.range(0, 9);
                if k < 2 {
                    self.stmt(labels, d);
                } else if k < 3 {
                    self.emit("i32.const 4");
                    self.emit("i32.const 1");
                    self.emit("i32.store");
                }
                self.emit(format!("i32.const {b}"));
                self.emit("i32.load");
                let local = self.r.below(NLOC);
                self.emit(format!("local.set {local}"));
            }
            "block" => {
                self.emit("block");
                self.stmts(&Self::with(labels, 0), d, None);
                self.emit("end");
            }
            "loop" => {
                self.emit("loop");
                let inner = Self::with(labels, 0);
                self.stmts(&inner, d, None);
                self.expr(&inner, d);
                self.emit("br_if 0");
                let count = self.r.range(0, 2) as usize;
                self.stmts(&inner, d, Some(count));
                self.emit("end");
            }
            "if" => {
                self.expr(labels, d);
                self.emit("if");
                self.stmts(&Self::with(labels, 0), d, None);
                self.emit("end");
            }
            "ifelse" => {
                self.expr(labels, d);
                self.emit("if");
                self.stmts(&Self::with(labels, 0), d, None);
                self.emit("else");
                self.stmts(&Self::with(labels, 0), d, None);
                self.emit("end");
            }
            "br" => {
                let target = self.r.below(labels.len());
                self.branch_value(labels, target, depth);
                self.emit(format!("br {target}"));
                if self.r.chance(0.7) {
                    let count = self.r.range(1, 2) as usize;
                    self.stmts(labels, d, Some(count));
                }
            }
            "brif" => {
                let target = self.r.below(labels.len());
                self.branch_value(labels, target, depth);
                self.expr(labels, d);
                self.emit(format!("br_if {target}"));
                if labels[labels.len() - 1 - target] == 1 {
                    if self.r.chance(0.5) {
                        self.emit("drop");
                    } else {
                        let local = self.r.below(NLOC);
                        self.emit(format!("local.set {local}"));
                    }
                }
            }
            "brtable" => {
                let mut arity = self.r.below(2) as u8;
                let mut targets: Vec<usize> = (0..labels.len())
                    .filter(|target| labels[labels.len() - 1 - target] == arity)
                    .collect();
                if targets.is_empty() {
                    arity = labels[0];
                    targets = vec![labels.len() - 1];
                }
                let count = self.r.range(1, 3) as usize;
                let chosen: Vec<String> = (0..count)
                    .map(|_| targets[self.r.below(targets.len())].to_string())
                    .collect();
                if arity == 1 {
                    self.expr(labels, d);
                }
                self.expr(labels, d);
                self.emit(format!("br_table {}", chosen.join(" ")));
                if self.r.chance(0.5) {
                    self.stmts(labels, d, Some(1));
                }
            }
            _ => {
                self.expr(labels, d);
                self.emit("return");
                if self.r.chance(0.5) {
                    self.stmts(labels, d, Some(1));
                }
            }
        }
    }
}

pub(super) fn generate(seed: u64) -> Vec<String> {
    let mut generator = Gen {
        r: Rng(seed.wrapping_mul(0x2545_F491_4F6C_DD1D) ^ 0x5EED),
        out: Vec::new(),
    };
    let count = generator.r.range(2, 6) as usize;
    generator.stmts(&[1], 0, Some(count));
    generator.expr(&[1], 0);
    generator.out
}

pub(super) fn module_text(body: &[String]) -> String {
    format!(
        r#"(module
  (import "env" "imp" (func (param i32) (result i32)))
  (memory 1)
  (global (mut i32) (i32.const 0))
  (func (param i32) (result i32) local.get 0)
  (func (param i32 i32) (result i32) (local i32 i32 i32)
    {}
  )
)"#,
        body.join("\n    ")
    )
}
