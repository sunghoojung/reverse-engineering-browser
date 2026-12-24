native-build-test:
	./scripts/check-native-build.sh

WIRE_DECODER_EXECUTABLE ?= $(DECODER_BINARY)
wire-decoder-check: $(WIRE_DECODER_EXECUTABLE)
	node tools/check-wire-decoder.mjs $(WIRE_DECODER_EXECUTABLE) $(WIRE_DECODER_CHECK_FLAGS)

MAGIC_DECODER_EXECUTABLE ?= $(DECODER_BINARY)
magic-decoder-check: $(MAGIC_DECODER_EXECUTABLE) $(BUILD_DIR)/check-decoder-scale
	node tools/check-magic-decoder.mjs $(MAGIC_DECODER_EXECUTABLE) $(MAGIC_DECODER_CHECK_FLAGS) --scale=$(BUILD_DIR)/check-decoder-scale

native-tests: $(NATIVE_TEST_BINARIES)
	@set -e; for test_binary in $(NATIVE_TEST_BINARIES); do "$$test_binary"; done

# Run exactly one named ignored Rust test. --exact and the executed-count check
# make a renamed or filtered-out test fail instead of passing with 0 tests.
# $(1): cargo target selector, $(2): exact test path, $(3): environment.
define ignored-rust-test
	output=$$(env $(3) cargo test --locked --manifest-path apps/origin-trace-backend/Cargo.toml $(1) -- --ignored --exact $(2) 2>&1); \
		status=$$?; printf '%s\n' "$$output"; test $$status -eq 0 && \
		printf '%s\n' "$$output" | grep -q '^test result: ok\. 1 passed; 0 failed;' || \
		{ echo "Expected exactly one passing ignored test: $(2)" >&2; exit 1; }
endef

# Whole Rust suites. cargo test runs one test binary at a time, so the
# backend's unit, http and mcp_stdio suites ran one after another.
# REB_RUST_TEST_RUNNER=nextest (CI sets it; tools/ci-install-nextest.sh
# installs the pinned runner) runs the tests of every binary at once, each in
# its own process, and reports every failure instead of stopping at the first
# failing binary. nextest does not run doctests, so those stay on cargo test.
REB_RUST_TEST_RUNNER ?= cargo
ifeq ($(REB_RUST_TEST_RUNNER),nextest)
RUST_SUITE = cargo nextest run --locked --no-fail-fast --manifest-path
RUST_DOCTESTS = cargo test --locked --doc --manifest-path
else ifeq ($(REB_RUST_TEST_RUNNER),cargo)
RUST_SUITE = cargo test --locked --manifest-path
RUST_DOCTESTS =
else
$(error REB_RUST_TEST_RUNNER must be cargo or nextest, not $(REB_RUST_TEST_RUNNER))
endif

check: native-wasm-golden-check wasm-readable-values-check wasm-flow-check native-js-golden-check network-request-wire-check request-index-check request-stack-wire-check debugger-observation-wire-check network-scope-wire-check tab-link-wire-check websocket-wire-check dispatch-shape-check all native-artifact-capture-check native-request-identity-check wire-decoder-check magic-decoder-check native-vm-recorder-check owned-vm-helper-check native-probe-compile native-probe-admission-check native-recorder-check native-transport-loss-check native-network-capture-check native-tab-registry-check native-debugger-pause-compile native-console-session-check native-proxy-policy-check native-build-test native-tests workspace-check deob-benchmark vm-lab-check native-only-check compiled-script-validators-check agent-swarm-check overlay-unsafe-buffer-check vm-benchmark-check
	$(RUST_SUITE) apps/origin-trace-backend/Cargo.toml
	$(if $(RUST_DOCTESTS),$(RUST_DOCTESTS) apps/origin-trace-backend/Cargo.toml)
	$(RUST_SUITE) apps/deobfuscator-worker/Cargo.toml
	$(RUST_SUITE) apps/js-lexer/Cargo.toml
	$(call ignored-rust-test,--lib,owned_vm_debugger::tests::owned_vm_real_helper_control_and_independent_goldens,\
		REB_OWNED_VM_TEST_HELPER="$(abspath $(NATIVE_VM_FIXTURE_BINARY))")
	$(call ignored-rust-test,--test owned_vm_http,owned_vm_real_helper_http_cli_lifecycle,\
		REB_OWNED_VM_TEST_HELPER="$(abspath $(NATIVE_VM_FIXTURE_BINARY))")
	$(call ignored-rust-test,--test http,deobfuscator_worker::source_facts_real_worker_http_and_cli,\
		REB_SOURCE_FACTS_TEST_WORKER="$(abspath $(or $(CARGO_TARGET_DIR),apps/deobfuscator-worker/target))/debug/reb-deobfuscator-worker")
	$(call ignored-rust-test,--test http,js_invocation_sites::js_invocation_sites_real_worker_resolves_names_and_positions,\
		REB_SOURCE_FACTS_TEST_WORKER="$(abspath $(or $(CARGO_TARGET_DIR),apps/deobfuscator-worker/target))/debug/reb-deobfuscator-worker")
	$(call ignored-rust-test,--test mcp_stdio,content_boundary::parsed_scripts_are_returned_only_when_content_is_allowed,\
		REB_SOURCE_FACTS_TEST_WORKER="$(abspath $(or $(CARGO_TARGET_DIR),apps/deobfuscator-worker/target))/debug/reb-deobfuscator-worker")
	$(call ignored-rust-test,--test http,decoder::decoder_real_worker_holds_inputs_of_any_size_over_http_and_cli,\
		REB_DECODER_TEST_WORKER="$(abspath $(DECODER_BINARY))")
	$(call ignored-rust-test,--lib,session_completeness::tests::recording::real_reports_of_the_verifier_decide_the_verdict,\
		REB_RECORDING_VERIFY="$(abspath $(RECORDING_VERIFY_BINARY))")

# Owned dispatch-shape fixtures: each checked-in .wasm must be exactly what the
# pinned wat development dependency builds from its .wat source, and every
# fixture site must keep its expected structural classification. The grep makes
# a renamed or filtered-out module fail instead of passing with 0 tests.
.PHONY: dispatch-shape-check dispatch-shape-fixtures
dispatch-shape-check:
	output=$$(cargo test --locked --manifest-path apps/origin-trace-backend/Cargo.toml --lib vm::dispatch_shape_tests 2>&1); \
		status=$$?; printf '%s\n' "$$output"; test $$status -eq 0 && \
		printf '%s\n' "$$output" | grep -Eq '^test result: ok\. [1-9][0-9]* passed; 0 failed;' || \
		{ echo "Dispatch shape fixture tests did not run and pass" >&2; exit 1; }

# Value-level check of the readable Wasm lift: an ignored Rust test writes
# generated i32 modules with their lifted listings, and V8 runs each module
# while the script interprets its listing with the same logging, throwing
# imports. Static order checks cannot see a listing that reads a different
# value; this catches one in about 15 seconds.
WASM_READABLE_VALUES := $(abspath $(BUILD_DIR)/wasm-readable-values.jsonl)
.PHONY: wasm-readable-values-check
wasm-readable-values-check:
	@command -v node >/dev/null 2>&1 || { echo "Node.js is not installed" >&2; exit 1; }
	mkdir -p "$(dir $(WASM_READABLE_VALUES))"
	$(call ignored-rust-test,--lib,wasm_pseudocode::tests::write_value_corpus,REB_WASM_READABLE_VALUES_OUTPUT="$(WASM_READABLE_VALUES)")
	node tools/check-wasm-readable-values.mjs "$(WASM_READABLE_VALUES)"

# The Wasm flow model: stream writer, hand cases and a fixed-seed fuzz run, all
# decoded from the words alone. The V8 patch 0030 must write what the model
# writes. Long run: python3 tools/wasm-flow/check.py --cases 30000 --seed 1000.
.PHONY: wasm-flow-check
wasm-flow-check:
	python3 -I tools/wasm-flow/check.py

# Many MCP clients on one private backend, the scripted swarm playbook and the
# vmre kit, all on owned modules. The long load needs a release build and about
# nine minutes; docs/development/agent-swarm-playbook.md has the steps it plays.
SWARM_TARGET = $(or $(CARGO_TARGET_DIR),apps/origin-trace-backend/target)
# Scorer tests and corpus integrity. No browser, network or downloaded tool.
.PHONY: vm-benchmark-check
vm-benchmark-check:
	python3 tools/check-vm-benchmark-test.py

.PHONY: agent-swarm-check agent-swarm-stress
agent-swarm-check: origin-trace-backend
	python3 tools/check-agent-swarm-test.py
	python3 tools/check-vmre-machines-test.py
	python3 tools/check-vmre-wasm-test.py
	python3 tools/check-open-session-test.py
	python3 tools/check-vmre-test.py

agent-swarm-stress:
	cargo build --release --locked --manifest-path apps/origin-trace-backend/Cargo.toml
	python3 tools/agent-swarm.py --target $(SWARM_TARGET)/release --filler 1500 stress --clients 8 32 --seconds 240

# Rebuild the checked-in .wasm fixtures after editing a .wat source.
dispatch-shape-fixtures:
	$(call ignored-rust-test,--lib,vm::dispatch_shape_tests::write_dispatch_shape_fixtures,)

# Wasm identification fixtures (tools/fixtures/wasm-identification): the
# backend tests fail when a checked-in .wasm differs from its .wat source, and
# this target rebuilds them with the same pinned assembler.
.PHONY: wasm-identification-fixtures
wasm-identification-fixtures:
	$(call ignored-rust-test,--lib,wasm_identification::tests::write_identification_fixtures,)

# Rebuild the module diff builds after editing their .wat sources. make check
# fails while a checked-in build differs from its source.
.PHONY: wasm-diff-fixtures
wasm-diff-fixtures:
	$(call ignored-rust-test,--lib,wasm_diff::tests::write_wasm_diff_fixtures,)

# Rebuild the block graph's exception fixture after editing its .wat source.
# make check fails while the checked-in module differs from its source.
.PHONY: wasm-block-graph-fixtures
wasm-block-graph-fixtures:
	$(call ignored-rust-test,--lib,wasm_graph::tests::write_block_graph_fixtures,)

# The actual C++ native Wasm encoders feed the Rust workspace builder, the
# shipped viewer and the Python validator. The Rust tests also export the exact
# evidence stores they built; make rendered-ui-check renders those stores
# instead of a hand-mirrored copy.
NATIVE_GOLDEN_DIR := $(abspath $(BUILD_DIR)/native-golden)
.PHONY: native-wasm-golden-check
native-wasm-golden-check: $(NATIVE_WASM_GUEST_GOLDEN) $(NATIVE_WASM_DISPATCH_GOLDEN)
	rm -rf "$(NATIVE_GOLDEN_DIR)"
	mkdir -p "$(NATIVE_GOLDEN_DIR)"
	$(call ignored-rust-test,--lib,vm_opcode::native_wasm::tests::native_wasm_cpp_golden,\
		REB_NATIVE_WASM_GOLDEN="$(abspath $(NATIVE_WASM_DISPATCH_GOLDEN))" \
		REB_NATIVE_WASM_WORKSPACE_OUTPUT="$(NATIVE_GOLDEN_DIR)/native-wasm-workspace.json" \
		REB_NATIVE_WASM_EVIDENCE_OUTPUT="$(NATIVE_GOLDEN_DIR)/wasm-evidence")
	REB_NATIVE_WASM_WORKSPACE_INPUT="$(NATIVE_GOLDEN_DIR)/native-wasm-workspace.json" \
		REB_NATIVE_WASM_GOLDEN="$(abspath $(NATIVE_WASM_DISPATCH_GOLDEN))" \
		node tools/check-vm-opcode-workspace-ui.mjs
	$(call ignored-rust-test,--lib,vm_opcode::native_guest::tests::native_guest_cpp_golden,\
		REB_NATIVE_GUEST_GOLDEN="$(abspath $(NATIVE_WASM_GUEST_GOLDEN))" \
		REB_NATIVE_GUEST_WORKSPACE_OUTPUT="$(NATIVE_GOLDEN_DIR)/native-guest-workspace.json" \
		REB_NATIVE_GUEST_EVIDENCE_OUTPUT="$(NATIVE_GOLDEN_DIR)/guest-evidence")
	REB_NATIVE_GUEST_GOLDEN="$(abspath $(NATIVE_WASM_GUEST_GOLDEN))" \
		REB_NATIVE_GUEST_WORKSPACE_INPUT="$(NATIVE_GOLDEN_DIR)/native-guest-workspace.json" \
		node tools/check-native-guest-wire.mjs

# The actual C++ native JavaScript dispatch encoder feeds the Rust workspace
# builder, the shipped viewer and the Python validator, over the owned
# two-level fixture tools/fixtures/native-js-dispatch/two-level-vm.js.
.PHONY: native-js-golden-check
NATIVE_JS_GOLDEN_DIR := $(abspath $(BUILD_DIR)/native-js-golden)
native-js-golden-check: $(NATIVE_JS_DISPATCH_GOLDEN)
	rm -rf "$(NATIVE_JS_GOLDEN_DIR)"
	mkdir -p "$(NATIVE_JS_GOLDEN_DIR)"
	$(call ignored-rust-test,--lib,vm_opcode::native_js::tests::native_js_cpp_golden,\
		REB_NATIVE_JS_GOLDEN="$(abspath $(NATIVE_JS_DISPATCH_GOLDEN))" \
		REB_NATIVE_JS_WORKSPACE_OUTPUT="$(NATIVE_JS_GOLDEN_DIR)/native-js-workspace.json" \
		REB_NATIVE_JS_EVIDENCE_OUTPUT="$(NATIVE_JS_GOLDEN_DIR)/js-evidence")
	REB_NATIVE_JS_GOLDEN="$(abspath $(NATIVE_JS_DISPATCH_GOLDEN))" \
		REB_NATIVE_JS_WORKSPACE_INPUT="$(NATIVE_JS_GOLDEN_DIR)/native-js-workspace.json" \
		node tools/check-vm-opcode-workspace-ui.mjs

# The public QuickJS module is a pinned development dependency installed with
# npm ci --prefix tools/quickjs-native-fixture; it is not native capture.
QUICKJS_WASM := $(abspath tools/quickjs-native-fixture/node_modules/@jitl/quickjs-wasmfile-debug-sync/dist/emscripten-module.wasm)
.PHONY: quickjs-binding-check
quickjs-binding-check: $(NATIVE_WASM_GUEST_GOLDEN)
	@test -f "$(QUICKJS_WASM)" || { echo "Missing $(QUICKJS_WASM); run npm ci --prefix tools/quickjs-native-fixture --ignore-scripts" >&2; exit 1; }
	node tools/quickjs-native-fixture/verify.mjs
	node tools/quickjs-native-fixture/exercise-quickjs.mjs
	$(call ignored-rust-test,--lib,native_guest_binding::tests::pinned_public_module_and_corruption,\
		REB_QUICKJS_WASM="$(QUICKJS_WASM)")
	rm -f "$(abspath $(BUILD_DIR)/native-quickjs-workspace.json)"
	$(call ignored-rust-test,--lib,vm_opcode::native_guest::tests::native_guest_quickjs_cpp_golden,\
		REB_QUICKJS_WASM="$(QUICKJS_WASM)" \
		REB_NATIVE_GUEST_GOLDEN="$(abspath $(NATIVE_WASM_GUEST_GOLDEN))" \
		REB_NATIVE_GUEST_WORKSPACE_OUTPUT="$(abspath $(BUILD_DIR)/native-quickjs-workspace.json)")
	REB_NATIVE_GUEST_WORKSPACE_INPUT="$(abspath $(BUILD_DIR)/native-quickjs-workspace.json)" \
		REB_NATIVE_GUEST_GOLDEN="$(abspath $(NATIVE_WASM_GUEST_GOLDEN))" \
		node tools/check-native-guest-wire.mjs

# CDP removal contract: shipped UI startup in a DOM model, no removed controls,
# and launch scripts that reject retired CDP options. The DOM model uses the
# pinned development-only LinkeDOM lockfile.
UI_STARTUP_DEPS := tools/ui-startup-deps/node_modules/linkedom/package.json
$(UI_STARTUP_DEPS): tools/ui-startup-deps/package-lock.json
	npm ci --prefix tools/ui-startup-deps --ignore-scripts --no-audit --no-fund
	touch $@

native-only-check: $(UI_STARTUP_DEPS)
	node tools/check-native-only-ui.mjs
	node tools/check-workspace-keyboard.mjs
	node tools/check-stored-window-routes.mjs
	node tools/check-debugger-sidebar.mjs
	node tools/check-wasm-diff-ui.mjs
	node tools/check-traffic-payload-ui.mjs
	node tools/check-traffic-response-ui.mjs
	node tools/check-traffic-messages-ui.mjs
	node tools/check-wasm-readable-ui.mjs
	node tools/check-traffic-headers-ui.mjs
	node tools/check-traffic-cookies-ui.mjs
	node tools/check-wasm-function-names.mjs
	node tools/check-wasm-comments.mjs
	node tools/check-agent-panel.mjs
	node tools/check-session-panel.mjs
	node tools/check-source-search.mjs
	node tools/check-sources-controls.mjs
	node tools/check-invocation-sites-ui.mjs
	node tools/check-wasm-runner-ui.mjs
	node tools/check-wasm-identification-ui.mjs
	node tools/check-backend-map-ui.mjs
	node tools/check-flow-workspace-ui.mjs
	node tools/check-jwt-verdict-ui.mjs
	node tools/check-count-text.mjs
	node tools/check-value-flow-ui.mjs
	node tools/check-debugger-pause-ui.mjs
	node tools/check-native-only-startup.cjs
	node tools/check-native-only-launch.mjs
	node tools/check-shields-lists.mjs
	node tools/check-recorder-launch.mjs
	python3 tools/native-js-invocation-site.py --self-test

owned-vm-helper-check: $(NATIVE_VM_FIXTURE_BINARY) $(OWNED_VM_FIXTURE_TEST)
	$(OWNED_VM_FIXTURE_TEST)
	python3 tools/check-owned-vm-helper.py --binary $(NATIVE_VM_FIXTURE_BINARY)

native-vm-recorder-check: $(NATIVE_VM_FIXTURE_BINARY) $(BROKER_BINARY)
	python3 tools/check-native-vm-recorder.py --binary $(NATIVE_VM_FIXTURE_BINARY)
	python3 tools/check-owned-vm-dispatch.py --binary $(NATIVE_VM_FIXTURE_BINARY) --broker $(BROKER_BINARY)

native-probe-compile: $(NATIVE_PROBE_QUEUE_OBJECT)

native-probe-admission-check: $(RECORDER_BINARY)
	CXX="$(CXX)" REB_RECORDER_BINARY="$(abspath $(RECORDER_BINARY))" ./tools/check-native-probe-admission.sh

native-recorder-check:
	CXX="$(CXX)" ./tools/check-native-recorder.sh

# The C++ and Python validators of a script_compiled payload must agree on every
# payload, valid or mutated.
# Chromium's unsafe buffer rule, on the overlay headers that stand alone.
.PHONY: overlay-unsafe-buffer-check
overlay-unsafe-buffer-check:
	python3 tools/check-overlay-unsafe-buffers.py

compiled-script-validators-check:
	CXX="$(CXX)" python3 tools/check-compiled-script-validators.py

native-artifact-capture-check: $(ARTIFACT_RECEIVER_BINARY) $(BROKER_BINARY) origin-trace-backend
	CXX="$(CXX)" python3 tools/check-native-artifact-capture.py --receiver $(ARTIFACT_RECEIVER_BINARY) --broker $(BROKER_BINARY) --analyzer $(abspath $(or $(CARGO_TARGET_DIR),apps/origin-trace-backend/target))/debug/origin-trace-vm --backend $(abspath $(or $(CARGO_TARGET_DIR),apps/origin-trace-backend/target))/debug/origin-trace-backend

# Kills a writer process that shares the real renderer queue; no record behind a
# slot it claimed and never published may be lost without a count.
native-transport-loss-check:
	CXX="$(CXX)" ./tools/check-native-transport-loss.sh

native-network-capture-check:
	CXX="$(CXX)" ./tools/check-native-network-capture.sh

# The tab registry, factory scope and owner hook against pinned content API stand-ins.
.PHONY: native-tab-registry-check
native-tab-registry-check:
	CXX="$(CXX)" ./tools/check-native-tab-registry.sh

# The pausing debugger's browser and renderer files, compiled against working
# stand-ins of the pinned types and run over the debugger's real socket: no
# machine here can build Brave, so this is where they are checked.
.PHONY: native-debugger-pause-compile
native-debugger-pause-compile:
	CXX="$(CXX)" ./tools/check-native-debugger-pause.sh

# Who lets a waiting command begin and who takes it back. `native-tests` runs
# it too; `sanitize` runs it once more under the thread sanitizer, the only one
# that notices a memory order that is too weak.
.PHONY: native-console-turn-check
native-console-turn-check: $(NATIVE_CONSOLE_TURN_TEST)
	$(NATIVE_CONSOLE_TURN_TEST)

# The Console's browser half in the same way: pages that answer, keep still and
# go away.
.PHONY: native-console-session-check
native-console-session-check:
	CXX="$(CXX)" ./tools/check-native-console-session.sh

# C++ request_body/request_target verdicts against the Python validator and the
# shipped Traffic decoders and row model.
.PHONY: network-request-wire-check
network-request-wire-check: $(NETWORK_REQUEST_TEST)
	REB_NETWORK_REQUEST_TEST="$(abspath $(NETWORK_REQUEST_TEST))" node tools/check-network-request-wire.mjs

# C++ scheme class and capture_exclusion verdicts against the Python validator
# and the shipped Traffic and summary models.
.PHONY: network-scope-wire-check
network-scope-wire-check: $(NETWORK_SCOPE_TEST)
	REB_NETWORK_SCOPE_TEST="$(abspath $(NETWORK_SCOPE_TEST))" node tools/check-network-scope-wire.mjs

# C++ loader kind, tab_set and request_tab_link verdicts against the Python
# validator and the shipped Traffic tab model.
.PHONY: tab-link-wire-check
tab-link-wire-check: $(TAB_LINK_TEST)
	REB_TAB_LINK_TEST="$(abspath $(TAB_LINK_TEST))" node tools/check-tab-link-wire.mjs

# C++ WebSocket record verdicts against the Python validator and the UI.
.PHONY: websocket-wire-check
websocket-wire-check: $(WEBSOCKET_TEST)
	REB_WEBSOCKET_TEST="$(abspath $(WEBSOCKET_TEST))" node tools/check-websocket-wire.mjs

.PHONY: request-stack-wire-check
request-stack-wire-check: $(REQUEST_STACK_TEST) $(UI_STARTUP_DEPS)
	REB_REQUEST_STACK_TEST="$(abspath $(REQUEST_STACK_TEST))" node tools/check-request-stack-wire.mjs

.PHONY: debugger-observation-wire-check
debugger-observation-wire-check: $(DEBUGGER_OBSERVATION_TEST)
	REB_DEBUGGER_OBSERVATION_TEST="$(abspath $(DEBUGGER_OBSERVATION_TEST))" node tools/check-debugger-observation-wire.mjs

# Request index rows, sort orders and search against the shipped Traffic model.
.PHONY: request-index-check
REQUEST_INDEX_GOLDEN := $(abspath $(BUILD_DIR)/request-index-golden.json)
request-index-check:
	mkdir -p "$(BUILD_DIR)"
	rm -f "$(REQUEST_INDEX_GOLDEN)"
	$(call ignored-rust-test,--lib,request_index::tests::request_index_ui_parity_golden,\
		REB_REQUEST_INDEX_GOLDEN="$(REQUEST_INDEX_GOLDEN)")
	REB_REQUEST_INDEX_GOLDEN="$(REQUEST_INDEX_GOLDEN)" node tools/check-request-index.mjs

native-proxy-policy-check: $(NATIVE_PROXY_POLICY_TEST)
	$(NATIVE_PROXY_POLICY_TEST)

lint: format-check shellcheck python-check javascript-check repository-check workflow-check
	cargo fmt --check --manifest-path apps/origin-trace-backend/Cargo.toml
	cargo clippy --locked --all-targets --manifest-path apps/origin-trace-backend/Cargo.toml -- -D warnings
	cargo fmt --check --manifest-path apps/deobfuscator-worker/Cargo.toml
	cargo clippy --locked --all-targets --manifest-path apps/deobfuscator-worker/Cargo.toml -- -D warnings
	cargo fmt --check --manifest-path apps/js-lexer/Cargo.toml
	cargo clippy --locked --all-targets --manifest-path apps/js-lexer/Cargo.toml -- -D warnings

deob-worker-build:
	@command -v cargo >/dev/null 2>&1 || { echo "Cargo is not installed" >&2; exit 1; }
	cargo build --locked --manifest-path apps/deobfuscator-worker/Cargo.toml

sanitize:
	$(MAKE) BUILD_DIR=$(SANITIZE_BUILD_DIR) clean
	$(MAKE) \
		BUILD_DIR=$(SANITIZE_BUILD_DIR) \
		WIRE_DECODER_EXECUTABLE=$(SANITIZE_BUILD_DIR)/reb-decoder-test \
		WIRE_DECODER_CHECK_FLAGS=--strict-stderr \
		MAGIC_DECODER_EXECUTABLE=$(SANITIZE_BUILD_DIR)/reb-decoder-test \
		MAGIC_DECODER_CHECK_FLAGS=--strict-stderr \
		OPT_CXXFLAGS="-O1 -g" \
		EXTRA_CXXFLAGS="-fsanitize=$(SANITIZERS) -fno-omit-frame-pointer" \
		EXTRA_LDFLAGS="-fsanitize=$(SANITIZERS)" \
		all native-request-identity-check wire-decoder-check magic-decoder-check native-probe-compile native-proxy-policy-check native-vm-recorder-check owned-vm-helper-check native-tests
	REB_PROBE_TEST_SANITIZERS="$(SANITIZERS)" CXX="$(CXX)" ./tools/check-native-recorder.sh
	REB_PROBE_TEST_SANITIZERS="$(SANITIZERS)" CXX="$(CXX)" ./tools/check-native-transport-loss.sh
	REB_PROBE_TEST_SANITIZERS=thread CXX="$(CXX)" ./tools/check-native-transport-loss.sh
	REB_PROBE_TEST_SANITIZERS="$(SANITIZERS)" REB_RECORDER_BINARY="$(abspath $(SANITIZE_BUILD_DIR))/reb-recorder" CXX="$(CXX)" ./tools/check-native-probe-admission.sh
	REB_PROBE_TEST_SANITIZERS=thread REB_RECORDER_BINARY="$(abspath $(SANITIZE_BUILD_DIR))/reb-recorder" CXX="$(CXX)" ./tools/check-native-probe-admission.sh --js-dispatch-threads
	REB_PROBE_TEST_SANITIZERS=thread CXX="$(CXX)" ./tools/check-native-debugger-pause.sh
	REB_PROBE_TEST_SANITIZERS=thread CXX="$(CXX)" ./tools/check-native-console-session.sh
	$(MAKE) BUILD_DIR=$(SANITIZE_BUILD_DIR)/thread OPT_CXXFLAGS="-O1 -g" EXTRA_CXXFLAGS="-fsanitize=thread" EXTRA_LDFLAGS="-fsanitize=thread" native-console-turn-check
	REB_PROBE_TEST_SANITIZERS="$(SANITIZERS)" CXX="$(CXX)" ./tools/check-native-network-capture.sh
	REB_PROBE_TEST_SANITIZERS="$(SANITIZERS)" CXX="$(CXX)" ./tools/check-native-tab-registry.sh
	REB_PROBE_TEST_SANITIZERS="$(SANITIZERS)" CXX="$(CXX)" python3 tools/check-native-artifact-capture.py --receiver $(SANITIZE_BUILD_DIR)/reb-artifact-receiver --broker $(SANITIZE_BUILD_DIR)/reb-event-broker

format:
	@if command -v $(CLANG_FORMAT) >/dev/null 2>&1; then \
		$(CLANG_FORMAT) -i $(FORMATTED_SOURCES); \
	else \
		echo "$(CLANG_FORMAT) is not installed"; \
		exit 1; \
	fi

format-check:
	@command -v $(CLANG_FORMAT) >/dev/null 2>&1 || { \
		echo "$(CLANG_FORMAT) is not installed" >&2; exit 1; \
	}
	$(CLANG_FORMAT) --dry-run --Werror $(FORMATTED_SOURCES)

# The live launcher's parts share one shell's variables, which shellcheck can
# follow only with every part inlined into the entry.
shellcheck:
	@command -v shellcheck >/dev/null 2>&1 || { \
		echo "shellcheck is not installed" >&2; exit 1; \
	}
	shellcheck $(SHELL_SOURCES)
	node tools/live-session-launcher.mjs --shellcheck

python-check: vm-lab-check
	python3 tools/check-brave-services.py
	python3 tools/release-companion-test.py
	python3 tools/write-release-pair-test.py
	python3 tools/publish-release-pair-test.py
	python3 tools/write-brave-provenance-test.py
	python3 tools/replay-package-test.py
	python3 tools/check-probe-objects.py
	python3 tools/check-integrated-brave-state-test.py
	python3 tools/check-cookie-import-terminal.py
	python3 tools/check-header-observer-patch.py
	python3 tools/check-project-headers.py
	python3 tools/update-chromium-names.py --check
	python3 tools/check-live-acceptance-test.py
	python3 tools/check-twin-runs-test.py
	python3 tools/check-first-real-recording.py
	python3 tools/check-macos-deployment-target.py --self-test
	python3 tools/ci-scope-test.py
	python3 tools/check-brave-parity-test.py
	python3 -m compileall -q tools
	$(RUFF) check tools

vm-lab-check:
	python3 tests/research_ui/test_vm_lab.py

repository-check:
	./scripts/check-repository-hygiene.sh

workflow-check:
	@command -v actionlint >/dev/null 2>&1 || { \
		echo "actionlint is not installed" >&2; exit 1; \
	}
	actionlint

# Changed-file format and lint. TYPECHECK=1 also cargo-checks Rust crates
# whose sources are in the diff. Clippy and the native gates stay in CI.
agent-preflight:
	TYPECHECK="$(TYPECHECK)" ./tools/agent-preflight.sh

# Integrated Brave source receipts, build intents and patch-advance backups
# describe the separate upstream checkout, not build output. Without them the
# next integrated build would refuse its own recorded checkout.
clean:
	@if [ -d "$(BUILD_DIR)" ]; then \
		find "$(BUILD_DIR)" -mindepth 1 -maxdepth 1 ! -name 'integrated-brave-*' -exec rm -rf {} +; \
		if [ -n "$$(find "$(BUILD_DIR)" -mindepth 1 -maxdepth 1 -print -quit)" ]; then \
			echo "Kept integrated Brave source receipts: $(BUILD_DIR)/integrated-brave-*"; \
		else \
			rmdir "$(BUILD_DIR)"; \
		fi; \
	fi

# check-block-graph-ui.mjs renders its controls in the pinned LinkeDOM model.
javascript-check: capture-completeness-check $(UI_STARTUP_DEPS)
	@command -v node >/dev/null 2>&1 || { echo "Node.js is not installed" >&2; exit 1; }
	@set -e; for source in apps/research-ui/*.js apps/runtime-hook-demo/*.mjs $$(find tools -name node_modules -prune -o -type f \( -name '*.mjs' -o -name '*.cjs' \) -print | sort); do node --check "$$source"; done
	node tools/check-evidence-chips.mjs
	node tools/check-vm-request-linkage-ui.mjs
	node tools/check-traffic-capture.mjs
	node tools/check-traffic-selection-work.mjs
	node tools/check-event-window.mjs
	node tools/check-completeness-footer.mjs
	node tools/check-fingerprint-vm-session.mjs
	node tools/check-event-poll-states.mjs
	node tools/check-traffic-capture-qa.mjs
	node tools/check-captured-client-project.mjs
	node tools/check-captured-client-export.mjs
	node tools/check-captured-har.mjs
	node tools/check-captured-export-ui.mjs
	node tools/check-traffic-copy.mjs
	node tools/check-local-overrides.mjs
	node tools/check-graphql-sdl.mjs
	node tools/check-passive-security.mjs
	node tools/check-marker-fuzz.mjs
	node tools/check-global-shape.mjs
	python3 tools/check-replay-recording.py
	python3 tools/check-replay-values.py
	node tools/check-cookie-import.mjs
	node tools/check-owned-vm-integration.mjs
	node tools/check-owned-vm-debugger-ui.mjs
	node tools/check-vm-semantics.mjs
	node tools/check-vm-analysis-packs.mjs
	node tools/check-vm-agent.mjs
	node tools/check-vm-opcode-ledger.mjs
	node tools/check-vm-opcode-ledger-ui.mjs
	node tools/check-vm-states-ui.mjs
	node tools/check-vm-workspace-contract.mjs
	node tools/check-vm-opcode-workspace-ui.mjs
	node tools/check-vm-full-shell-ui.mjs
	node tools/check-owned-opcode-experiments.mjs
	node tools/owned-opcode-experiment-ui-cases.mjs --validate-fixtures
	node tools/check-vm-static.mjs
	node tools/check-vm-static-ui.mjs
	node tools/check-block-graph-ui.mjs
	node tools/check-flow-graph-layout.mjs
	node tools/check-vm-contextual.mjs
	node tools/check-vm-contextual-evidence.mjs
	node tools/check-vm-contextual-ui.mjs
	node tools/check-vm-compatibility-demo.mjs
	node tools/check-vm-linked-model.mjs
	node tools/check-vm-observed-path.mjs
	node tools/check-vm-compare-cli.mjs
	node tools/check-python-client-project.mjs
	node tools/check-native-console-document-start.mjs
	node tools/check-source-format-ui.mjs
	node tools/check-origin-trace-debugger.mjs --field-provenance-only
	node tools/check-rendered-ui-probes.mjs
	node tools/check-evidence-names.mjs
	node tools/check-app-theme.mjs
	node tools/check-origin-trace-launcher.mjs --cleanup-only
	node tools/check-origin-trace-package.mjs --contract-only
	node tools/check-origin-trace-native-close.mjs --contract-only

.PHONY: capture-completeness-check native-only-check
capture-completeness-check:
	node tools/check-capture-completeness-response-evidence.mjs
	node tools/check-capture-completeness-startup.mjs
	node tools/check-capture-completeness-reference.mjs
	node tools/check-capture-completeness-lifecycle.mjs
	node tools/check-capture-completeness-fixture.mjs
	node tools/check-capture-completeness-netlog.mjs
	node tools/check-capture-completeness-integration.mjs
	node tools/check-capture-completeness-report.mjs

.PHONY: native-artifact-capture-check
.PHONY: native-transport-loss-check
