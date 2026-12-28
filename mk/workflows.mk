bootstrap-brave:
	./scripts/bootstrap-brave.sh

bootstrap-dev-tools:
	./scripts/bootstrap-dev-tools.sh

brave-doctor:
	./scripts/brave-toolchain.sh doctor

# The names of Chromium's enum values must also be those of the tree the probes
# are compiled against.
brave-probe-check:
	python3 tools/update-chromium-names.py --check --source "$(or $(REB_BRAVE_DIRECTORY),browser/worktree/src/brave)/.."
	./scripts/brave-toolchain.sh probe-check

brave-foundation-check:
	./scripts/brave-toolchain.sh foundation-check

browser-sync:
	./scripts/sync-browser-integration.sh

workspace-check:
	./scripts/check-workspace.sh

demo: $(DEMO_BINARY)

producer: $(PRODUCER_BINARY)

broker: $(BROKER_BINARY)

artifact-producer: $(ARTIFACT_PRODUCER_BINARY)

artifact-receiver: $(ARTIFACT_RECEIVER_BINARY)

# The recorder of a complete or light recording and the program that checks its
# files (services/recorder/README.md). A session starts them only with
# REB_COMPLETE_RECORDING=1 or REB_LIGHT_RECORDING=1.
recorder: $(RECORDER_BINARY)

recording-verify: $(RECORDING_VERIFY_BINARY)


decoder: $(DECODER_BINARY)

native-console-build: $(NATIVE_CONSOLE_BINARY)

native-console: native-console-build
	./scripts/run-native-console.sh

native-console-check: native-console-build origin-trace-backend
	python3 tools/check-native-console.py --binary $(NATIVE_CONSOLE_BINARY) --backend $(ORIGIN_TRACE_BACKEND)

# The demo stores that e2e checks and the UI checks open.
.PHONY: demo-evidence
demo-evidence: origin-trace-backend producer broker artifact-producer artifact-receiver
	@mkdir -p $(BUILD_DIR)/sessions
	$(PRODUCER_BINARY) | $(BROKER_BINARY) \
		--store $(BUILD_DIR)/sessions/demo.jsonl \
		--trace-store $(BUILD_DIR)/sessions/origin-trace.jsonl \
		--signal-store $(BUILD_DIR)/sessions/request-signals.jsonl
	$(RM) -r "$(BUILD_DIR)/sessions/artifacts"
	$(ARTIFACT_PRODUCER_BINARY) | $(ARTIFACT_RECEIVER_BINARY) --store $(BUILD_DIR)/sessions/artifacts
	$(VM_ANALYZER) --artifacts $(BUILD_DIR)/sessions/artifacts --events $(BUILD_DIR)/sessions/demo.jsonl

e2e: native-request-identity-check origin-trace-backend native-vm-fixture producer broker artifact-producer artifact-receiver recorder recording-verify decoder native-console-check demo-evidence $(RECORDING_THROUGHPUT)
	$(RECORDING_THROUGHPUT)
	python3 tools/check-native-request-identity.py --broker $(BROKER_BINARY) --backend $(ORIGIN_TRACE_BACKEND)
	python3 tools/check-native-js-invocation.py --broker $(BROKER_BINARY) --backend $(ORIGIN_TRACE_BACKEND)
	python3 tools/check-broker-refusals.py --broker $(BROKER_BINARY) --backend $(ORIGIN_TRACE_BACKEND)
	python3 tools/check-capture-completeness.py --broker $(BROKER_BINARY) --receiver $(ARTIFACT_RECEIVER_BINARY) --artifact-producer $(ARTIFACT_PRODUCER_BINARY) --backend $(ORIGIN_TRACE_BACKEND) --recording-throughput $(RECORDING_THROUGHPUT) --recording-verify $(RECORDING_VERIFY_BINARY)
	python3 tools/check-twin-runs-stored.py --broker $(BROKER_BINARY) --backend $(ORIGIN_TRACE_BACKEND)
	node tools/check-evidence-names.mjs --persistence $(ORIGIN_TRACE_BACKEND)
	node tools/check-source-search.mjs --backend $(ORIGIN_TRACE_BACKEND)
	python3 tools/check-runtime-snapshot-producer.py --producer $(ARTIFACT_PRODUCER_BINARY) --receiver $(ARTIFACT_RECEIVER_BINARY) --analyzer $(VM_ANALYZER)
	CXX="$(CXX)" python3 tools/check-runtime-snapshot-pipeline.py --receiver $(ARTIFACT_RECEIVER_BINARY) --broker $(BROKER_BINARY) --analyzer $(VM_ANALYZER) --backend $(ORIGIN_TRACE_BACKEND)
	test "$$(wc -l < $(BUILD_DIR)/sessions/demo.jsonl | tr -d ' ')" = "14"
	test "$$(wc -l < $(BUILD_DIR)/sessions/origin-trace.jsonl | tr -d ' ')" = "12"
	test "$$(wc -l < $(BUILD_DIR)/sessions/request-signals.jsonl | tr -d ' ')" = "2"
	test "$$(grep -c '\"relation\":\"parent_event\"' $(BUILD_DIR)/sessions/origin-trace.jsonl)" = "12"
	test "$$(grep -c '\"document_kind\":\"request-signal-profile\"' $(BUILD_DIR)/sessions/request-signals.jsonl)" = "2"
	test "$$(grep -c '\"category\":\"web_audio\",\"relation\":\"parent_chain\",\"confidence\":\"observed\",\"event_count\":\"1\",\"first_event\":{\"process_id\":10,\"sequence_number\":\"3\"},\"last_event\":{\"process_id\":10,\"sequence_number\":\"3\"}' $(BUILD_DIR)/sessions/request-signals.jsonl)" = "2"
	! $(BROKER_BINARY) --store $(BUILD_DIR)/sessions/demo.jsonl \
		--trace-store $(BUILD_DIR)/sessions/../sessions/demo.jsonl </dev/null
	test "$$(grep -c '\"payload\":\"$(DEMO_NETWORK_PAYLOAD_HEX)\"' $(BUILD_DIR)/sessions/demo.jsonl)" = "2"
	test "$$(grep -c '\"category\":\"web_audio\",\"type\":\"api_call\".*\"payload\":\"$(DEMO_WEB_AUDIO_PAYLOAD_HEX)\"' $(BUILD_DIR)/sessions/demo.jsonl)" = "1"
	test "$$(grep -c '\"category\":\"vm\"' $(BUILD_DIR)/sessions/demo.jsonl)" = "6"
	test "$$(wc -l < $(BUILD_DIR)/sessions/artifacts/manifest.jsonl | tr -d ' ')" = "3"
	test "$$(grep -c 'vm-sample.js' $(BUILD_DIR)/sessions/artifacts/manifest.jsonl)" = "1"
	test "$$(grep -c '\"execution_context_id\":\"2200\",\"capture_origin\":\"dynamic_javascript\".*vm-sample.js' $(BUILD_DIR)/sessions/artifacts/manifest.jsonl)" = "1"
	test "$$(python3 -c 'import json; print(json.load(open("$(BUILD_DIR)/sessions/artifacts/analysis/vm-analysis-v1.json"))["summary"]["likely_vm_count"])')" = "1"
	python3 tools/validate-evidence-store.py $(BUILD_DIR)/sessions/demo.jsonl \
		--broker $(BROKER_BINARY) --receiver $(ARTIFACT_RECEIVER_BINARY) --producer $(PRODUCER_BINARY)
	python3 tools/check-owned-vm-dispatch.py --binary $(NATIVE_VM_FIXTURE_BINARY) --broker $(BROKER_BINARY) --analyzer $(VM_ANALYZER)

ui: e2e decoder deob-worker-build
	$(ORIGIN_TRACE_BACKEND) \
		--demo-evidence \
		--store $(BUILD_DIR)/sessions/demo.jsonl \
		--trace-store $(BUILD_DIR)/sessions/origin-trace.jsonl \
		--signal-store $(BUILD_DIR)/sessions/request-signals.jsonl

origin-trace-backend:
	cargo build --locked --manifest-path apps/origin-trace-backend/Cargo.toml

app-build: decoder broker artifact-receiver recorder recording-verify native-console-build $(NATIVE_VM_FIXTURE_BINARY)
	./scripts/build-research-app.sh

# Rendered acceptance of the packaged app: a hosted XCTest drives its real
# WKWebView with native AppKit input against the packaged backend. Its native
# Wasm evidence is the store exported by native-wasm-golden-check, plus the
# owned two-level interpreter store behind observed claims and nested guests.
# macOS and full Xcode only; screenshots land in build/rendered-ui-qa/screenshots.
rendered-ui-check: app-build e2e native-wasm-golden-check vm-observed-evidence
	node tools/check-origin-trace-rendered-ui.mjs

# The layout of the same UI over the same evidence in an offscreen WebKit view:
# no app build, no Xcode, no window and no focus, so it runs beside other work.
# macOS only; it has no native input, so rendered-ui-check stays the acceptance.
webkit-layout-check: demo-evidence native-wasm-golden-check vm-observed-evidence
	node tools/check-webkit-layout.mjs --backend $(ORIGIN_TRACE_BACKEND)

# The exact store the observed-claims analyzer test builds and validates.
VM_OBSERVED_EVIDENCE := $(abspath $(BUILD_DIR)/vm-observed-evidence)
.PHONY: vm-observed-evidence
vm-observed-evidence:
	rm -rf "$(VM_OBSERVED_EVIDENCE)"
	REB_VM_OBSERVED_EVIDENCE_OUTPUT="$(VM_OBSERVED_EVIDENCE)" cargo test --locked \
		--manifest-path apps/origin-trace-backend/Cargo.toml --lib -- --exact \
		vm_opcode::observed::tests::nested_guest_links_inner_interpreter_to_outer_handler
	test -s "$(VM_OBSERVED_EVIDENCE)/manifest.jsonl"

# The replay program of the released browser, for a source checkout that is used
# with it. A release has it in the app.
.PHONY: replay-program
replay-program:
	./scripts/prepare-release-brave.sh --replay-program

app: app-build
	open "$(CURDIR)/$(BUILD_DIR)/Origin Trace.app"

app-demo: app-build e2e
	open "$(CURDIR)/$(BUILD_DIR)/Origin Trace.app" --args \
		--demo-evidence \
		--store "$(CURDIR)/$(BUILD_DIR)/sessions/demo.jsonl" \
		--trace-store "$(CURDIR)/$(BUILD_DIR)/sessions/origin-trace.jsonl" \
		--signal-store "$(CURDIR)/$(BUILD_DIR)/sessions/request-signals.jsonl" \
		--artifacts "$(CURDIR)/$(BUILD_DIR)/sessions/artifacts"

# The launcher runs the debug backend and VM analyzer from target/debug, while
# the app bundle carries release builds; build what the launcher runs.
# Origin Trace.app is a macOS bundle. Elsewhere the launcher opens the same
# workspace from the session's backend in a browser, and needs only the tools
# the app would have carried.
ifeq ($(UNAME_S),Darwin)
LIVE_APP_PREREQUISITES := app-build
else
LIVE_APP_PREREQUISITES := decoder native-console-build deob-worker-build
endif

live: $(LIVE_APP_PREREQUISITES) broker artifact-receiver recorder recording-verify origin-trace-backend
	./scripts/run-live-session.sh

deob-benchmark: deob-worker-build
	@command -v node >/dev/null 2>&1 || { echo "Node.js is not installed" >&2; exit 1; }
	python3 tools/run-deobfuscation-benchmark.py

# Opt-in: needs REB_BRAVE_BINARY set to a Brave built from this tree. Its session
# starts the same launcher as make live, so it needs the same builds.
.PHONY: compiled-script-capture-check
compiled-script-capture-check: $(LIVE_APP_PREREQUISITES) broker artifact-receiver origin-trace-backend
	python3 tools/check-compiled-script-capture.py --reb-api apps/origin-trace-backend/target/debug/reb-api

# Opt-in: needs REB_BRAVE_BINARY set to a Brave built from this tree. Runs the
# paired-release live acceptance; LIVE_ACCEPTANCE_SESSION picks one session
# of the table in tools/README.md instead of all. They start the same launcher
# as make live, so they need the same builds.
.PHONY: live-acceptance-check
live-acceptance-check: $(LIVE_APP_PREREQUISITES) broker artifact-receiver recorder recording-verify origin-trace-backend
	python3 tools/check-live-acceptance.py --reb-api apps/origin-trace-backend/target/debug/reb-api \
		--session $(or $(LIVE_ACCEPTANCE_SESSION),all)

.PHONY: native-request-identity-check
native-request-identity-check: broker
	python3 tools/check-native-request-identity.py --broker $(BROKER_BINARY)
