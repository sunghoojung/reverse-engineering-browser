//! Tests of the reb-api commands. Each child module holds the tests of one
//! topic.
use super::catalog::{
    describe, describe_text, include_components, missing_parameter, operations, read_only_eligible,
    references, resolve, specification,
};
use super::cli::{Action, Options};
use super::endpoint::{read_endpoint_file, read_session_endpoint, validated_loopback_root};
use super::exchange::{
    CompletedExchange, ExchangeRequest, bounded_http_error, exchange, ignored_filters, late_answer,
    wait_allowance,
};
use clap::Parser;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{Read, Seek, SeekFrom, Write},
};

#[path = "tests/catalog.rs"]
mod catalog;
#[path = "tests/cli.rs"]
mod cli;
#[path = "tests/endpoint.rs"]
mod endpoint;
#[path = "tests/exchange.rs"]
mod exchange;
