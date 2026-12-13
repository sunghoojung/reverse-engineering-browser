//! Seeded module generators for the property tests and the value corpus:
//! random bodies, typed bodies that validate, and value programs.
use std::fmt::Write as _;

/// Small valid i32 stack programs mixing calls, loads, stores, globals,
/// locals, trapping division and conditional branches.
pub(super) fn generated(seed: u64) -> String {
    let mut state = seed
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    let mut next = move |bound: u64| {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 33) % bound
    };
    let mut body = String::new();
    let mut height = 0u32;
    let mut open = 0u32;
    for _ in 0..80 {
        let choice = next(13);
        let op = match choice {
            0 => {
                height += 1;
                format!("i32.const {}", next(9))
            }
            1 => {
                height += 1;
                format!("local.get {}", next(3))
            }
            2 if height >= 1 => {
                height -= 1;
                format!("local.set {}", next(3))
            }
            3 if height >= 1 => format!("local.tee {}", next(3)),
            4 => {
                height += 1;
                "global.get 0".into()
            }
            5 if height >= 1 => {
                height -= 1;
                "global.set 0".into()
            }
            6 if height >= 1 => "call $f".into(),
            7 => {
                height += 1;
                "call $g".into()
            }
            8 if height >= 1 => "i32.load offset=4".into(),
            9 if height >= 2 => {
                height -= 2;
                "i32.store".into()
            }
            10 if height >= 2 => {
                height -= 1;
                if next(2) == 0 {
                    "i32.add".into()
                } else {
                    "i32.div_s".into()
                }
            }
            11 if open < 3 && height == 0 => {
                open += 1;
                "block".into()
            }
            12 if open > 0 && height >= 1 => {
                height -= 1;
                "br_if 0".into()
            }
            _ if open > 0 && height == 0 => {
                open -= 1;
                "end".into()
            }
            _ => {
                height += 1;
                "i32.const 3".into()
            }
        };
        body.push(' ');
        body.push_str(&op);
    }
    // Close blocks only at an empty stack, as a block without a result needs.
    for _ in 0..height {
        body.push_str(" drop");
    }
    for _ in 0..open {
        body.push_str(" end");
    }
    format!(
        "(module (memory 1) (global (mut i32) (i32.const 0))
               (func $f (param i32) (result i32) local.get 0) (func $g (result i32) i32.const 1)
               (func (param i32) (local i32 i32) {body}))"
    )
}

/// A typed generator of valid modules: i32 programs with nested block,
/// loop, if/else and try_table frames, br, br_if and br_table at any
/// depth, return_call, select, tee, memory.grow, a multi-value call and
/// throw. It tracks the operand stack height per frame and the arity of
/// each label, so every module it writes validates.
pub(super) fn typed(seed: u64) -> String {
    #[derive(Clone, Copy, PartialEq)]
    enum Frame {
        Block,
        Loop,
        If,
        TryTable,
    }
    struct Open {
        kind: Frame,
        base: u32,
        results: u32,
        dead: bool,
    }
    let arity = |open: &Open| {
        if open.kind == Frame::Loop {
            0
        } else {
            open.results
        }
    };
    let mut state = seed ^ 0x9e37_79b9_7f4a_7c15;
    let mut next = move |bound: u64| {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 33) % bound
    };
    let mut body = String::new();
    let mut emit = |text: &str, body: &mut String| {
        body.push(' ');
        body.push_str(text);
    };
    // Frame 0 is the function, with one i32 result.
    let mut frames = vec![Open {
        kind: Frame::Block,
        base: 0,
        results: 1,
        dead: false,
    }];
    let mut height = 0u32;
    let close = |frames: &mut Vec<Open>,
                 height: &mut u32,
                 body: &mut String,
                 emit: &mut dyn FnMut(&str, &mut String)| {
        let open = frames.pop().unwrap();
        let need = open.base + open.results;
        if !open.dead {
            while *height > need {
                emit("drop", body);
                *height -= 1;
            }
            while *height < need {
                emit("i32.const 1", body);
                *height += 1;
            }
        }
        if open.kind == Frame::If && open.results == 1 {
            emit("else i32.const 2", body);
        }
        emit("end", body);
        *height = need;
    };
    for _ in 0..20 + next(60) {
        let depth = frames.len();
        let available = height - frames[depth - 1].base;
        match next(33) {
            0 | 1 => {
                emit(&format!("i32.const {}", next(9)), &mut body);
                height += 1;
            }
            2..=4 => {
                emit(&format!("local.get {}", next(3)), &mut body);
                height += 1;
            }
            5 if available >= 1 => {
                emit(&format!("local.set {}", next(3)), &mut body);
                height -= 1;
            }
            6 | 7 if available >= 1 => emit(&format!("local.tee {}", next(3)), &mut body),
            8 => {
                emit("global.get 0", &mut body);
                height += 1;
            }
            9 if available >= 1 => {
                emit("global.set 0", &mut body);
                height -= 1;
            }
            10 if available >= 1 => emit("call $f", &mut body),
            11 => {
                emit("call $g", &mut body);
                height += 1;
            }
            12 if available >= 1 => {
                emit("call $h", &mut body);
                height -= 1;
            }
            13 => {
                emit("call $two", &mut body);
                height += 2;
            }
            14 if available >= 1 => emit("i32.load offset=4", &mut body),
            15 if available >= 2 => {
                emit("i32.store", &mut body);
                height -= 2;
            }
            16 if available >= 2 => {
                emit(
                    if next(2) == 0 { "i32.add" } else { "i32.div_s" },
                    &mut body,
                );
                height -= 1;
            }
            17 if available >= 3 => {
                emit("select", &mut body);
                height -= 2;
            }
            18 if available >= 1 => emit("memory.grow", &mut body),
            19 if available >= 1 => {
                emit("drop", &mut body);
                height -= 1;
            }
            20 | 21 if depth < 6 => {
                let results = next(2) as u32;
                let kind = match next(4) {
                    1 => Frame::Loop,
                    2 if available >= 1 => Frame::If,
                    3 => Frame::TryTable,
                    _ => Frame::Block,
                };
                let ty = if results == 1 { " (result i32)" } else { "" };
                let opener = match kind {
                    Frame::Block => "block",
                    Frame::Loop => "loop",
                    Frame::If => {
                        height -= 1;
                        "if"
                    }
                    Frame::TryTable => "try_table",
                };
                emit(&format!("{opener}{ty}"), &mut body);
                frames.push(Open {
                    kind,
                    base: height,
                    results,
                    dead: false,
                });
            }
            22 | 23 if available >= 1 => {
                let label = next(depth as u64) as usize;
                if available > arity(&frames[depth - 1 - label]) {
                    emit(&format!("br_if {label}"), &mut body);
                    height -= 1;
                }
            }
            24 if available >= 1 => {
                let first = next(depth as u64) as usize;
                let carried = arity(&frames[depth - 1 - first]);
                if available > carried {
                    let mut labels: Vec<String> = (0..depth)
                        .filter(|label| {
                            arity(&frames[depth - 1 - label]) == carried && next(2) == 0
                        })
                        .map(|label| label.to_string())
                        .collect();
                    labels.push(first.to_string());
                    emit(&format!("br_table {}", labels.join(" ")), &mut body);
                    frames.last_mut().unwrap().dead = true;
                }
            }
            25 => {
                let label = next(depth as u64) as usize;
                if available >= arity(&frames[depth - 1 - label]) {
                    emit(&format!("br {label}"), &mut body);
                    frames.last_mut().unwrap().dead = true;
                }
            }
            26 if available >= 1 => {
                emit("return_call $f", &mut body);
                frames.last_mut().unwrap().dead = true;
            }
            27 if available >= 1 => {
                emit("throw $e", &mut body);
                frames.last_mut().unwrap().dead = true;
            }
            28 | 29 if depth > 1 => close(&mut frames, &mut height, &mut body, &mut emit),
            // A handler in this function that reads a local the try body
            // writes around calls and throws that can reach it.
            30..=32 if depth < 6 => {
                let written = next(3);
                emit("block try_table (catch_all 0)", &mut body);
                let steps = 1 + next(4);
                for _ in 0..steps {
                    let piece = match next(6) {
                        0 => format!("i32.const {} local.set {written}", next(9)),
                        1 => format!("i32.const {} local.tee {written} call $f drop", next(9)),
                        2 => format!(
                            "call $g local.get {written} i32.const 1 i32.add local.set {written} drop"
                        ),
                        3 => format!(
                            "i32.const {} call $f i32.const {} local.set {written} drop",
                            next(9),
                            next(9)
                        ),
                        4 => format!(
                            "local.get {written} i32.const 1 local.tee {written} call $f i32.add drop"
                        ),
                        _ => "i32.const 1 throw $e".to_owned(),
                    };
                    let throws = piece.ends_with("throw $e");
                    emit(&piece, &mut body);
                    if throws {
                        break;
                    }
                }
                emit(&format!("end end local.get {written}"), &mut body);
                height += 1;
            }
            _ => {}
        }
        if frames.last().unwrap().dead {
            if frames.len() == 1 {
                return typed_module(&body);
            }
            // Code after an unconditional transfer: the frame ends here.
            close(&mut frames, &mut height, &mut body, &mut emit);
        }
    }
    while frames.len() > 1 {
        close(&mut frames, &mut height, &mut body, &mut emit);
    }
    while height > 1 {
        emit("drop", &mut body);
        height -= 1;
    }
    if height == 0 {
        emit("i32.const 0", &mut body);
    }
    typed_module(&body)
}
fn typed_module(body: &str) -> String {
    format!(
        r#"(module (memory 1) (global (mut i32) (i32.const 0)) (tag $e (param i32))
              (func $f (param i32) (result i32) local.get 0) (func $g (result i32) i32.const 1)
              (func $h (param i32)) (func $two (result i32 i32) i32.const 1 i32.const 2)
              (func (param i32) (result i32) (local i32 i32) {body}))"#
    )
}

/// i32 programs whose callees are imports that log their calls, so a
/// listing can be run against a real engine: `f` and `mv` throw on 13,
/// `thr` throws on odd values, `tick` bounds loops. Frames include try_table
/// with catch_all to an outer label, loops with parameters, and
/// br/br_if/br_table at depth, tail calls and call_indirect.
pub(super) fn value_program(seed: u64) -> String {
    #[derive(Clone, Copy, PartialEq)]
    enum Frame {
        Block,
        Loop,
        If,
        Else,
        Try,
        /// A legacy try body; its catch_all arm is `LegacyArm`.
        Legacy,
        LegacyArm,
    }
    struct Open {
        kind: Frame,
        params: usize,
        results: usize,
        base: usize,
    }
    let label = |open: &Open| {
        if open.kind == Frame::Loop {
            open.params
        } else {
            open.results
        }
    };
    let mut state = seed.wrapping_mul(0xd1b5_4a32_d192_ed03) | 1;
    let mut next = move |bound: u64| {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 33) % bound
    };
    let mut body = String::new();
    macro_rules! emit {
        ($($text:tt)*) => {{
            body.push(' ');
            let _ = write!(body, $($text)*);
        }};
    }
    let mut height = 0usize;
    let mut frames = vec![Open {
        kind: Frame::Block,
        params: 0,
        results: 2,
        base: 0,
    }];
    let mut dead = false;
    let legacy = seed.is_multiple_of(3);
    for _ in 0..15 + next(80) {
        let available = height - frames.last().unwrap().base;
        match next(43) {
            0..=2 => {
                emit!("i32.const {}", next(9) as i64 - 2);
                height += 1;
            }
            3..=7 => {
                emit!("local.get {}", next(4));
                height += 1;
            }
            8 | 9 if available >= 1 => {
                emit!("local.set {}", next(4));
                height -= 1;
            }
            10..=13 if available >= 1 => emit!("local.tee {}", next(4)),
            14 => {
                emit!("global.get 0");
                height += 1;
            }
            15 if available >= 1 => {
                emit!("global.set 0");
                height -= 1;
            }
            16 | 17 if available >= 2 => {
                let ops = [
                    "add", "sub", "mul", "div_s", "rem_u", "xor", "lt_s", "shr_u", "eq",
                ];
                emit!("i32.{}", ops[next(9) as usize]);
                height -= 1;
            }
            18 if available >= 1 => emit!("i32.eqz"),
            19 if available >= 1 => emit!("call $f"),
            20 => {
                emit!("call $g");
                height += 1;
            }
            21 if available >= 1 => {
                emit!("call $h");
                height -= 1;
            }
            22 => {
                emit!("call $two");
                height += 2;
            }
            23 if available >= 1 => {
                emit!("call $thr");
                height -= 1;
            }
            24 if available >= 2 => {
                emit!("i32.const 1 i32.and call_indirect (type $t)");
                height -= 1;
            }
            25 if available >= 1 => emit!("i32.const 255 i32.and i32.load offset=4"),
            26 if available >= 2 => {
                emit!("i32.const 255 i32.and");
                emit!("i32.store offset=8");
                height -= 2;
            }
            27 if available >= 1 => {
                if next(2) == 0 {
                    emit!("i32.const 3 i32.and memory.grow");
                } else {
                    emit!("memory.size");
                    height += 1;
                }
            }
            28 if available >= 3 => {
                emit!("select");
                height -= 2;
            }
            29 if available >= 1 => {
                emit!("drop");
                height -= 1;
            }
            30 | 31 if frames.len() < 7 => {
                // Engines refuse a module that mixes legacy and new exception
                // handling, so a program uses one: every third seed legacy.
                let catching = if legacy { Frame::Legacy } else { Frame::Try };
                let kind = [Frame::Block, Frame::Block, Frame::Loop, Frame::If, catching]
                    [next(5) as usize];
                let cond = usize::from(kind == Frame::If);
                if available < cond {
                    continue;
                }
                // A legacy catch arm starts from an empty stack, so its
                // try takes no parameters.
                let params = if kind == Frame::Legacy {
                    0
                } else {
                    (next(3) as usize).min(available - cond)
                };
                let results = next(3) as usize;
                let mut signature = String::new();
                for _ in 0..params {
                    signature.push_str(" (param i32)");
                }
                for _ in 0..results {
                    signature.push_str(" (result i32)");
                }
                height -= cond;
                match kind {
                    Frame::Block => emit!("block{signature}"),
                    Frame::Loop => {
                        emit!("loop{signature}");
                        emit!("call $tick");
                    }
                    Frame::If => emit!("if{signature}"),
                    Frame::Try => {
                        // A catch_all to the nearest enclosing label that
                        // takes no values, other than the function's.
                        let mut clause = String::new();
                        for depth in 0..frames.len() - 1 {
                            let open = &frames[frames.len() - 1 - depth];
                            if open.kind != Frame::Loop && label(open) == 0 && next(2) == 0 {
                                let _ = write!(clause, " (catch_all {depth})");
                                break;
                            }
                        }
                        emit!("try_table{signature}{clause}");
                    }
                    Frame::Legacy => emit!("try{signature}"),
                    Frame::Else | Frame::LegacyArm => unreachable!(),
                }
                frames.push(Open {
                    kind,
                    params,
                    results,
                    base: height - params,
                });
            }
            32 if frames.len() < 6 => {
                emit!("block");
                frames.push(Open {
                    kind: Frame::Block,
                    params: 0,
                    results: 0,
                    base: height,
                });
            }
            33 | 34 if available >= 1 => {
                let depth = next(frames.len() as u64) as usize;
                if available > label(&frames[frames.len() - 1 - depth]) {
                    emit!("br_if {depth}");
                    height -= 1;
                }
            }
            35 if available >= 1 => {
                let first = next(frames.len() as u64) as usize;
                let carried = label(&frames[frames.len() - 1 - first]);
                if available > carried {
                    let mut labels: Vec<String> = (0..frames.len())
                        .filter(|depth| {
                            label(&frames[frames.len() - 1 - depth]) == carried && next(2) == 0
                        })
                        .map(|depth| depth.to_string())
                        .collect();
                    labels.push(first.to_string());
                    emit!("br_table {}", labels.join(" "));
                    dead = true;
                }
            }
            36 => {
                let depth = next(frames.len() as u64) as usize;
                if available >= label(&frames[frames.len() - 1 - depth]) {
                    emit!("br {depth}");
                    dead = true;
                }
            }
            37 if available >= 2 => {
                emit!("return");
                dead = true;
            }
            38 if available >= 1 => {
                // mv throws on 13, which no generated constant or input
                // makes, so a third of tail calls pass it: inside a
                // try_table or a legacy try the exception must escape the
                // handler. The pick is one draw as before and its parity
                // still chooses the callee, so every other choice a seed
                // makes is unchanged.
                let pick = next(6);
                if pick < 2 {
                    emit!("i32.const 13");
                }
                if pick % 2 == 0 {
                    emit!("return_call $mv");
                } else {
                    emit!("i32.const 0 return_call_indirect (type $tmv)");
                }
                dead = true;
            }
            39 if frames.len() > 1 => {
                let open = frames.last().unwrap();
                let need = open.base + open.results;
                while height > need {
                    emit!("drop");
                    height -= 1;
                }
                while height < need {
                    emit!("i32.const {}", next(5));
                    height += 1;
                }
                if open.kind == Frame::If {
                    height = open.base + open.params;
                    emit!("else");
                    frames.last_mut().unwrap().kind = Frame::Else;
                    continue;
                }
                if open.kind == Frame::Legacy {
                    height = open.base;
                    emit!("catch_all");
                    frames.last_mut().unwrap().kind = Frame::LegacyArm;
                    continue;
                }
                emit!("end");
                let open = frames.pop().unwrap();
                height = open.base + open.results;
            }
            // A handler in this function that reads a local the protected
            // code writes around calls that throw for some inputs.
            40..=42 if frames.len() < 6 => {
                let written = next(4);
                emit!(
                    "{}",
                    if legacy {
                        "try"
                    } else {
                        "block try_table (catch_all 0)"
                    }
                );
                for _ in 0..1 + next(4) {
                    match next(5) {
                        0 => emit!("i32.const {} local.set {written}", next(9)),
                        1 => emit!(
                            "i32.const {} local.tee {written} i32.const 1 call $thr drop",
                            next(9)
                        ),
                        2 => emit!(
                            "i32.const 13 call $f i32.const {} local.set {written} drop",
                            next(9)
                        ),
                        3 => emit!(
                            "local.get {written} i32.const 1 i32.add local.set {written} local.get 0 call $thr"
                        ),
                        _ => emit!("local.get 1 call $f local.set {written}"),
                    }
                }
                emit!("{}", if legacy { "catch_all end" } else { "end end" });
            }
            _ => {}
        }
        if dead {
            dead = false;
            if frames.len() == 1 {
                return value_module(&body);
            }
            let open = frames.last().unwrap();
            if open.kind == Frame::If {
                height = open.base + open.params;
                emit!("else");
                frames.last_mut().unwrap().kind = Frame::Else;
                continue;
            }
            if open.kind == Frame::Legacy {
                height = open.base;
                emit!("catch_all");
                frames.last_mut().unwrap().kind = Frame::LegacyArm;
                continue;
            }
            emit!("end");
            let open = frames.pop().unwrap();
            height = open.base + open.results;
        }
    }
    loop {
        let open = frames.last().unwrap();
        let need = open.base + open.results;
        while height > need {
            emit!("drop");
            height -= 1;
        }
        while height < need {
            emit!("i32.const {}", next(5));
            height += 1;
        }
        if frames.len() == 1 {
            break;
        }
        if open.kind == Frame::If {
            height = open.base + open.params;
            emit!("else");
            frames.last_mut().unwrap().kind = Frame::Else;
            continue;
        }
        if open.kind == Frame::Legacy {
            height = open.base;
            emit!("catch_all");
            frames.last_mut().unwrap().kind = Frame::LegacyArm;
            continue;
        }
        emit!("end");
        let open = frames.pop().unwrap();
        height = open.base + open.results;
    }
    // Every local reaches memory at the end, so a listing that reads a
    // wrong value into one differs from V8 even when the results do not.
    for local in 0..4 {
        emit!(
            "i32.const 0 local.get {local} i32.store offset={}",
            16 + 4 * local
        );
    }
    value_module(&body)
}
pub(super) fn value_module(body: &str) -> String {
    format!(
        r#"(module
  (import "env" "f" (func $f (param i32) (result i32)))
  (import "env" "g" (func $g (result i32)))
  (import "env" "h" (func $h (param i32)))
  (import "env" "two" (func $two (result i32 i32)))
  (import "env" "tick" (func $tick))
  (import "env" "thr" (func $thr (param i32)))
  (import "env" "mv" (func $mv (param i32) (result i32 i32)))
  (type $t (func (param i32) (result i32))) (type $tmv (func (param i32) (result i32 i32)))
  (memory (export "mem") 1)
  (global (export "g0") (mut i32) (i32.const 0))
  (table 2 funcref) (elem (i32.const 0) func $mv $f)
  (func (export "run") (param i32 i32) (result i32 i32) (local i32 i32) {body}))"#
    )
}
