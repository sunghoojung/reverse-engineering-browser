//! The named capture options a start takes, their app defaults, the checks
//! that refuse an unsafe or incomplete combination, and the options a session
//! reports it ran with.

use crate::home_path::home_path;
use serde_json::{Value, json};
use std::path::PathBuf;

/// Full Wasm samples one renderer keeps per stream per second. A per-function
/// or per-site allowance past it cannot change what is kept.
const WASM_SAMPLE_WINDOW: u32 = 1024;
/// run-live-session.sh's open-ended duration, the longest limit it accepts.
const MAX_DURATION_SECONDS: u32 = 3_155_760_000;

/// Capture options named after the launcher's environment switches.
#[derive(Clone, Debug, Default)]
pub struct StartOptions {
    pub url: Option<String>,
    pub wasm_dispatch: bool,
    pub wasm_call_indirect: bool,
    /// At most this many retained samples of each function, on each stream.
    pub wasm_samples_per_function: Option<u32>,
    /// At most this many retained call_indirect samples of each call site.
    pub wasm_samples_per_indirect_site: Option<u32>,
    /// Function indexes to admit. Empty admits every function not denied.
    pub wasm_function_allow: Vec<u32>,
    /// Function indexes to exclude. A denied index is excluded even if allowed.
    pub wasm_function_deny: Vec<u32>,
    /// Lowercase SHA-256 digests. Empty admits every module.
    pub wasm_module_allowlist: Vec<String>,
    /// Keep every Wasm record the filters admit: no per-window pacing, no
    /// browser ceiling and no per-function or per-site allowance.
    pub wasm_every_record: bool,
    /// Complete recording (protocol/http-api.md, SAFETY.md): the visibly enabled
    /// mode that keeps request content, Wasm dispatch, every Wasm record and
    /// request stacks, and lets the page wait for room instead of losing a
    /// record. It slows the page, a script can notice that, and a busy page can
    /// fill the disk. Off unless named, never inherited and never for passive
    /// observation; it needs a browser that has the recorder.
    pub complete_recording: bool,
    /// Light recording: the same recorder, but V8 stores only what comes in
    /// from outside the pages' code and none of the steps, so it keeps its
    /// optimizing compilers. Keeps request content and takes no Wasm samples.
    /// Off unless named, never inherited, never for passive observation and
    /// never together with complete_recording.
    pub light_recording: bool,
    /// Set when a budget field was present but not the documented shape.
    pub wasm_budget_malformed: bool,
    pub guest_adapter: Option<PathBuf>,
    pub js_dispatch_sites: Option<PathBuf>,
    pub quiet: bool,
    pub category_mask: Option<u32>,
    pub duration_seconds: Option<u32>,
    pub localhost_only: bool,
    pub canvas_images: bool,
    /// Retain request paths, queries and bodies, request and response headers
    /// including Cookie, Set-Cookie and Authorization, each request's cookies,
    /// and every response body, media and fonts included, whole. Sensitive.
    pub request_content: bool,
    /// Record the JavaScript and Wasm stack that started each renderer request.
    pub request_stacks: bool,
    /// Set when request_stacks took its default: a Brave that predates the
    /// flag then starts without stacks and says so, as in the app.
    pub request_stacks_if_supported: bool,
    /// Also record the stack that registered each Promise reaction a request
    /// is later made in (protocol/native-network-v3.md, Promise registrations).
    /// Off unless named, as in the app's start panel; needs request_stacks.
    pub promise_stacks: bool,
    /// Permit document-start Console scripts in this capture browser. Arming
    /// one stays a separate confirmed Console action.
    pub document_start: bool,
    /// The pausing debugger experiment (protocol/native-debugger-pause-v1.md).
    /// Off unless named; it arms nothing, since a pause still needs a
    /// confirmed select_document through native_debugger_action.
    pub native_debugger: bool,
    /// Record browser-internal pages (chrome:, devtools: and WebUI), which are
    /// otherwise excluded and counted.
    pub browser_internal: bool,
    /// Record extension worker traffic, otherwise excluded and counted.
    pub extension_traffic: bool,
    /// A new, empty browser profile for this session only, in place of the
    /// agent sessions' research profile (`stores::browser_profiles`).
    pub fresh_profile: bool,
    /// Shields' filter lists, off unless named: the name of a folder prepared
    /// under `shields_lists_root`. A name, never a path, because the lists
    /// decide what Brave blocks and which of its scripts it runs in pages.
    pub shields_lists: Option<String>,
    /// A site file the agent wrote, armed from a private copy.
    pub js_invocation_sites: Option<PathBuf>,
    /// The agent's own saved site set, never the researcher's.
    pub js_invocation_saved_sites: bool,
    /// Hash settled values of armed calls. Sensitive; needs sites.
    pub js_invocation_digests: bool,
    pub confirm_sensitive_capture: bool,
    pub publish_canonical_endpoint: bool,
    pub brave_binary: Option<PathBuf>,
    pub timeout_seconds: Option<u64>,
    /// CLI only: where session directories are created.
    pub sessions_root: Option<PathBuf>,
}

/// The capture switches as a start names them: None leaves one to its default.
#[derive(Clone, Copy, Debug, Default)]
pub struct Switches {
    pub wasm_dispatch: Option<bool>,
    pub wasm_call_indirect: Option<bool>,
    pub quiet: Option<bool>,
    pub canvas_images: Option<bool>,
    pub request_content: Option<bool>,
    pub request_stacks: Option<bool>,
    pub document_start: Option<bool>,
    pub js_invocation_digests: Option<bool>,
    pub wasm_every_record: Option<bool>,
}

impl StartOptions {
    /// Gives each switch the start left unset the packaged app's default
    /// (LiveSessionOptions.defaults and LiveSessionCoordinator.captureDefaults),
    /// so an agent's session records what a researcher's would. As in the
    /// launcher, a default whose categories category_mask lacks is off, while
    /// an explicit true still needs them and is refused. Content capture
    /// defaults on only for a start confirmed with confirm_sensitive_capture.
    /// Complete recording turns on what it implies (request content and request
    /// stacks; Wasm samples only when asked for) whatever the mask or the
    /// confirmation, so a start that lacks either is refused by `validate`
    /// instead of recording less; a switch named false stays false and is
    /// refused there as a contradiction. Its request stacks are strict, so a
    /// Brave without them refuses the start. Light recording turns request
    /// content on the same way and leaves Wasm dispatch off. Call it after category_mask, the
    /// invocation sites, the two recordings and the confirmation are set.
    pub fn resolve(&mut self, switches: Switches) {
        let mask = self.category_mask.unwrap_or(4095);
        let holds = |bits: u32| mask & bits == bits;
        let confirmed = self.confirm_sensitive_capture;
        let complete = self.complete_recording;
        let invocation = self.js_invocation_sites.is_some() || self.js_invocation_saved_sites;
        let light = self.light_recording;
        // A complete recording holds every branch, so it arms a probe only
        // when one is asked for: by its switch, by every record, or by a guest
        // adapter, which needs br_table's.
        let every = self.wasm_every_record || switches.wasm_every_record == Some(true);
        let sampled = if complete {
            every
        } else {
            !light && holds(1536)
        };
        self.wasm_dispatch = switches
            .wasm_dispatch
            .unwrap_or(sampled || (complete && self.guest_adapter.is_some()));
        self.wasm_call_indirect = switches.wasm_call_indirect.unwrap_or(sampled);
        self.wasm_every_record = switches.wasm_every_record.unwrap_or(
            self.wasm_every_record || (complete && (self.wasm_dispatch || self.wasm_call_indirect)),
        );
        self.quiet = switches.quiet.unwrap_or(true);
        self.request_stacks = switches.request_stacks.unwrap_or(complete || holds(1280));
        self.request_stacks_if_supported = switches.request_stacks.is_none() && !complete;
        self.document_start = switches.document_start.unwrap_or(true);
        self.canvas_images = switches.canvas_images.unwrap_or(confirmed && holds(1025));
        self.request_content = switches
            .request_content
            .unwrap_or(complete || light || (confirmed && holds(1280)));
        self.js_invocation_digests = switches
            .js_invocation_digests
            .unwrap_or(confirmed && invocation && self.request_content);
    }

    /// Reads options already checked against the `LiveSessionStart` schema.
    pub fn from_json(value: &Value) -> Self {
        let flag = |key: &str| value[key].as_bool().unwrap_or(false);
        let switch = |key: &str| value[key].as_bool();
        let path = |key: &str| value[key].as_str().map(home_path);
        let mut wasm_budget_malformed = false;
        let cap = |key: &str, malformed: &mut bool| match &value[key] {
            Value::Null => None,
            Value::Number(number) => match number.as_u64() {
                Some(number) if number <= u64::from(u32::MAX) => Some(number as u32),
                _ => {
                    *malformed = true;
                    None
                }
            },
            _ => {
                *malformed = true;
                None
            }
        };
        let indexes = |key: &str, malformed: &mut bool| match &value[key] {
            Value::Null => Vec::new(),
            Value::Array(items) => items
                .iter()
                .filter_map(|item| match item.as_u64() {
                    Some(number) if number < 16_777_216 => Some(number as u32),
                    _ => {
                        *malformed = true;
                        None
                    }
                })
                .collect(),
            _ => {
                *malformed = true;
                Vec::new()
            }
        };
        let digests = |key: &str, malformed: &mut bool| match &value[key] {
            Value::Null => Vec::new(),
            Value::Array(items) => items
                .iter()
                .map(|item| match item.as_str() {
                    Some(text)
                        if text.len() == 64
                            && text.bytes().all(|byte| byte.is_ascii_hexdigit()) =>
                    {
                        text.to_ascii_lowercase()
                    }
                    _ => {
                        *malformed = true;
                        String::new()
                    }
                })
                .collect(),
            _ => {
                *malformed = true;
                Vec::new()
            }
        };
        let mut options = Self {
            url: value["url"].as_str().map(str::to_owned),
            wasm_samples_per_function: cap("wasm_samples_per_function", &mut wasm_budget_malformed),
            wasm_samples_per_indirect_site: cap(
                "wasm_samples_per_indirect_site",
                &mut wasm_budget_malformed,
            ),
            wasm_function_allow: indexes("wasm_function_allow", &mut wasm_budget_malformed),
            wasm_function_deny: indexes("wasm_function_deny", &mut wasm_budget_malformed),
            wasm_module_allowlist: digests("wasm_module_allowlist", &mut wasm_budget_malformed),
            complete_recording: flag("complete_recording"),
            light_recording: flag("light_recording"),
            wasm_budget_malformed,
            guest_adapter: path("guest_adapter"),
            js_dispatch_sites: path("js_dispatch_sites"),
            category_mask: value["category_mask"].as_u64().map(|n| n as u32),
            // Saturated, so a value past u32 is refused instead of wrapping.
            duration_seconds: value["duration_seconds"]
                .as_u64()
                .map(|n| n.min(u64::from(u32::MAX)) as u32),
            localhost_only: flag("localhost_only"),
            browser_internal: flag("browser_internal"),
            extension_traffic: flag("extension_traffic"),
            fresh_profile: flag("fresh_profile"),
            shields_lists: value["shields_lists"].as_str().map(str::to_owned),
            promise_stacks: flag("promise_stacks"),
            native_debugger: flag("native_debugger"),
            js_invocation_sites: path("js_invocation_sites"),
            js_invocation_saved_sites: flag("js_invocation_saved_sites"),
            confirm_sensitive_capture: flag("confirm_sensitive_capture"),
            publish_canonical_endpoint: flag("publish_canonical_endpoint"),
            brave_binary: path("brave_binary"),
            timeout_seconds: value["timeout_seconds"].as_u64(),
            sessions_root: None,
            ..Self::default()
        };
        options.resolve(Switches {
            wasm_dispatch: switch("wasm_dispatch"),
            wasm_call_indirect: switch("wasm_call_indirect"),
            quiet: switch("quiet"),
            canvas_images: switch("canvas_images"),
            request_content: switch("request_content"),
            request_stacks: switch("request_stacks"),
            document_start: switch("document_start"),
            js_invocation_digests: switch("js_invocation_digests"),
            wasm_every_record: switch("wasm_every_record"),
        });
        options
    }

    /// Cross-field rules a JSON Schema cannot state clearly. The launcher
    /// checks the same rules again and remains the authority.
    pub fn validate(&self) -> Result<(), String> {
        if let Some(url) = &self.url {
            let parsed = url::Url::parse(url).map_err(|_| "url must be an HTTP or HTTPS URL")?;
            if !["http", "https"].contains(&parsed.scheme())
                || !parsed.username().is_empty()
                || parsed.password().is_some()
            {
                return Err("url must be HTTP or HTTPS without embedded credentials".into());
            }
        }
        for (name, path) in [
            ("guest_adapter", &self.guest_adapter),
            ("js_dispatch_sites", &self.js_dispatch_sites),
            ("js_invocation_sites", &self.js_invocation_sites),
            ("brave_binary", &self.brave_binary),
            ("sessions_root", &self.sessions_root),
        ] {
            if path.as_ref().is_some_and(|path| !path.is_absolute()) {
                return Err(format!("{name} must be an absolute path"));
            }
        }
        if let Some(name) = &self.shields_lists {
            let allowed = |byte: u8| byte.is_ascii_alphanumeric() || b"._-".contains(&byte);
            if name.len() > 64
                || !name.bytes().all(allowed)
                || !name.starts_with(|first: char| first.is_ascii_alphanumeric())
            {
                return Err("shields_lists is the name of a folder under ~/.config/origin-trace/shields-lists, not a path: 1 to 64 letters, digits, dots, underscores or hyphens, starting with a letter or digit".into());
            }
            if self.localhost_only {
                return Err(
                    "localhost_only takes no filter lists, so leave shields_lists unset".into(),
                );
            }
        }
        if self.guest_adapter.is_some() && !self.wasm_dispatch {
            return Err("guest_adapter requires wasm_dispatch".into());
        }
        if self.wasm_budget_malformed {
            return Err("Wasm sample budget options must be integers, function indexes below 16777216, and 64-character hex module digests".into());
        }
        if self.complete_recording {
            self.validate_complete_recording()?;
        }
        if self.light_recording {
            self.validate_light_recording()?;
        }
        if self.wasm_every_record
            && (self.wasm_samples_per_function.is_some()
                || self.wasm_samples_per_indirect_site.is_some())
        {
            return Err("wasm_every_record keeps every record, so it takes no wasm_samples_per_function or wasm_samples_per_indirect_site".into());
        }
        let wasm_budget = self.wasm_every_record
            || self.wasm_samples_per_function.is_some()
            || self.wasm_samples_per_indirect_site.is_some()
            || !self.wasm_function_allow.is_empty()
            || !self.wasm_function_deny.is_empty()
            || !self.wasm_module_allowlist.is_empty();
        if wasm_budget && !(self.wasm_dispatch || self.wasm_call_indirect) {
            return Err(
                "Wasm sample budget options require wasm_dispatch or wasm_call_indirect".into(),
            );
        }
        if self
            .wasm_samples_per_function
            .is_some_and(|limit| !(1..=WASM_SAMPLE_WINDOW).contains(&limit))
        {
            return Err("wasm_samples_per_function must be from 1 to 1024".into());
        }
        if self
            .wasm_samples_per_indirect_site
            .is_some_and(|limit| !(1..=WASM_SAMPLE_WINDOW).contains(&limit))
        {
            return Err("wasm_samples_per_indirect_site must be from 1 to 1024".into());
        }
        for (name, indexes) in [
            ("wasm_function_allow", &self.wasm_function_allow),
            ("wasm_function_deny", &self.wasm_function_deny),
        ] {
            if indexes.len() > 32 || indexes.iter().any(|index| *index >= 16_777_216) {
                return Err(format!(
                    "{name} accepts at most 32 function indexes, each below 16777216"
                ));
            }
            if indexes.len()
                != indexes
                    .iter()
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
            {
                return Err(format!("{name} indexes must be unique"));
            }
        }
        let digests = self
            .wasm_module_allowlist
            .iter()
            .map(|digest| digest.to_ascii_lowercase())
            .collect::<Vec<_>>();
        if digests.len() > 8
            || digests.iter().any(|digest| {
                digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
            || digests.len()
                != digests
                    .iter()
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
        {
            return Err(
                "wasm_module_allowlist accepts at most 8 unique 64-character hex digests".into(),
            );
        }
        if self.canvas_images && !self.confirm_sensitive_capture {
            return Err(
                "canvas_images stores page content and requires confirm_sensitive_capture".into(),
            );
        }
        if self.request_content && !self.confirm_sensitive_capture {
            return Err("request_content retains request paths, queries and bodies, headers including Cookie, Set-Cookie and Authorization, each request's cookies, and response bodies, and requires confirm_sensitive_capture".into());
        }
        if self.js_invocation_sites.is_some() && self.js_invocation_saved_sites {
            return Err("Name js_invocation_sites or js_invocation_saved_sites, not both".into());
        }
        let invocation = self.js_invocation_sites.is_some() || self.js_invocation_saved_sites;
        if self.js_invocation_digests && !invocation {
            return Err(
                "js_invocation_digests requires js_invocation_sites or js_invocation_saved_sites"
                    .into(),
            );
        }
        if self.js_invocation_digests && !self.confirm_sensitive_capture {
            return Err("js_invocation_digests hashes settled call values and requires confirm_sensitive_capture".into());
        }
        if self
            .category_mask
            .is_some_and(|mask| !(1..=4095).contains(&mask))
        {
            return Err("category_mask must be between 1 and 4095".into());
        }
        // The launcher refuses the same masks; naming the option here says
        // which one to change.
        let mask = self.category_mask.unwrap_or(4095);
        if self.request_content && mask & 1280 != 1280 {
            return Err("request_content needs Network and Artifact category bits (256 and 1024) in category_mask".into());
        }
        if self.request_stacks && mask & 1280 != 1280 {
            return Err("request_stacks needs Network and Artifact category bits (256 and 1024) in category_mask".into());
        }
        if self.promise_stacks && !self.request_stacks {
            return Err(
                "promise_stacks rides on request stacks and requires request_stacks".into(),
            );
        }
        if invocation && mask & 512 == 0 {
            return Err(
                "JavaScript invocation sites need the VM category bit (512) in category_mask"
                    .into(),
            );
        }
        if wasm_budget && mask & (512 | 1024) != (512 | 1024) {
            return Err("Wasm sample budget options need the VM and Artifact category bits (512 and 1024) in category_mask".into());
        }
        // A session runs until it is ended. A limit is optional, and the
        // launcher's longest (a century) is the upper bound.
        if self
            .duration_seconds
            .is_some_and(|seconds| !(60..=MAX_DURATION_SECONDS).contains(&seconds))
        {
            return Err(format!(
                "duration_seconds must be from 60 to {MAX_DURATION_SECONDS}; leave it unset so the session runs until it is ended"
            ));
        }
        if self
            .timeout_seconds
            .is_some_and(|seconds| !(10..=600).contains(&seconds))
        {
            return Err("timeout_seconds must be between 10 and 600".into());
        }
        Ok(())
    }

    /// What complete recording needs, stated before the generic checks so a
    /// refusal names that option. The session claims completeness only if every
    /// implied capture is on and nothing narrows it, so a start that names a
    /// contradiction, a filter, a narrower mask or no consent is refused here
    /// and is never started as a lesser recording.
    fn validate_complete_recording(&self) -> Result<(), String> {
        for (name, on) in [
            ("request_content", self.request_content),
            ("request_stacks", self.request_stacks),
        ] {
            if !on {
                return Err(format!(
                    "complete_recording keeps request content and request stacks, so it cannot start with {name} false. Leave {name} unset."
                ));
            }
        }
        if (self.wasm_dispatch || self.wasm_call_indirect) && !self.wasm_every_record {
            return Err("Wasm samples beside a complete recording keep every record, so it cannot start with wasm_every_record false. Leave wasm_every_record unset.".into());
        }
        if self.wasm_samples_per_function.is_some()
            || self.wasm_samples_per_indirect_site.is_some()
            || !self.wasm_function_allow.is_empty()
            || !self.wasm_function_deny.is_empty()
            || !self.wasm_module_allowlist.is_empty()
        {
            return Err("complete_recording keeps every Wasm record, so it takes no wasm_samples_per_function, wasm_samples_per_indirect_site, wasm_function_allow, wasm_function_deny or wasm_module_allowlist".into());
        }
        if self.category_mask.is_some_and(|mask| mask != 4095) {
            return Err("complete_recording records every category, so category_mask must be 4095 or left unset".into());
        }
        if !self.confirm_sensitive_capture {
            return Err("complete_recording keeps request paths, queries and bodies, headers including Cookie, Set-Cookie and Authorization, and every response body, and it slows the page, which a script can notice. It requires confirm_sensitive_capture and a target you own or are authorized to test; it is never for passive observation of public pages".into());
        }
        Ok(())
    }

    /// What light recording needs, refused the same way and for the same reason.
    fn validate_light_recording(&self) -> Result<(), String> {
        if self.complete_recording {
            return Err("complete_recording and light_recording name two different recordings of one session. Name one of them".into());
        }
        if !self.request_content {
            return Err("light_recording keeps request content, so it cannot start with request_content false. Leave request_content unset.".into());
        }
        if self.wasm_dispatch
            || self.wasm_call_indirect
            || self.wasm_every_record
            || self.wasm_samples_per_function.is_some()
            || self.wasm_samples_per_indirect_site.is_some()
            || !self.wasm_function_allow.is_empty()
            || !self.wasm_function_deny.is_empty()
            || !self.wasm_module_allowlist.is_empty()
        {
            return Err("light_recording takes no Wasm samples, which would slow the page it is to leave near its own speed, so leave wasm_dispatch, wasm_call_indirect and every Wasm sample option unset. A replay of the recording has every step".into());
        }
        if self.category_mask.is_some_and(|mask| mask != 4095) {
            return Err("light_recording records every category, so category_mask must be 4095 or left unset".into());
        }
        if !self.confirm_sensitive_capture {
            return Err("light_recording keeps every value the pages receive, request paths, queries and bodies, headers including Cookie, Set-Cookie and Authorization, and every response body. It requires confirm_sensitive_capture and a target you own or are authorized to test; it is never for passive observation of public pages".into());
        }
        Ok(())
    }

    /// The options the session actually ran with, defaults included. One that
    /// was not given and has no default is left out, so this is what a start
    /// takes (`LiveSessionStart`).
    pub fn effective(&self) -> Value {
        let mut value = json!({
            "wasm_dispatch": self.wasm_dispatch,
            "wasm_call_indirect": self.wasm_call_indirect,
            "wasm_samples_per_function": self.wasm_samples_per_function,
            "wasm_samples_per_indirect_site": self.wasm_samples_per_indirect_site,
            "wasm_function_allow": self.wasm_function_allow,
            "wasm_function_deny": self.wasm_function_deny,
            "wasm_module_allowlist": self.wasm_module_allowlist,
            "wasm_every_record": self.wasm_every_record,
            "complete_recording": self.complete_recording,
            "light_recording": self.light_recording,
            "quiet": self.quiet,
            "category_mask": self.category_mask.unwrap_or(4095),
            "localhost_only": self.localhost_only,
            "canvas_images": self.canvas_images,
            "request_content": self.request_content,
            "request_stacks": self.request_stacks,
            "promise_stacks": self.promise_stacks,
            "document_start": self.document_start,
            "native_debugger": self.native_debugger,
            "browser_internal": self.browser_internal,
            "extension_traffic": self.extension_traffic,
            "fresh_profile": self.fresh_profile,
            "shields_lists": self.shields_lists,
            "js_invocation_saved_sites": self.js_invocation_saved_sites,
            "js_invocation_digests": self.js_invocation_digests,
            "publish_canonical_endpoint": self.publish_canonical_endpoint,
            "timeout_seconds": self.timeout(),
        });
        let named = |option: &Value| !option.is_null() && *option != json!([]);
        let options = value.as_object_mut().expect("an object");
        options.retain(|_, option| named(option));
        for (key, path) in [
            ("guest_adapter", &self.guest_adapter),
            ("js_dispatch_sites", &self.js_dispatch_sites),
            ("js_invocation_sites", &self.js_invocation_sites),
            ("brave_binary", &self.brave_binary),
        ] {
            if let Some(path) = path {
                value[key] = json!(path.display().to_string());
            }
        }
        if let Some(url) = &self.url {
            value["url"] = json!(url);
        }
        // Unset, the session runs until it is ended.
        if let Some(seconds) = self.duration_seconds {
            value["duration_seconds"] = json!(seconds);
        }
        if self.confirm_sensitive_capture {
            value["confirm_sensitive_capture"] = json!(true);
        }
        value
    }

    pub(super) fn timeout(&self) -> u64 {
        self.timeout_seconds.unwrap_or(180)
    }
}
