//! The Prettier target sample, kept tokens, comments and statement
//! boundaries, and refused input.
use super::*;
use crate::source_format::whitespace_only;

// Shared with tools/check-source-format-ui.mjs.
const SAMPLE: &str = include_str!("../../../../tools/fixtures/source-format/minified.js");
const TARGET: &str = include_str!("../../../../tools/fixtures/source-format/minified.prettier.js");

fn layout(source: &str) -> String {
    let text = format(source).unwrap();
    assert!(whitespace_only(source, &text), "{text}");
    text
}

#[test]
fn minified_sample_matches_the_prettier_target_and_is_stable() {
    assert_eq!(layout(SAMPLE), TARGET);
    assert_eq!(layout(TARGET), TARGET);
}

#[test]
fn layouts_keep_tokens_comments_and_statement_boundaries() {
    let cases = [
        (
            "function g(){/* only comment */}var h={/* c */};a(/* x */b,c// tail\n);",
            "function g() {\n  /* only comment */\n}\nvar h = {\n  /* c */\n};\na(\n  /* x */ b,\n  c // tail\n);\n",
        ),
        ("a\n++b\nx=1", "a\n++b\nx = 1\n"),
        ("let d=1\n[1,2].map(x=>x)", "let d = 1[1, 2].map(x => x)\n"),
        (
            "var a=1 .toString()+-(-b)- -c+ +d;",
            "var a = 1 .toString() + -(-b) - -c + +d;\n",
        ),
        (
            "setTimeout(function(){go()},500);",
            "setTimeout(function () {\n  go()\n}, 500);\n",
        ),
        (
            "$(document).ready(function(){$('.a').addClass('b').fadeIn(200).on('click',function(){go()})});",
            "$(document).ready(function () {\n  $('.a')\n    .addClass('b')\n    .fadeIn(200)\n    .on('click', function () {\n      go()\n    })\n});\n",
        ),
        (
            "if(a)b();else c();do x++;while(y)",
            "if (a) b();\nelse c();\ndo x++;\nwhile (y)\n",
        ),
        (
            "x=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa?bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb:function(){return c};",
            "x = aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n  ? bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\n  : function () {\n      return c\n    };\n",
        ),
    ];
    for (source, expected) in cases {
        assert_eq!(layout(source), expected, "{source}");
    }
    for source in [
        "#!/usr/bin/env node\n'use strict';/*! keep */\nclass A extends B{static #p=1;constructor(x){super(x)}get v(){return this.#p}static async*g(){yield*h()}[k](){}}",
        "switch(x){case 1:case 2:f();break;default:{g()}}try{a()}catch{b()}finally{c()}",
        "outer:for(var i in o){if(i)continue outer}for(const[k,v]of m)x(k,v);for(;;){}for(i=0;;i++);",
        "const{a,b:{c},...r}=o,[x,,y=3,...z]=w;({a,b}=c);var t=`a${b+`c${d}`}`+tag`e${f}`+/re+/gi.source;",
        "export default async function(){for await(const x of y){}}export*from'm';import q,{r as s}from'n';",
    ] {
        layout(source);
    }
}

#[test]
fn comments_after_the_last_token_keep_their_text_and_end_the_output() {
    let cases = [
        (
            "a;//# sourceMappingURL=app.js.map",
            "a; //# sourceMappingURL=app.js.map\n",
        ),
        (
            "a;\n//# sourceMappingURL=app.js.map\n",
            "a;\n//# sourceMappingURL=app.js.map\n",
        ),
        ("a; // tail", "a; // tail\n"),
        ("a; /* end */", "a; /* end */\n"),
        ("a;\n\n/* end */\n", "a;\n\n/* end */\n"),
        (
            "a; /* one */ /* two */ // three",
            "a; /* one */ /* two */ // three\n",
        ),
        ("// only", "// only\n"),
        ("/* only */\n", "/* only */\n"),
        ("/* one */\n\n// two\n", "/* one */\n\n// two\n"),
    ];
    for (source, expected) in cases {
        assert_eq!(layout(source), expected, "{source}");
        assert_eq!(layout(expected), expected, "{source}");
    }
}

#[test]
fn a_line_comment_keeps_its_trailing_spaces() {
    for (source, expected) in [
        ("// hi   \na;\n", "// hi   \na;\n"),
        ("a; // tail  \nb;", "a; // tail  \nb;\n"),
        ("a; // end   ", "a; // end   \n"),
        ("f(a, // first  \nb)", "f(\n  a, // first  \n  b\n)\n"),
    ] {
        assert_eq!(layout(source), expected, "{source}");
        assert_eq!(layout(expected), expected, "{source}");
    }
}

#[test]
fn broken_syntax_is_refused() {
    assert_eq!(format("function(){"), Err(Refusal::Parse));
}
