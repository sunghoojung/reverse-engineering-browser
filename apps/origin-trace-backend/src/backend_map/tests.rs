use super::declared::{csp_hosts, header_names, link_hosts};
use super::document::DECLARED_CONFIDENCE;
use super::rules::parse_prefix;
use super::*;

#[test]
fn embedded_rules_compile_and_resolve() {
    let rules = &*RULES;
    assert!(rules.technologies.len() > 100);
    assert!(rules.signals.iter().all(|signal| signal.weight > 0));
    for provider in ["cloudflare", "fastly", "cloudfront", "aws", "gcp", "google"] {
        assert!(
            rules.providers.iter().any(|known| known.id == provider),
            "{provider}"
        );
    }
}

#[test]
fn review_mistakes_are_refused() {
    let ranges = RANGES;
    let file = |technologies: Value| {
        json!({"format": RULES_FORMAT, "reviewed": "2026-11-25",
            "categories": [{"id": "hosting", "label": "Hosting"}],
            "technologies": technologies})
        .to_string()
    };
    let signal = |extra: Value| {
        let mut out = json!({"id": "s", "on": "response_header", "name": "server",
            "weight": 50, "tier": "vendor", "description": "d"});
        for (key, value) in extra.as_object().unwrap() {
            out[key] = value.clone();
        }
        out
    };
    let one = |extra: Value| {
        file(json!([{"id": "a", "name": "A", "category": "hosting", "signals": [signal(extra)]}]))
    };
    assert!(compile(&one(json!({})), ranges).is_ok());
    for bad in [
        json!({"name": "Server"}),
        json!({"weight": 0}),
        json!({"weight": 101}),
        json!({"pattern": "("}),
        json!({"pattern": "^a$", "capture": {"name": "x", "group": 1}}),
        json!({"on": "cookie", "name": null, "pattern": "^(a)$", "capture": {"name": "x", "group": 1}}),
        json!({"on": "remote_address", "name": null}),
        json!({"on": "remote_address", "name": null, "ranges": "nobody"}),
        json!({"mime": "html"}),
        json!({"surprise": true}),
    ] {
        assert!(compile(&one(bad.clone()), ranges).is_err(), "{bad}");
    }
    let cycle = file(json!([
        {"id": "a", "name": "A", "category": "hosting", "implies": ["b"], "signals": []},
        {"id": "b", "name": "B", "category": "hosting", "implies": ["a"], "signals": []},
    ]));
    assert!(compile(&cycle, ranges).is_err());
    let unknown = file(json!([{"id": "a", "name": "A", "category": "nope", "signals": []}]));
    assert!(compile(&unknown, ranges).is_err());
}

#[test]
fn ranges_match_by_prefix() {
    let rules = &*RULES;
    let of = |text: &str| -> Vec<&str> {
        providers_of(rules, text.parse().unwrap())
            .into_iter()
            .map(|index| rules.providers[index].id.as_str())
            .collect()
    };
    assert_eq!(of("104.16.1.1"), ["cloudflare"]);
    assert_eq!(of("151.101.1.1"), ["fastly"]);
    assert_eq!(of("2606:4700::1"), ["cloudflare"]);
    assert!(of("192.0.2.1").is_empty());
    assert!(parse_prefix("10.0.0.1/8").is_err());
    assert!(parse_prefix("10.0.0.0/33").is_err());
}

#[test]
fn identifiers_collapse_to_their_shape() {
    assert_eq!(template("/api/users/42/orders"), "/api/users/{int}/orders");
    assert_eq!(
        template("/v1/items/3f2b8c1e-7a4d-4c2b-9f1e-2a3b4c5d6e7f"),
        "/v1/items/{uuid}"
    );
    assert_eq!(
        template("/posts/507f1f77bcf86cd799439011"),
        "/posts/{objectid}"
    );
    assert_eq!(template("/x/01ARZ3NDEKTSV4RRFFQ69G5FAV"), "/x/{ulid}");
    assert_eq!(
        template("/customers/cus_NffrFeUfNV2Hib"),
        "/customers/{cus_id}"
    );
    assert_eq!(
        template("/blob/9f86d081884c7d659a2feaa0c55ad015"),
        "/blob/{hex}"
    );
    assert_eq!(template("/day/2026-11-25"), "/day/{date}");
    assert_eq!(template("/api/graphql"), "/api/graphql");
    assert_eq!(template("/"), "/");
    assert_eq!(
        static_prefix("/_next/static/chunks/main-abc.js"),
        "/_next/static"
    );
    assert_eq!(static_prefix("/favicon.ico"), "/");
}

fn entry(
    url: &str,
    request: Value,
    response: Value,
    address: Option<&str>,
    body: Option<&str>,
) -> Value {
    let mut out = json!({
        "request": {"method": "GET", "url": url, "headers": request},
        "response": {"status": 200, "httpVersion": "HTTP/2", "headers": response, "content": {}},
        "_reb": {"request_id": "17", "hop": 0, "outcome": "complete", "protocol": "h2"},
    });
    if let Some(address) = address {
        out["serverIPAddress"] = json!(address);
    }
    if let Some(body) = body {
        out["response"]["content"]["text"] = json!(body);
    }
    out
}

#[test]
fn a_vercel_next_supabase_session_maps_its_stack_without_values() {
    let mut map = Map::default();
    let document = json!({"id": "1", "type": "doc", "main_frame": true, "mime_type": "text/html"});
    map.add_row(
        &document,
        &[entry(
            "https://app.example.com/",
            json!([{"name": "Cookie", "value": "sid=COOKIE-SECRET; __client_uat=1"}]),
            json!([
                {"name": "Server", "value": "Vercel"},
                {"name": "X-Vercel-Id", "value": "iad1::fra1::abcde-1732560000000-0123456789ab"},
                {"name": "X-Powered-By", "value": "Next.js"},
                {"name": "Set-Cookie", "value": "__session=JWT-SECRET; Path=/"},
                {"name": "X-Session-Token", "value": "HEADER-SECRET"},
            ]),
            Some("76.76.21.21"),
            Some("<html><script>self.__next_f.push([1])</script></html>"),
        )],
    );
    let api = json!({"id": "2", "type": "xhr", "mime_type": "application/json"});
    map.add_row(
        &api,
        &[entry(
            "https://abcdefghijklmnopqrst.supabase.co/rest/v1/todos?select=*&id=eq.4",
            json!([{"name": "X-Client-Info", "value": "supabase-js-web/2.45.4"},
                {"name": "Authorization", "value": "Bearer AUTH-SECRET"}]),
            json!([{"name": "CF-Ray", "value": "8e1b2c3d4e5f6a7b-SJC"}, {"name": "Server", "value": "cloudflare"}]),
            Some("104.18.38.10"),
            None,
        )],
    );
    let user = json!({"id": "3", "type": "xhr", "mime_type": "application/json"});
    map.add_row(
        &user,
        &[entry(
            "https://app.example.com/api/users/42",
            json!([]),
            json!([]),
            None,
            None,
        )],
    );
    let out = map.document(json!({"complete": true}));
    let text = out.to_string();
    for secret in [
        "COOKIE-SECRET",
        "JWT-SECRET",
        "HEADER-SECRET",
        "AUTH-SECRET",
        "1732560000000",
    ] {
        assert!(!text.contains(secret), "{secret} leaked");
    }
    let find = |id: &str| {
        out["technologies"]
            .as_array()
            .unwrap()
            .iter()
            .find(|technology| technology["id"] == id)
            .cloned()
            .unwrap_or_else(|| panic!("no {id} in {out:#}"))
    };
    let vercel = find("vercel");
    assert_eq!(vercel["confidence"], 100);
    assert_eq!(vercel["party"], "first_party");
    assert_eq!(vercel["details"]["edge_region"][0]["value"], "iad1");
    assert_eq!(vercel["signals"][0]["hosts"][0]["first"]["row_id"], "1");
    let next = find("nextjs");
    assert_eq!(next["basis"], "direct");
    let react = find("react");
    assert_eq!(react["basis"], "implied");
    assert_eq!(react["implied_by"], json!(["nextjs"]));
    let supabase = find("supabase");
    assert_eq!(supabase["party"], "third_party");
    assert_eq!(
        supabase["details"]["project"][0]["value"],
        "abcdefghijklmnopqrst"
    );
    assert_eq!(supabase["details"]["client_version"][0]["value"], "2.45.4");
    assert_eq!(find("postgresql")["basis"], "implied");
    assert_eq!(vercel["scope"], "site");
    assert_eq!(react["scope"], "site");
    assert_eq!(supabase["scope"], "service");
    assert_eq!(find("postgresql")["scope"], "service");
    let cloudflare = find("cloudflare");
    assert_eq!(cloudflare["details"]["pop"][0]["value"], "SJC");
    assert!(
        cloudflare["signals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|signal| signal["on"] == "remote_address")
    );
    // Clerk is matched by its cookie name only.
    assert_eq!(find("clerk")["signals"][0]["on"], "cookie");
    assert_eq!(out["first_party"]["sites"], json!(["example.com"]));
    let hosts = out["hosts"].as_array().unwrap();
    assert_eq!(hosts[0]["host"], "app.example.com");
    assert_eq!(hosts[0]["role"], "document");
    let routes = hosts[0]["routes"].as_array().unwrap();
    assert!(
        routes
            .iter()
            .any(|route| route["template"] == "/api/users/{int}" && route["api_style"] == "json")
    );
    let supabase_host = hosts
        .iter()
        .find(|host| host["host"] == "abcdefghijklmnopqrst.supabase.co")
        .unwrap();
    assert_eq!(
        supabase_host["routes"][0]["query_keys"],
        json!(["id", "select"])
    );
    assert_eq!(
        supabase_host["addresses"][0]["ranges"],
        json!(["cloudflare"])
    );
    assert_eq!(out["coverage"]["credential_values_dropped"], 4);
}

#[test]
fn policies_cors_and_bundles_declare_what_was_not_contacted() {
    let mut map = Map::default();
    let document = json!({"id": "1", "type": "doc", "main_frame": true, "mime_type": "text/html"});
    map.add_row(
        &document,
        &[entry(
            "https://www.shop.test/",
            json!([]),
            json!([
                {"name": "Content-Security-Policy", "value": "default-src 'self'; connect-src 'self' https://*.supabase.co wss://ws-us3.pusher.com https://api.shop.test:8443; script-src 'nonce-abc' js.stripe.com https:"},
                {"name": "Report-To", "value": "{\"group\":\"cf-nel\",\"max_age\":604800,\"endpoints\":[{\"url\":\"https://a.nel.cloudflare.com/report/v4?s=SIGNATURE\"}]}"},
                {"name": "Link", "value": "<https://o1.ingest.sentry.io>; rel=preconnect, </style.css>; rel=preload"},
                {"name": "Access-Control-Expose-Headers", "value": "Content-Range, X-Total-Count"},
                {"name": "Access-Control-Allow-Headers", "value": "authorization, x-client-info, apikey, apollo-require-preflight"},
                {"name": "X-Matched-Path", "value": "/products/[slug]"},
                {"name": "ETag", "value": "\"5e1f1c2a-264\""},
            ]),
            None,
            Some("<html><script>fetch('https://api.shop.test/v2/cart');fetch('https://docs.example.org/x')</script></html>"),
        )],
    );
    let out = map.document(json!({"complete": true}));
    let text = out.to_string();
    assert!(!text.contains("SIGNATURE"), "{text}");
    let declared: Vec<&str> = out["declared_hosts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|host| host["host"].as_str().unwrap())
        .collect();
    for host in [
        "supabase.co",
        "ws-us3.pusher.com",
        "api.shop.test",
        "js.stripe.com",
        "a.nel.cloudflare.com",
        "o1.ingest.sentry.io",
    ] {
        assert!(
            declared.contains(&host),
            "{host} not declared: {declared:?}"
        );
    }
    // A third-party URL in a page that no signal knows is not listed.
    assert!(!declared.contains(&"docs.example.org"), "{declared:?}");
    let supabase_host = out["declared_hosts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|host| host["host"] == "supabase.co")
        .unwrap();
    assert_eq!(supabase_host["wildcard"], true);
    assert_eq!(supabase_host["contacted"], false);
    assert_eq!(supabase_host["sources"], json!(["csp:connect-src"]));
    let find = |id: &str| {
        out["technologies"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == id)
            .cloned()
            .unwrap_or_else(|| panic!("no {id}: {text}"))
    };
    for id in ["supabase", "pusher", "stripe", "sentry"] {
        let technology = find(id);
        assert_eq!(technology["basis"], "declared", "{technology}");
        assert!(technology["confidence"].as_u64().unwrap() <= u64::from(DECLARED_CONFIDENCE));
        assert_eq!(technology["signals"][0]["hosts"][0]["declared"], true);
    }
    // CORS names alone point at the clients that send them.
    assert_eq!(find("apollo")["basis"], "declared");
    assert_eq!(
        find("apollo")["signals"][0]["hosts"][0]["first"]["header"],
        "Access-Control-Allow-Headers"
    );
    let host = &out["hosts"][0];
    assert_eq!(
        host["cors"]["exposed"],
        json!(["content-range", "x-total-count"])
    );
    assert_eq!(
        host["routes"][0]["matched_paths"],
        json!(["/products/[slug]"])
    );
    // Cloudflare is declared by its NEL endpoint; nginx by its ETag shape.
    assert_eq!(find("cloudflare")["basis"], "declared");
    assert_eq!(find("nginx")["basis"], "direct");
    assert_eq!(find("vercel")["basis"], "direct");
    assert_eq!(find("vercel")["confidence"], 60);
}

#[test]
fn csp_sources_parse_to_hosts() {
    let hosts = csp_hosts(
        "default-src 'self' data: blob:; img-src * https://cdn.a.test:443/x *.b.test; report-uri https://r.c.test/csp",
    );
    assert_eq!(
        hosts,
        vec![
            ("img-src".to_owned(), "cdn.a.test".to_owned(), false),
            ("img-src".to_owned(), "b.test".to_owned(), true),
            ("report-uri".to_owned(), "r.c.test".to_owned(), false),
        ]
    );
    assert_eq!(header_names("X-A, *, bad name, x-b"), ["x-a", "x-b"]);
    assert_eq!(
        link_hosts("<https://fonts.gstatic.test>; rel=\"preconnect\"; crossorigin"),
        [("preconnect".to_owned(), "fonts.gstatic.test".to_owned())]
    );
}

#[test]
fn script_artifacts_are_read_for_bundle_signals() {
    let mut map = Map::default();
    let row = json!({"id": "1", "type": "doc", "main_frame": true});
    map.add_row(
        &row,
        &[entry(
            "https://app.example.com/",
            json!([]),
            json!([]),
            None,
            None,
        )],
    );
    let artifact = json!({"artifact_id": "19", "sha256": "ab".repeat(32), "url": "https://app.example.com/_next/static/main.js"});
    map.add_script(
        &artifact,
        r#"window.next={version:"15.1.2",appDir:!0};const sb="https://abcdefghijklmnopqrst.supabase.co";const dsn="https://0123456789abcdef0123456789abcdef@o4505.ingest.us.sentry.io/4505";"#,
    );
    let out = map.document(json!({"complete": true}));
    let find = |id: &str| {
        out["technologies"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == id)
            .cloned()
            .unwrap()
    };
    let next = find("nextjs");
    assert_eq!(next["details"]["version"][0]["value"], "15.1.2");
    assert_eq!(
        next["signals"][0]["hosts"][0]["first"],
        json!({"artifact_id": "19", "sha256": "ab".repeat(32)})
    );
    assert_eq!(
        find("supabase")["details"]["project"][0]["value"],
        "abcdefghijklmnopqrst"
    );
    assert_eq!(find("sentry")["basis"], "direct");
    assert_eq!(out["coverage"]["scripts_read"], 1);
    assert!(
        !out.to_string().contains("0123456789abcdef0123456789abcdef"),
        "the DSN key is not returned"
    );
}

/// Review findings on PR #566: each input once produced a wrong answer.
#[test]
fn shared_names_ranges_and_unlinked_rows_read_as_what_they_are() {
    let names = |out: &Value| -> Vec<String> {
        out["technologies"]
            .as_array()
            .unwrap()
            .iter()
            .map(|technology| technology["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let mut map = Map::default();
    let document = json!({"id": "1", "type": "doc", "main_frame": true});
    // A GCE VM answering for itself, and an address Google serves from.
    map.add_row(
        &document,
        &[entry(
            "https://vm.example.com/",
            json!([]),
            json!([]),
            Some("35.192.0.1"),
            None,
        )],
    );
    map.add_row(
        &json!({"id": "2", "type": "other"}),
        &[entry(
            "https://www.google.com/x",
            json!([]),
            json!([]),
            Some("142.250.80.46"),
            None,
        )],
    );
    // Clerk.io (e-commerce search) is not Clerk (auth).
    map.add_row(
        &json!({"id": "3", "type": "other"}),
        &[entry(
            "https://api.clerk.io/v2/search",
            json!([]),
            json!([]),
            None,
            None,
        )],
    );
    // A memory-cache reuse has no request start, so no request ID; its
    // path holds a percent-encoded email; its request body was not kept.
    let mut unlinked = entry(
        "https://vm.example.com/api/users/john.doe%40example.com",
        json!([]),
        json!([]),
        None,
        None,
    );
    unlinked["_reb"] = json!({"row_id": "4", "hop": 0, "hops": 0, "outcome": "unlinked"});
    unlinked["request"]["method"] = json!("POST");
    unlinked["request"]["postData"] =
        json!({"mimeType": "", "text": "", "_reb_state": "metadata_only"});
    map.add_row(&json!({"id": "4", "type": "fetch"}), &[unlinked]);
    let out = map.document(json!({"complete": true}));
    let ids = names(&out);
    assert!(ids.contains(&"google_cloud".to_owned()), "{ids:?}");
    assert!(ids.contains(&"google_frontend".to_owned()), "{ids:?}");
    let frontend = out["technologies"]
        .as_array()
        .unwrap()
        .iter()
        .find(|technology| technology["id"] == "google_frontend")
        .unwrap();
    let hosts: Vec<&str> = frontend["signals"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|signal| signal["hosts"].as_array().unwrap())
        .map(|host| host["host"].as_str().unwrap())
        .collect();
    assert_eq!(
        hosts,
        ["www.google.com"],
        "a Cloud customer is not Google's front end"
    );
    let clerk = out["technologies"]
        .as_array()
        .unwrap()
        .iter()
        .find(|technology| technology["id"] == "clerk");
    assert!(clerk.is_none(), "{clerk:?}");
    assert_eq!(out["coverage"]["request_bodies_read"], 0);
    let host = out["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|host| host["host"] == "vm.example.com")
        .unwrap();
    let route = host["routes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|route| route["method"] == "POST")
        .unwrap();
    assert_eq!(route["template"], "/api/users/{email}");
    assert_eq!(route["first"]["row_id"], "4");
    assert!(route["first"].get("request_id").is_none(), "{route}");
}

/// An archive names `HTTP/1.1` where the capture names no protocol; a host lists
/// only what its responses named.
#[test]
fn a_host_lists_only_the_protocols_that_were_captured() {
    let mut map = Map::default();
    let row = json!({"id": "1", "type": "fetch"});
    let mut plain = entry("http://app.example.com/", json!([]), json!([]), None, None);
    plain["response"]["httpVersion"] = json!("HTTP/1.1");
    plain["_reb"]["protocol"] = Value::Null;
    let named = entry("https://app.example.com/", json!([]), json!([]), None, None);
    map.add_row(&row, &[plain, named]);
    let out = map.document(json!({"complete": true}));
    assert_eq!(out["hosts"][0]["protocols"], json!({"h2": 1}));
}

/// A live capture of a large public site set `jwt-session`, which an
/// `<app>-session` rule read as Laravel. Only framework defaults count.
#[test]
fn a_generic_session_cookie_names_no_framework() {
    let mut map = Map::default();
    let document = json!({"id": "1", "type": "doc", "main_frame": true});
    map.add_row(
        &document,
        &[entry(
            "https://www.example.com/",
            json!([{"name": "Cookie", "value": "jwt-session=A; user_session=B"}]),
            json!([{"name": "Set-Cookie", "value": "jwt-session=C; Path=/"}]),
            None,
            None,
        )],
    );
    let out = map.document(json!({"complete": true}));
    let names: Vec<&str> = out["technologies"]
        .as_array()
        .unwrap()
        .iter()
        .map(|technology| technology["name"].as_str().unwrap())
        .collect();
    assert!(names.is_empty(), "{names:?}");
}

#[test]
fn browser_pages_are_not_hosts() {
    let mut map = Map::default();
    let newtab = json!({"id": "1", "type": "doc", "main_frame": true, "host": "newtab"});
    map.add_row(
        &newtab,
        &[entry("newtab/", json!([]), json!([]), None, None)],
    );
    let internal =
        json!({"id": "2", "type": "other", "browser_internal": true, "host": "resources"});
    map.add_row(
        &internal,
        &[entry(
            "chrome://resources/x.js",
            json!([]),
            json!([]),
            None,
            None,
        )],
    );
    let site = json!({"id": "3", "type": "doc", "main_frame": true});
    map.add_row(
        &site,
        &[entry(
            "http://127.0.0.1:8080/",
            json!([]),
            json!([]),
            None,
            None,
        )],
    );
    let out = map.document(json!({"complete": true}));
    let hosts: Vec<&str> = out["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|host| host["host"].as_str().unwrap())
        .collect();
    assert_eq!(hosts, ["127.0.0.1:8080"]);
    assert_eq!(out["coverage"]["internal_entries"], 2);
    assert!(
        network_host("localhost:3000")
            && network_host("api.example.test")
            && network_host("[::1]:8443")
    );
    assert!(!network_host("newtab") && !network_host("theme"));
}

#[test]
fn a_long_capture_is_refused_not_returned() {
    let mut map = Map::default();
    let row = json!({"id": "1", "type": "doc", "main_frame": true});
    let long = format!("{}-1", "a".repeat(60));
    map.add_row(
        &row,
        &[entry(
            "https://x.test/",
            json!([]),
            json!([{"name": "server", "value": format!("deno/{long}")}]),
            None,
            None,
        )],
    );
    let out = map.document(json!({"complete": true}));
    assert!(!out.to_string().contains(&long));
    assert_eq!(out["coverage"]["captures_refused"], 1);
}

/// What a service worker gave looks like a server's answer and is none. What
/// the server said to a request that asked both is.
#[test]
fn what_a_service_worker_answered_is_not_read_as_the_servers() {
    let mut map = Map::default();
    let worker = json!([{"name": "Server", "value": "Vercel"}]);
    let answered = || {
        let url = "https://app.example.com/api/me";
        entry(url, json!([]), worker.clone(), None, Some("{}"))
    };
    let mut row = json!({"id": "1", "type": "fetch", "mime_type": "application/json",
        "from_service_worker": true, "members": []});
    map.add_row(&row, &[answered()]);
    // The worker won this race, as the member with its answer says.
    (row["id"], row["race_network"]) = (json!("2"), json!(true));
    row["members"] = json!([{"session_id": "1", "request_id": ((3u64 << 51) + 1).to_string()}]);
    let mut raced = answered();
    raced["_reb"]["network_answer"] = json!({"status": 500, "mime_type": "text/html",
        "protocol": "h2", "remote_address": null, "headers": [{"name": "Server", "value": "nginx"}]});
    map.add_row(&row, &[raced]);
    let out = map.document(json!({"complete": true}));
    let found: Vec<_> = out["technologies"].as_array().unwrap().iter().collect();
    assert_eq!(found.len(), 1, "{out:#}");
    assert_eq!(found[0]["id"], "nginx");
    assert_eq!(out["coverage"]["service_worker_entries"], 2);
    assert_eq!(out["coverage"]["entries_with_response_headers"], 1);
    assert_eq!(out["coverage"]["response_bodies_read"], 0);
    let host = &out["hosts"][0];
    assert_eq!(host["statuses"]["5xx"], 1, "{host:#}");
    assert!(host["statuses"].get("2xx").is_none(), "{host:#}");

    // The server won this one, so the entry's response is its own.
    let mut map = Map::default();
    row["members"] = json!([]);
    map.add_row(&row, &[answered()]);
    let out = map.document(json!({"complete": true}));
    assert_eq!(out["technologies"][0]["id"], "vercel", "{out:#}");
    assert_eq!(out["coverage"]["service_worker_entries"], 0);
}

#[test]
fn requests_the_page_refused_and_preflights_are_counted_by_name() {
    let mut map = Map::default();
    let url = "https://api.example.com/v1/items";
    let refused = json!({"id": "1", "type": "fetch", "blocked_reason": "csp"});
    let mut unsent = entry(url, json!([]), json!([]), None, None);
    unsent["response"]["status"] = json!(0);
    map.add_row(&refused, &[unsent]);
    let preflight = json!({"id": "2", "type": "fetch", "initiator": "preflight"});
    map.add_row(&preflight, &[entry(url, json!([]), json!([]), None, None)]);
    let out = map.document(json!({"complete": true}));
    assert_eq!(out["coverage"]["entries"], 2);
    assert_eq!(out["coverage"]["page_refused_entries"], 1);
    assert_eq!(out["coverage"]["preflight_entries"], 1);
}

#[test]
fn what_shields_added_is_left_out_of_the_map() {
    let mut map = Map::default();
    let blocked = json!({"id": "1", "type": "js", "shields": "blocked"});
    let mut refused = entry(
        "https://ads.example.net/a.js",
        json!([]),
        json!([]),
        None,
        None,
    );
    refused["response"]["status"] = json!(0);
    map.add_row(&blocked, &[refused]);
    // A stand-in that looks like a product's answer names no technology.
    let replaced =
        json!({"id": "2", "type": "js", "mime_type": "text/javascript", "shields": "replaced"});
    map.add_row(
        &replaced,
        &[entry(
            "https://app.example.com/analytics.js",
            json!([]),
            json!([{"name": "Server", "value": "Vercel"}]),
            Some("76.76.21.21"),
            Some("self.__next_f.push([1])"),
        )],
    );
    let out = map.document(json!({"complete": true}));
    assert_eq!(out["technologies"], json!([]), "{out:#}");
    assert_eq!(out["coverage"]["entries"], 2);
    assert_eq!(out["coverage"]["shields_blocked_entries"], 1);
    assert_eq!(out["coverage"]["shields_replaced_entries"], 1);
    assert_eq!(out["coverage"]["entries_with_response_headers"], 0);
    assert_eq!(out["coverage"]["response_bodies_read"], 0);

    let artifact = |origin: &str, sha256: &str| json!({"kind": "javascript", "capture_origin": origin, "sha256": sha256});
    let texts = shields_texts(&[
        artifact("shields_injected", "aa"),
        artifact("compiled_script", "bb"),
    ]);
    let left_out = |origin, sha256| from_shields(&artifact(origin, sha256), &texts);
    assert!(left_out("shields_injected", "aa"));
    assert!(left_out("stack_script", "aa"));
    assert!(left_out("runtime_allocating_script", "aa"));
    // The page's own compile or response of the same text stays.
    assert!(!left_out("compiled_script", "aa"));
    assert!(!left_out("network_response", "aa"));
    assert!(!left_out("stack_script", "bb"));
}

/// A map is put together from maps of its parts, so what the parts say has to
/// be what one walk over all of them says, wherever they are cut.
#[test]
fn a_map_of_parts_is_the_map_of_one_walk() {
    let row = |id: usize| -> (Value, Vec<Value>) {
        let of = |names: &[&str]| names[id % names.len()].to_owned();
        let host = of(&[
            "app.example.com",
            "api.example.com",
            "abcdefghijklmnopqrst.supabase.co",
        ]);
        let path = of(&[
            "/",
            "/api/users/42",
            "/_next/static/a.js",
            "/rest/v1/todos?id=1",
            "/x",
        ]);
        let mime = of(&["text/html", "application/json", "application/javascript"]);
        let response = [
            json!([{"name": "Server", "value": "Vercel"}, {"name": "X-Vercel-Id", "value": format!("iad{}::a", id % 3)},
                {"name": "Content-Security-Policy", "value": format!("connect-src https://h{}.example.net *.wild.example.org", id % 5)},
                {"name": "Set-Cookie", "value": "__session=SECRET"}]),
            json!([{"name": "CF-Ray", "value": "8e1b2c3d4e5f6a7b-SJC"},
                {"name": "Access-Control-Expose-Headers", "value": format!("x-one, x-{}", id % 4)},
                {"name": "Access-Control-Allow-Headers", "value": "authorization, x-client-info"}]),
            json!([]),
        ][id % 3].clone();
        let bodies = [
            Some(
                "<html><script>self.__next_f.push([1])</script><a href='https://cdn.example.net/'></html>",
            ),
            None,
            Some("{\"next\":\"https://api.example.org/page\"}"),
        ];
        let mut first = entry(
            &format!("https://{host}{path}"),
            json!([{"name": "X-Client-Info", "value": "supabase-js-web/2.45.4"},
                {"name": "Access-Control-Request-Headers", "value": format!("x-asked-{}", id % 2)}]),
            response,
            [Some("76.76.21.21"), None, Some("104.18.38.10")][id % 3],
            bodies[(id / 2) % 3],
        );
        first["_reb"]["request_id"] = json!(id.to_string());
        first["response"]["status"] = json!([200, 302, 404, 0][id % 4]);
        let mut entries = vec![first.clone()];
        if id % 4 == 1 {
            first["_reb"]["hop"] = json!(1);
            entries.push(first);
        }
        if id % 7 == 3 {
            entries[0]["_reb"]["outcome"] = json!("unlinked");
            entries[0]["request"]["url"] = json!("chrome://newtab/");
        }
        let mut row = json!({"id": id.to_string(), "type": of(&["doc", "xhr", "js"]),
            "main_frame": id == 5, "mime_type": mime});
        row["shields"] = [
            Value::Null,
            json!("replaced"),
            json!("blocked"),
            Value::Null,
        ][id % 4]
            .clone();
        (row, entries)
    };
    let scripts = |map: &mut Map| {
        for id in 0..3 {
            let artifact = json!({"artifact_id": id.to_string(), "sha256": format!("{id}"), "url": "https://app.example.com/a.js"});
            map.add_script(
                &artifact,
                "window.next={version:\"14.2.3\"};\"https://late.example.io/\"",
            );
        }
        map.script_unreadable();
        map.script_from_shields();
    };
    const ROWS: usize = 24;
    let part = |rows: std::ops::Range<usize>| {
        let mut map = Map::default();
        for (row, entries) in rows.map(row) {
            map.add_row(&row, &entries);
        }
        map
    };
    let mut whole = part(0..ROWS);
    scripts(&mut whole);
    let whole = whole.document(json!({}));
    assert!(whole["technologies"].as_array().unwrap().len() > 5);
    assert!(whole["coverage"]["declarations"].as_u64().unwrap() > 5);
    let mut late = Map::default();
    scripts(&mut late);
    for size in [1, 2, 3, 5, 7, ROWS] {
        let mut map = Map::default();
        for start in (0..ROWS).step_by(size) {
            map.append(&part(start..(start + size).min(ROWS)));
        }
        map.append(&late);
        assert_eq!(map.document(json!({})), whole, "parts of {size} rows");
    }
}
