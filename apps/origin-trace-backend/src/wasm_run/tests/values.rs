//! Request parsing and value literals: the contract spellings, range checks,
//! short float results and one expectation per read.
use super::super::{
    request::Typed,
    values::{encode, same, value},
};
use super::*;
use crate::validation;

#[test]
fn values_round_trip_and_refuse_out_of_range_literals() {
    for (ty, text) in [
        ("i32", "-1"),
        ("i64", "9223372036854775807"),
        ("f32", "1.5"),
        ("f64", "-0"),
        ("f32", "nan:0x7fc00001"),
        ("f64", "inf"),
        ("v128", "0x000000000000000000000000000000ff"),
        ("funcref", "null"),
    ] {
        let typed = Typed {
            ty: ty.into(),
            value: text.into(),
        };
        assert!(
            same(&encode(&value(&typed).unwrap()), &typed),
            "{ty} {text}"
        );
    }
    assert_eq!(
        encode(
            &value(&Typed {
                ty: "i32".into(),
                value: "4294967295".into()
            })
            .unwrap()
        )
        .value,
        "-1"
    );
    for (ty, text) in [
        ("i32", "4294967296"),
        ("i32", "1.0"),
        ("f32", "nan"),
        ("f32", "nan:0x00000001"),
        ("externref", "0"),
        ("i128", "1"),
    ] {
        assert!(
            value(&Typed {
                ty: ty.into(),
                value: text.into()
            })
            .is_err(),
            "{ty} {text}"
        );
    }
}

#[test]
fn a_request_without_confirmation_is_refused_before_anything_is_read() {
    for body in [
        json!({"artifact_id":"1","sha256":"0".repeat(64),"export":"run"}),
        json!({"artifact_id":"1","sha256":"0".repeat(64),"export":"run","confirm_offline_execution":false}),
    ] {
        let error = Request::parse(&serde_json::to_vec(&body).unwrap()[..]).unwrap_err();
        assert_eq!(error.status, 400);
        assert!(error.message.contains("confirm_offline_execution"));
    }
    let unknown = json!({"artifact_id":"1","sha256":"0".repeat(64),"export":"run",
        "confirm_offline_execution":true,"network":true});
    assert!(Request::parse(&serde_json::to_vec(&unknown).unwrap()[..]).is_err());
}

#[test]
fn long_float_results_are_short_literals_and_no_error_quotes_a_value() {
    let big = run(&fixture("floats.wat"), json!({}));
    assert_eq!(big["results"][0]["value"], "1e300");
    let small = run(&fixture("floats.wat"), json!({"export":"small"}));
    assert_eq!(small["results"][0]["value"], "1.2345678901234566e-50");
    for record in [&big, &small] {
        let mut full = record.clone();
        full["schema"] = json!(SCHEMA);
        assert!(validation::schema("WasmTypedValue", &full["results"][0], 500).is_ok());
    }
    // A forged record whose value breaks the contract is refused without
    // the validator's message, which quotes the value.
    let forged = json!({"results":[{"type":"f64","value":format!("SECRET{}", "9".repeat(80))}]});
    let error = checked(&forged).unwrap_err();
    assert!(
        !error.message.contains("SECRET") && !error.message.contains("999"),
        "{}",
        error.message
    );
    // Every request refusal names the problem, never the value itself.
    let long = format!("0.{}1", "0".repeat(80));
    for body in [
        json!({"args":[{"type":"f64","value":long}]}),
        json!({"args":[{"type":"f32","value":"1e40"}]}),
        json!({"args":[{"type":"f64","value":"infinity"}]}),
    ] {
        let mut full = json!({"artifact_id":"1","sha256":"0".repeat(64),"export":"echo","confirm_offline_execution":true});
        full["args"] = body["args"].clone();
        let error = Request::parse(&serde_json::to_vec(&full).unwrap()[..]).unwrap_err();
        let quoted = body["args"][0]["value"].as_str().unwrap();
        assert!(!error.message.contains(quoted), "{}", error.message);
    }
}

#[test]
fn float_literals_take_only_the_contract_spellings() {
    for (ty, text) in [
        ("f64", "-nan"),
        ("f64", "+nan"),
        ("f64", "NaN"),
        ("f64", "infinity"),
        ("f64", "+inf"),
        ("f64", "+1"),
        ("f64", ".5"),
        ("f64", "1e"),
        ("f32", "1e40"),
        ("f32", "-1e40"),
        ("f64", "1e400"),
    ] {
        assert!(
            value(&Typed {
                ty: ty.into(),
                value: text.into()
            })
            .is_err(),
            "{ty} {text}"
        );
    }
    for (ty, text, back) in [
        ("f64", "1e300", "1e300"),
        ("f64", "1.5e-3", "0.0015"),
        ("f32", "-0", "-0.0"),
        ("f64", "inf", "inf"),
        ("f32", "-inf", "-inf"),
        ("f64", "2", "2.0"),
        ("f64", "1E+2", "100.0"),
    ] {
        let parsed = value(&Typed {
            ty: ty.into(),
            value: text.into(),
        })
        .unwrap();
        assert_eq!(encode(&parsed).value, back, "{ty} {text}");
    }
    assert!(
        value(&Typed {
            ty: "i64".into(),
            value: "1".repeat(65)
        })
        .is_err()
    );
}

#[test]
fn integer_nan_and_v128_literals_take_only_the_contract_spellings() {
    for (ty, text) in [
        ("i32", "+1"),
        ("i32", "01"),
        ("i64", "-007"),
        ("i32", "-"),
        ("i32", " 1"),
        ("f32", "nan:0x0007fc00000"),
        ("f32", "nan:0x7fc0000"),
        ("f64", "nan:0x+7ff8000000000001"),
        ("v128", "+1"),
        ("v128", "0x+1"),
        ("v128", ""),
    ] {
        assert!(
            value(&Typed {
                ty: ty.into(),
                value: text.into()
            })
            .is_err(),
            "{ty} {text}"
        );
    }
    for (ty, text) in [
        ("i32", "0"),
        ("i32", "-0"),
        ("i64", "-12"),
        ("f32", "nan:0x7fc00001"),
        ("f64", "nan:0x7ff8000000000001"),
        ("v128", "0x1"),
    ] {
        assert!(
            value(&Typed {
                ty: ty.into(),
                value: text.into()
            })
            .is_ok(),
            "{ty} {text}"
        );
    }
}

#[test]
fn one_expectation_per_read() {
    let body = |memory: Value| {
        json!({"artifact_id":"1","sha256":"0".repeat(64),"export":"run","confirm_offline_execution":true,
            "memory_reads":[{"offset":0,"length":1},{"offset":1,"length":1}],"expect":{"memory":memory}})
    };
    let one_each = body(json!([{"read":0,"hex":"53"},{"read":1,"hex":"45"}]));
    assert!(Request::parse(&serde_json::to_vec(&one_each).unwrap()[..]).is_ok());
    let guesses = body(json!([{"read":0,"hex":"52"},{"read":0,"hex":"53"}]));
    let error = Request::parse(&serde_json::to_vec(&guesses).unwrap()[..]).unwrap_err();
    assert!(
        error.message.contains("one expected memory entry per read"),
        "{}",
        error.message
    );
}
