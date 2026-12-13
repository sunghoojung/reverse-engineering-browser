//! The typed generator of valid modules: typed expressions over every
//! value type, multi-value blocks and calls, and the module text around one
//! generated function body.
mod statements;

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
    fn range(&mut self, low: i64, high: i64) -> i64 {
        low + (self.next() % (high - low + 1) as u64) as i64
    }
    fn chance(&mut self, p: f64) -> bool {
        ((self.next() >> 11) as f64 / (1u64 << 53) as f64) < p
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ty {
    I32,
    I64,
    F32,
    F64,
}
impl Ty {
    fn name(self) -> &'static str {
        match self {
            Ty::I32 => "i32",
            Ty::I64 => "i64",
            Ty::F32 => "f32",
            Ty::F64 => "f64",
        }
    }
    fn locals(self) -> &'static [usize] {
        match self {
            Ty::I32 => &[0, 1, 2, 3],
            Ty::I64 => &[4, 5],
            Ty::F32 => &[6],
            Ty::F64 => &[7],
        }
    }
}
const TYS: [Ty; 4] = [Ty::I32, Ty::I64, Ty::F32, Ty::F64];

/// Branch types of a label, as names (exnref allowed).
type Label = Vec<&'static str>;

struct Gen {
    r: Rng,
    out: Vec<String>,
    budget: usize,
}

fn types(list: &[&str]) -> String {
    list.join(" ")
}

impl Gen {
    fn emit(&mut self, line: impl Into<String>) {
        self.out.push(line.into());
    }
    fn ty(&mut self) -> Ty {
        if self.r.chance(0.55) {
            Ty::I32
        } else {
            TYS[self.r.below(4)]
        }
    }
    fn pick<T: Copy>(&mut self, list: &[T]) -> T {
        list[self.r.below(list.len())]
    }
    fn small(&self) -> bool {
        self.out.len() > self.budget
    }
    fn stmts(&mut self, labels: &[Label], depth: u32, count: Option<usize>) {
        let count = count.unwrap_or_else(|| self.r.range(1, 4) as usize);
        for _ in 0..count {
            self.stmt(labels, depth);
        }
    }
    fn with(labels: &[Label], label: Label) -> Vec<Label> {
        let mut inner = labels.to_vec();
        inner.push(label);
        inner
    }
    fn konst(&mut self, ty: Ty) {
        let random = self.r.range(-50, 50);
        let value = [0, 4, 8, random][self.r.below(4)];
        self.emit(format!("{}.const {value}", ty.name()));
    }
    fn refexpr(&mut self, labels: &[Label], depth: u32) {
        match self.r.below(3) {
            0 => self.emit("ref.func 1"),
            1 => self.emit("ref.null func"),
            _ => {
                self.expr(Ty::I32, labels, depth + 1);
                self.emit("table.get 0");
            }
        }
    }
    fn expr(&mut self, ty: Ty, labels: &[Label], depth: u32) {
        let mut choices = vec!["const", "get", "get"];
        if matches!(ty, Ty::I32 | Ty::I64) {
            choices.push("global");
        }
        if depth < 4 && !self.small() {
            choices.extend([
                "bin",
                "bin",
                "conv",
                "tee",
                "select",
                "load",
                "loadc",
                "blockr",
                "ifr",
                "loopr",
                "multi",
                "ifparam",
                "loopparam",
            ]);
            if ty == Ty::I32 {
                choices.extend([
                    "call",
                    "callg",
                    "callind",
                    "callref",
                    "atomic",
                    "refsel",
                    "trytable",
                    "blockparam",
                    "multicall",
                    "grow",
                    "tsize",
                    "aload",
                ]);
            }
            if ty == Ty::I64 {
                choices.extend(["atomic", "multicall", "narrow"]);
            }
        }
        let d = depth + 1;
        let n = ty.name();
        match self.pick(&choices) {
            "const" => self.konst(ty),
            "get" => {
                let local = self.pick(ty.locals());
                self.emit(format!("local.get {local}"));
            }
            "global" => self.emit(if ty == Ty::I32 {
                "global.get 0"
            } else {
                "global.get 1"
            }),
            "bin" => {
                self.expr(ty, labels, d);
                self.expr(ty, labels, d);
                self.emit(match ty {
                    Ty::I32 => "i32.add",
                    Ty::I64 => "i64.mul",
                    Ty::F32 => "f32.add",
                    Ty::F64 => "f64.sub",
                });
            }
            "conv" => match ty {
                Ty::I32 => match self.r.below(4) {
                    0 => {
                        self.expr(Ty::I64, labels, d);
                        self.emit("i32.wrap_i64");
                    }
                    1 => {
                        self.expr(Ty::I64, labels, d);
                        self.expr(Ty::I64, labels, d);
                        self.emit("i64.eq");
                    }
                    2 => {
                        self.expr(Ty::F32, labels, d);
                        self.expr(Ty::F32, labels, d);
                        self.emit("f32.lt");
                    }
                    _ => {
                        self.expr(Ty::I32, labels, d);
                        self.emit("i32.eqz");
                    }
                },
                Ty::I64 => {
                    self.expr(Ty::I32, labels, d);
                    self.emit("i64.extend_i32_s");
                }
                Ty::F32 => {
                    if self.r.chance(0.5) {
                        self.expr(Ty::I32, labels, d);
                        self.emit("f32.convert_i32_s");
                    } else {
                        self.expr(Ty::F64, labels, d);
                        self.emit("f32.demote_f64");
                    }
                }
                Ty::F64 => {
                    if self.r.chance(0.5) {
                        self.expr(Ty::F32, labels, d);
                        self.emit("f64.promote_f32");
                    } else {
                        self.expr(Ty::I64, labels, d);
                        self.emit("f64.convert_i64_u");
                    }
                }
            },
            "tee" => {
                self.expr(ty, labels, d);
                let local = self.pick(ty.locals());
                self.emit(format!("local.tee {local}"));
            }
            "select" => {
                self.expr(ty, labels, d);
                self.expr(ty, labels, d);
                self.expr(Ty::I32, labels, d);
                if self.r.chance(0.5) {
                    self.emit("select");
                } else {
                    self.emit(format!("select (result {n})"));
                }
            }
            "load" => {
                self.expr(Ty::I32, labels, d);
                self.emit(format!("{n}.load"));
            }
            "loadc" => {
                let address = self.pick(&[0, 4, 8]);
                self.emit(format!("i32.const {address}"));
                self.emit(format!("{n}.load"));
            }
            "narrow" => {
                let address = self.pick(&[0, 4, 8]);
                self.emit(format!("i32.const {address}"));
                self.emit("i64.load32_u");
            }
            "aload" => {
                let address = self.pick(&[0, 4, 8]);
                self.emit(format!("i32.const {address}"));
                self.emit("i32.atomic.load");
            }
            "call" => {
                self.expr(Ty::I32, labels, d);
                self.emit("call 0");
            }
            "callg" => {
                self.expr(Ty::I32, labels, d);
                self.emit("call 1");
            }
            "callind" => {
                self.expr(Ty::I32, labels, d);
                self.expr(Ty::I32, labels, d);
                self.emit("call_indirect (type 0)");
            }
            "callref" => {
                self.expr(Ty::I32, labels, d);
                self.emit("ref.func 1");
                self.emit("call_ref 0");
            }
            "multicall" => {
                // call 2: (i64 i32) -> (i32 i64)
                self.expr(Ty::I64, labels, d);
                self.expr(Ty::I32, labels, d);
                self.emit("call 2");
                if ty == Ty::I32 {
                    let local = self.pick(Ty::I64.locals());
                    self.emit(format!("local.set {local}"));
                } else {
                    // keep i64 on top: swap via local
                    self.emit("local.set 5");
                    self.emit("local.set 3");
                    self.emit("local.get 5");
                }
            }
            "atomic" => {
                self.expr(Ty::I32, labels, d);
                self.expr(ty, labels, d);
                self.emit(if ty == Ty::I32 {
                    "i32.atomic.rmw.add"
                } else {
                    "i64.atomic.rmw.xchg"
                });
            }
            "grow" => {
                self.expr(Ty::I32, labels, d);
                self.emit("memory.grow");
            }
            "tsize" => self.emit("table.size 0"),
            "refsel" => {
                self.refexpr(labels, d);
                self.refexpr(labels, d);
                self.expr(Ty::I32, labels, d);
                self.emit("select (result funcref)");
                self.emit("ref.is_null");
            }
            "blockr" => {
                self.emit(format!("block (result {n})"));
                let inner = Self::with(labels, vec![n]);
                let count = self.r.range(0, 3) as usize;
                self.stmts(&inner, d, Some(count));
                self.expr(ty, &inner, d);
                self.emit("end");
            }
            "loopr" => {
                self.emit(format!("loop (result {n})"));
                let inner = Self::with(labels, vec![]);
                let count = self.r.range(1, 3) as usize;
                self.stmts(&inner, d, Some(count));
                self.expr(ty, &inner, d);
                self.emit("end");
            }
            "multi" => {
                // block (result ty i32), then consume the i32.
                self.emit(format!("block (result {n} i32)"));
                let inner = Self::with(labels, vec![n, "i32"]);
                let count = self.r.range(0, 3) as usize;
                self.stmts(&inner, d, Some(count));
                self.expr(ty, &inner, d);
                self.expr(Ty::I32, &inner, d);
                self.emit("end");
                let local = self.pick(Ty::I32.locals());
                self.emit(format!("local.set {local}"));
            }
            "blockparam" => {
                self.expr(Ty::I32, labels, d);
                self.emit("block (param i32) (result i32)");
                let inner = Self::with(labels, vec!["i32"]);
                let count = self.r.range(0, 2) as usize;
                self.stmts(&inner, d, Some(count));
                self.expr(Ty::I32, &inner, d);
                self.emit("i32.add");
                self.emit("end");
            }
            "ifr" => {
                self.expr(Ty::I32, labels, d);
                self.emit(format!("if (result {n})"));
                let inner = Self::with(labels, vec![n]);
                let count = self.r.range(0, 2) as usize;
                self.stmts(&inner, d, Some(count));
                self.expr(ty, &inner, d);
                self.emit("else");
                let count = self.r.range(0, 2) as usize;
                self.stmts(&inner, d, Some(count));
                self.expr(ty, &inner, d);
                self.emit("end");
            }
            "ifparam" => {
                self.expr(ty, labels, d);
                self.expr(Ty::I32, labels, d);
                self.emit(format!("if (param {n}) (result {n})"));
                let inner = Self::with(labels, vec![n]);
                self.arm(ty, &inner, d);
                if self.r.chance(0.6) {
                    self.emit("else");
                    self.arm(ty, &inner, d);
                }
                self.emit("end");
            }
            "loopparam" => {
                self.expr(ty, labels, d);
                self.emit(format!("loop (param {n}) (result {n})"));
                let inner = Self::with(labels, vec![n]);
                self.arm(ty, &inner, d);
                self.expr(Ty::I32, &inner, d);
                self.emit("br_if 0");
                self.arm(ty, &inner, d);
                self.emit("end");
            }
            "trytable" => {
                // block (result i32) try_table (result i32) (catch 0 0) ... end end
                self.emit("block (result i32)");
                let handler = Self::with(labels, vec!["i32"]);
                let mut clauses = vec!["(catch 0 0)".to_owned()];
                self.extra_catches(&handler, &mut clauses);
                self.emit(format!("try_table (result i32) {}", clauses.join(" ")));
                let inner = Self::with(&handler, vec!["i32"]);
                let count = self.r.range(0, 3) as usize;
                self.stmts(&inner, d, Some(count));
                self.expr(Ty::I32, &inner, d);
                self.emit("end");
                self.emit("end");
            }
            other => panic!("{other}"),
        }
    }
}

pub(crate) fn generate(seed: u64) -> Vec<String> {
    let mut generator = Gen {
        r: Rng(seed.wrapping_mul(0x2545_F491_4F6C_DD1D) ^ 0xF00D),
        out: Vec::new(),
        budget: 260,
    };
    let count = generator.r.range(2, 6) as usize;
    generator.stmts(&[vec!["i32"]], 0, Some(count));
    generator.expr(Ty::I32, &[vec!["i32"]], 0);
    generator.out
}

pub(crate) fn module_text(body: &[String]) -> String {
    format!(
        r#"(module
  (type (func (param i32) (result i32)))
  (import "env" "imp" (func (type 0)))
  (memory 1 1 shared)
  (table 4 funcref)
  (global (mut i32) (i32.const 0))
  (global (mut i64) (i64.const 0))
  (tag (param i32))
  (tag (param i64 i32))
  (func (type 0) local.get 0)
  (func (param i64 i32) (result i32 i64) local.get 1 local.get 0)
  (func (param i32 i32) (result i32) (local i32 i32 i64 i64 f32 f64)
    {}
  )
  (elem declare func 1)
)"#,
        body.join("\n    ")
    )
}
