# Explicit link dependencies keep each application independent.
# Header dependencies are emitted by the compiler for every translation unit.

DEMO_BINARY := $(BUILD_DIR)/reb-event-demo
PRODUCER_BINARY := $(BUILD_DIR)/reb-event-producer
BROKER_BINARY := $(BUILD_DIR)/reb-event-broker
ARTIFACT_PRODUCER_BINARY := $(BUILD_DIR)/reb-artifact-producer
ARTIFACT_RECEIVER_BINARY := $(BUILD_DIR)/reb-artifact-receiver
RECORDER_BINARY := $(BUILD_DIR)/reb-recorder
RECORDING_VERIFY_BINARY := $(BUILD_DIR)/reb-recording-verify
DECODER_BINARY := $(BUILD_DIR)/reb-decoder
NATIVE_VM_FIXTURE_BINARY := $(BUILD_DIR)/reb-native-vm-fixture
OWNED_VM_FIXTURE_TEST := $(BUILD_DIR)/check-owned-vm-fixture
NATIVE_CONSOLE_BINARY := $(BUILD_DIR)/reb-console
NATIVE_CONSOLE_MESSAGES_OBJECT := $(BUILD_DIR)/browser/integration/brave/overlay/components/reverse_engineering_browser/common/native_console_messages.o
NATIVE_CONSOLE_IO_OBJECT := $(BUILD_DIR)/browser/integration/brave/overlay/components/reverse_engineering_browser/common/native_console_io.o
NATIVE_PROBE_QUEUE_OBJECT := $(BUILD_DIR)/browser/integration/brave/overlay/components/reverse_engineering_browser/common/native_probe_queue.o
NATIVE_WORKER_SOURCE_OBJECT := $(BUILD_DIR)/browser/integration/brave/overlay/components/reverse_engineering_browser/common/native_worker_source.o
NATIVE_WORKER_OBSERVATION_OBJECT := $(BUILD_DIR)/browser/integration/brave/overlay/components/reverse_engineering_browser/common/native_worker_observation.o
NATIVE_WORKER_TRANSFER_OBJECT := $(BUILD_DIR)/browser/integration/brave/overlay/components/reverse_engineering_browser/common/native_worker_transfer.o
NATIVE_WORKER_AUTHORITY_OBJECT := $(BUILD_DIR)/browser/integration/brave/overlay/components/reverse_engineering_browser/browser/native_worker_authority.o
NATIVE_WORKER_TRANSFER_GATE_OBJECT := $(BUILD_DIR)/browser/integration/brave/overlay/components/reverse_engineering_browser/browser/native_worker_transfer_gate.o
NATIVE_PROXY_POLICY_OBJECT := $(BUILD_DIR)/browser/integration/brave/overlay/components/reverse_engineering_browser/browser/native_proxy_policy.o
NATIVE_PROXY_POLICY_TEST := $(BUILD_DIR)/check-native-proxy-policy
NATIVE_CONSOLE_DOCUMENT_START_TEST := $(BUILD_DIR)/check-native-console-document-start
NATIVE_CONSOLE_TURN_TEST := $(BUILD_DIR)/check-native-console-turn
EVENT_TEST_BINARY := $(BUILD_DIR)/tests/event-test
EVENT_BROKER_TEST_BINARY := $(BUILD_DIR)/tests/event-broker-test
VM_DISPATCH_TEST_BINARY := $(BUILD_DIR)/tests/vm-dispatch-test
OWNED_REGISTER_SAMPLER_TEST := $(BUILD_DIR)/tests/owned-register-sampler-test
PAGE_GUEST_SAMPLER_TEST := $(BUILD_DIR)/tests/page-guest-sampler-test
NATIVE_GUEST_TEST := $(BUILD_DIR)/tests/native-wasm-guest-test
JS_DISPATCH_TEST := $(BUILD_DIR)/tests/js-dispatch-test
NETWORK_REQUEST_TEST := $(BUILD_DIR)/tests/network-request-test
NETWORK_SCOPE_TEST := $(BUILD_DIR)/tests/network-scope-test
TAB_LINK_TEST := $(BUILD_DIR)/tests/tab-link-test
WEBSOCKET_TEST := $(BUILD_DIR)/tests/websocket-test
JS_INVOCATION_TEST := $(BUILD_DIR)/tests/js-invocation-test
REQUEST_STACK_TEST := $(BUILD_DIR)/tests/request-stack-test
DEBUGGER_OBSERVATION_TEST := $(BUILD_DIR)/tests/debugger-observation-test
DEBUGGER_PAUSE_WIRE_TEST := $(BUILD_DIR)/tests/debugger-pause-wire-test
ARTIFACT_TEST_BINARY := $(BUILD_DIR)/tests/artifact-test
RECORDING_RING_TEST := $(BUILD_DIR)/tests/recording-ring-test
RECORDING_TRANSPORT_TEST := $(BUILD_DIR)/tests/recording-transport-test
RECORDING_VERIFY_TEST := $(BUILD_DIR)/tests/recording-verify-test
RECORDING_HARDENING_TEST := $(BUILD_DIR)/tests/recording-hardening-test
NATIVE_TEST_BINARIES := $(RECORDING_RING_TEST) $(RECORDING_TRANSPORT_TEST) $(RECORDING_VERIFY_TEST) $(RECORDING_HARDENING_TEST) $(ARTIFACT_TEST_BINARY) $(EVENT_TEST_BINARY) $(EVENT_BROKER_TEST_BINARY) $(VM_DISPATCH_TEST_BINARY) $(OWNED_REGISTER_SAMPLER_TEST) $(PAGE_GUEST_SAMPLER_TEST) $(NATIVE_GUEST_TEST) $(JS_DISPATCH_TEST) $(NETWORK_REQUEST_TEST) $(NETWORK_SCOPE_TEST) $(TAB_LINK_TEST) $(WEBSOCKET_TEST) $(JS_INVOCATION_TEST) $(REQUEST_STACK_TEST) $(DEBUGGER_OBSERVATION_TEST) $(DEBUGGER_PAUSE_WIRE_TEST) $(NATIVE_CONSOLE_DOCUMENT_START_TEST) $(NATIVE_CONSOLE_TURN_TEST)
ORIGIN_TRACE_BACKEND := apps/origin-trace-backend/target/debug/origin-trace-backend
VM_ANALYZER := apps/origin-trace-backend/target/debug/origin-trace-vm

APP_BINARIES := \
	$(NATIVE_VM_FIXTURE_BINARY) \
	$(DEMO_BINARY) \
	$(PRODUCER_BINARY) \
	$(BROKER_BINARY) \
	$(ARTIFACT_PRODUCER_BINARY) \
	$(ARTIFACT_RECEIVER_BINARY) \
	$(RECORDER_BINARY) \
	$(RECORDING_VERIFY_BINARY) \
	$(DECODER_BINARY) \
	$(NATIVE_CONSOLE_BINARY)
$(NATIVE_VM_FIXTURE_BINARY): $(BUILD_DIR)/apps/reb-native-vm-fixture/main.o $(BUILD_DIR)/apps/reb-native-vm-fixture/dispatch_events.o \
	$(BUILD_DIR)/src/analysis/native_vm_recorder.o $(BUILD_DIR)/src/analysis/owned_vm_fixture.o \
	$(BUILD_DIR)/src/capture/event.o $(BUILD_DIR)/src/capture/vm_dispatch.o $(BUILD_DIR)/src/capture/vm_finding.o

DEMO_OBJECTS := $(BUILD_DIR)/apps/reb-event-demo/main.o \
	$(BUILD_DIR)/apps/reb-event-demo/native_queue_checks.o \
	$(BUILD_DIR)/apps/reb-event-demo/worker_observation_checks.o \
	$(BUILD_DIR)/apps/reb-event-demo/worker_source_checks.o \
	$(BUILD_DIR)/apps/reb-event-demo/worker_transfer_checks.o
$(DEMO_BINARY): $(DEMO_OBJECTS) \
	$(BUILD_DIR)/src/capture/event.o $(NATIVE_CONSOLE_MESSAGES_OBJECT) $(NATIVE_PROBE_QUEUE_OBJECT) $(NATIVE_WORKER_SOURCE_OBJECT) $(NATIVE_WORKER_OBSERVATION_OBJECT) $(NATIVE_WORKER_TRANSFER_OBJECT) $(NATIVE_WORKER_AUTHORITY_OBJECT) $(NATIVE_WORKER_TRANSFER_GATE_OBJECT)
$(DEMO_OBJECTS): CPPFLAGS += -Ibrowser/integration/brave/overlay
$(PRODUCER_BINARY): $(BUILD_DIR)/apps/reb-event-producer/main.o \
	$(BUILD_DIR)/src/capture/event.o \
	$(BUILD_DIR)/src/transport/local_ipc.o \
	$(BUILD_DIR)/src/capture/vm_finding.o
$(EVENT_TEST_BINARY): $(BUILD_DIR)/tests/event_test.o \
	$(BUILD_DIR)/src/capture/event.o
$(EVENT_BROKER_TEST_BINARY): $(BUILD_DIR)/tests/event_broker_test.o \
	$(BUILD_DIR)/src/evidence/event_broker.o \
	$(BUILD_DIR)/src/capture/event.o
ARTIFACT_OBJECTS := $(BUILD_DIR)/src/evidence/artifact.o \
	$(BUILD_DIR)/src/evidence/artifact_manifest.o \
	$(BUILD_DIR)/src/evidence/artifact_store.o \
	$(BUILD_DIR)/src/evidence/artifact_stream.o
$(ARTIFACT_TEST_BINARY): $(BUILD_DIR)/tests/artifact_test.o \
	$(ARTIFACT_OBJECTS)
$(VM_DISPATCH_TEST_BINARY): $(BUILD_DIR)/tests/vm_dispatch_test.o \
	$(BUILD_DIR)/src/capture/event.o \
	$(BUILD_DIR)/src/capture/vm_dispatch.o
$(OWNED_REGISTER_SAMPLER_TEST): $(BUILD_DIR)/tests/owned_vm_guest_sampler_test.o \
	$(BUILD_DIR)/src/analysis/owned_vm_guest_sampler.o \
	$(BUILD_DIR)/src/analysis/owned_vm_fixture.o \
	$(BUILD_DIR)/src/analysis/native_vm_recorder.o
$(BUILD_DIR)/tests/page_guest_sampler_test.o: CPPFLAGS += -Ibrowser/integration/brave/overlay
$(PAGE_GUEST_SAMPLER_TEST): $(BUILD_DIR)/tests/page_guest_sampler_test.o
$(BROKER_BINARY): $(BUILD_DIR)/services/event-broker/main.o \
	$(BUILD_DIR)/src/capture/event.o \
	$(BUILD_DIR)/src/evidence/event_broker.o \
	$(BUILD_DIR)/src/transport/local_ipc.o \
	$(BUILD_DIR)/src/evidence/origin_trace.o \
	$(BUILD_DIR)/src/evidence/request_signal_profile.o
$(ARTIFACT_PRODUCER_BINARY): $(BUILD_DIR)/apps/reb-artifact-producer/main.o \
	$(ARTIFACT_OBJECTS) \
	$(BUILD_DIR)/src/transport/local_ipc.o
$(ARTIFACT_RECEIVER_BINARY): $(BUILD_DIR)/services/artifact-receiver/main.o \
	$(ARTIFACT_OBJECTS) \
	$(BUILD_DIR)/src/transport/local_ipc.o
# The recorder carries recording streams from page threads to disk. The ring
# header it shares with the renderer is the overlay's own header, so these
# objects see the overlay include root.
RECORDING_OBJECTS := $(BUILD_DIR)/src/recording/recording_format.o \
	$(BUILD_DIR)/src/recording/recorder.o \
	$(BUILD_DIR)/src/recording/recorder_drain.o \
	$(BUILD_DIR)/src/recording/recorder_files.o \
	$(BUILD_DIR)/src/recording/recorder_ipc.o \
	$(BUILD_DIR)/src/recording/recording_verify.o \
	$(BUILD_DIR)/src/recording/recording_inputs.o
$(RECORDING_OBJECTS) $(BUILD_DIR)/services/recorder/main.o: CPPFLAGS += -Ibrowser/integration/brave/overlay
$(BUILD_DIR)/tests/recording_ring_test.o: CPPFLAGS += -Ibrowser/integration/brave/overlay
$(RECORDING_RING_TEST): $(BUILD_DIR)/tests/recording_ring_test.o
# The transport test runs the recorder and verifier programs, so it needs them built.
$(BUILD_DIR)/tests/recording_transport_test.o: CPPFLAGS += -Ibrowser/integration/brave/overlay
$(BUILD_DIR)/tests/recording_verify_test.o: CPPFLAGS += -Ibrowser/integration/brave/overlay
$(RECORDING_VERIFY_TEST): $(BUILD_DIR)/tests/recording_verify_test.o $(RECORDING_OBJECTS) \
	$(BUILD_DIR)/src/transport/local_ipc.o $(RECORDING_VERIFY_BINARY)
$(RECORDING_TRANSPORT_TEST): $(BUILD_DIR)/tests/recording_transport_test.o $(RECORDING_OBJECTS) \
	$(BUILD_DIR)/src/transport/local_ipc.o $(RECORDER_BINARY) $(RECORDING_VERIFY_BINARY)
# The hardening test starts the recorder program too, to check what a signal does to it.
$(BUILD_DIR)/tests/recording_hardening_test.o: CPPFLAGS += -Ibrowser/integration/brave/overlay
$(RECORDING_HARDENING_TEST): $(BUILD_DIR)/tests/recording_hardening_test.o $(RECORDING_OBJECTS) \
	$(BUILD_DIR)/src/transport/local_ipc.o $(RECORDER_BINARY)
# make e2e runs the recorder as a process with real producers and the verifier,
# and prints what it carried; it is not part of make check.
RECORDING_THROUGHPUT := $(BUILD_DIR)/tests/recording-throughput
$(BUILD_DIR)/tests/recording_throughput.o: CPPFLAGS += -Ibrowser/integration/brave/overlay
$(RECORDING_THROUGHPUT): $(BUILD_DIR)/tests/recording_throughput.o $(RECORDING_OBJECTS) \
	$(BUILD_DIR)/src/transport/local_ipc.o $(RECORDER_BINARY) $(RECORDING_VERIFY_BINARY)
$(RECORDER_BINARY): $(BUILD_DIR)/services/recorder/main.o $(RECORDING_OBJECTS) \
	$(BUILD_DIR)/src/transport/local_ipc.o
$(RECORDING_VERIFY_BINARY): $(BUILD_DIR)/apps/reb-recording-verify/main.o $(BUILD_DIR)/src/recording/recording_verify.o \
	$(BUILD_DIR)/src/recording/recording_inputs.o \
	$(BUILD_DIR)/src/recording/recording_format.o
DECODER_OBJECTS := $(BUILD_DIR)/src/analysis/decoder.o \
	$(BUILD_DIR)/src/analysis/decoder_codecs.o \
	$(BUILD_DIR)/src/analysis/decoder_inspect.o \
	$(BUILD_DIR)/src/analysis/decoder_json.o \
	$(BUILD_DIR)/src/analysis/decoder_jwt.o \
	$(BUILD_DIR)/src/analysis/decoder_sha2.o
$(DECODER_BINARY): $(BUILD_DIR)/apps/reb-decoder/main.o \
	$(DECODER_OBJECTS)
$(NATIVE_CONSOLE_BINARY): $(BUILD_DIR)/apps/native-console/main.o $(NATIVE_CONSOLE_IO_OBJECT)
$(BUILD_DIR)/apps/native-console/main.o: CPPFLAGS += -Ibrowser/integration/brave/overlay
$(DECODER_BINARY): LDLIBS += $(ZLIB_LIBS)

# Authored sanitizer fixtures call the same parser through a test-only process.
# Never package this driver.
$(BUILD_DIR)/reb-decoder-test: $(BUILD_DIR)/tools/decoder-test-driver.o $(DECODER_OBJECTS) mk/native.mk
	@mkdir -p $(@D)
	$(CXX) $(filter %.o,$^) $(LDFLAGS) $(LDLIBS) $(ZLIB_LIBS) -o $@

$(OWNED_VM_FIXTURE_TEST): $(BUILD_DIR)/tools/check-owned-vm-fixture.o $(BUILD_DIR)/src/analysis/native_vm_recorder.o $(BUILD_DIR)/src/analysis/owned_vm_fixture.o

$(NATIVE_PROXY_POLICY_TEST): $(BUILD_DIR)/tools/check-native-proxy-policy.o $(NATIVE_PROXY_POLICY_OBJECT)

# The document-start rule, codec and wire admission are header-only and
# dependency-free, so the production decision code links without Chromium.
$(NATIVE_CONSOLE_DOCUMENT_START_TEST): $(BUILD_DIR)/tools/check-native-console-document-start.o

# So is the word that lets a command begin or takes it back.
$(NATIVE_CONSOLE_TURN_TEST): $(BUILD_DIR)/tools/check-native-console-turn.o

$(BUILD_DIR)/tools/check-native-proxy-policy.o $(BUILD_DIR)/tools/check-native-console-document-start.o $(BUILD_DIR)/tools/check-native-console-turn.o: CPPFLAGS += -Ibrowser/integration/brave/overlay

$(APP_BINARIES) $(NATIVE_PROXY_POLICY_TEST) $(OWNED_VM_FIXTURE_TEST) $(NATIVE_TEST_BINARIES) $(RECORDING_THROUGHPUT):
	@mkdir -p $(@D)
	$(CXX) $(filter %.o,$^) $(LDFLAGS) $(LDLIBS) -o $@

$(BUILD_DIR)/%.o: %.cpp
	@mkdir -p $(@D)
	$(CXX) $(CPPFLAGS) $(COMMON_CXXFLAGS) $(OPT_CXXFLAGS) -c $< -o $@
	SCCACHE_DISABLE=1 $(CXX) $(CPPFLAGS) $(COMMON_CXXFLAGS) $(OPT_CXXFLAGS) -MM -MP -MT $@ -MF $(@:.o=.d) $<

$(BUILD_DIR)/%.o: %.cc
	@mkdir -p $(@D)
	$(CXX) $(CPPFLAGS) $(COMMON_CXXFLAGS) $(OPT_CXXFLAGS) -c $< -o $@
	SCCACHE_DISABLE=1 $(CXX) $(CPPFLAGS) $(COMMON_CXXFLAGS) $(OPT_CXXFLAGS) -MM -MP -MT $@ -MF $(@:.o=.d) $<

# sccache replays cached dependency files with the original output path. Generate
# these separately, without cache, so each build directory has correct targets.
# Discover dependency files without adding sources to any link target implicitly.
NATIVE_CPP_SOURCES := $(wildcard src/*/*.cpp apps/*/*.cpp services/*/*.cpp tests/*.cpp)
NATIVE_OBJECTS := $(patsubst %.cpp,$(BUILD_DIR)/%.o,$(NATIVE_CPP_SOURCES)) \
	$(NATIVE_CONSOLE_MESSAGES_OBJECT) $(NATIVE_PROBE_QUEUE_OBJECT) $(NATIVE_CONSOLE_IO_OBJECT) $(NATIVE_WORKER_SOURCE_OBJECT) $(NATIVE_WORKER_OBSERVATION_OBJECT) $(NATIVE_WORKER_TRANSFER_OBJECT) $(NATIVE_WORKER_AUTHORITY_OBJECT) $(NATIVE_WORKER_TRANSFER_GATE_OBJECT) \
	$(NATIVE_PROXY_POLICY_OBJECT) $(BUILD_DIR)/tools/check-native-proxy-policy.o $(BUILD_DIR)/tools/check-native-console-document-start.o $(BUILD_DIR)/tools/check-native-console-turn.o $(BUILD_DIR)/tools/decoder-test-driver.o $(BUILD_DIR)/tools/check-owned-vm-fixture.o

$(NATIVE_OBJECTS) $(BUILD_DIR)/tools/check-decoder-scale.o: mk/config.mk mk/native.mk $(MACOS_INFO_PLIST)
$(APP_BINARIES) $(NATIVE_PROXY_POLICY_TEST) $(OWNED_VM_FIXTURE_TEST) $(NATIVE_TEST_BINARIES) $(RECORDING_THROUGHPUT): mk/native.mk

-include $(NATIVE_OBJECTS:.o=.d)

$(BUILD_DIR)/check-decoder-scale: $(BUILD_DIR)/tools/check-decoder-scale.o $(DECODER_OBJECTS)
	@mkdir -p $(@D)
	$(CXX) $(filter %.o,$^) $(LDFLAGS) $(LDLIBS) $(ZLIB_LIBS) -o $@
-include $(BUILD_DIR)/tools/check-decoder-scale.d

# Test-only ABI producer. No authored JSON substitute for cross-language checks.
NATIVE_WASM_DISPATCH_GOLDEN := $(BUILD_DIR)/reb-native-wasm-dispatch-golden
.PHONY: native-wasm-dispatch-golden
native-wasm-dispatch-golden: $(NATIVE_WASM_DISPATCH_GOLDEN)
$(BUILD_DIR)/tools/native-wasm-dispatch-golden.o: mk/config.mk mk/native.mk $(MACOS_INFO_PLIST)
$(NATIVE_WASM_DISPATCH_GOLDEN): $(BUILD_DIR)/tools/native-wasm-dispatch-golden.o $(BUILD_DIR)/src/capture/event.o mk/native.mk
	$(CXX) $(filter %.o,$^) $(LDFLAGS) $(LDLIBS) -o $@
-include $(BUILD_DIR)/tools/native-wasm-dispatch-golden.d

# Native guest ABI producer; shares the actual renderer encoder.
NATIVE_WASM_GUEST_GOLDEN := $(BUILD_DIR)/reb-native-wasm-guest-golden
.PHONY: native-wasm-guest-golden
native-wasm-guest-golden: $(NATIVE_WASM_GUEST_GOLDEN)
$(BUILD_DIR)/tools/native-wasm-guest-golden.o: mk/config.mk mk/native.mk $(MACOS_INFO_PLIST)
$(NATIVE_WASM_GUEST_GOLDEN): $(BUILD_DIR)/tools/native-wasm-guest-golden.o $(BUILD_DIR)/src/capture/event.o mk/native.mk
	$(CXX) $(filter %.o,$^) $(LDFLAGS) $(LDLIBS) -o $@
-include $(BUILD_DIR)/tools/native-wasm-guest-golden.d

$(BUILD_DIR)/tests/native_wasm_guest_test.o: CPPFLAGS += -Ibrowser/integration/brave/overlay -Itools/native-test-support
$(NATIVE_GUEST_TEST): $(BUILD_DIR)/tests/native_wasm_guest_test.o

# Overlay renderer encoder and core decoder must agree on every JavaScript
# dispatch field; the same producer emits the cross-language golden cases.
$(BUILD_DIR)/tests/js_dispatch_test.o: CPPFLAGS += -Ibrowser/integration/brave/overlay
$(JS_DISPATCH_TEST): $(BUILD_DIR)/tests/js_dispatch_test.o $(BUILD_DIR)/src/capture/event.o
# The same parity rule for invocation records and the Wasm context versions.
$(BUILD_DIR)/tests/js_invocation_test.o: CPPFLAGS += -Ibrowser/integration/brave/overlay
$(JS_INVOCATION_TEST): $(BUILD_DIR)/tests/js_invocation_test.o $(BUILD_DIR)/src/capture/event.o

# Overlay producer and core consumer of the network request target/body records
# and the request_body artifact policy of the production receiver.
NETWORK_REQUEST_TEST_OBJECTS := $(BUILD_DIR)/tests/network_request_test.o \
	$(BUILD_DIR)/tests/network_request_test_bodies.o \
	$(BUILD_DIR)/tests/network_request_test_headers.o \
	$(BUILD_DIR)/tests/network_request_test_responses.o
$(NETWORK_REQUEST_TEST_OBJECTS): CPPFLAGS += -Ibrowser/integration/brave/overlay
$(NETWORK_REQUEST_TEST): $(NETWORK_REQUEST_TEST_OBJECTS) $(BUILD_DIR)/src/capture/event.o \
	$(ARTIFACT_OBJECTS)
$(BUILD_DIR)/tests/network_scope_test.o: CPPFLAGS += -Ibrowser/integration/brave/overlay
$(NETWORK_SCOPE_TEST): $(BUILD_DIR)/tests/network_scope_test.o $(BUILD_DIR)/src/capture/event.o
$(BUILD_DIR)/tests/tab_link_test.o: CPPFLAGS += -Ibrowser/integration/brave/overlay
$(TAB_LINK_TEST): $(BUILD_DIR)/tests/tab_link_test.o $(BUILD_DIR)/src/capture/event.o \
	$(BUILD_DIR)/src/evidence/origin_trace.o
$(BUILD_DIR)/tests/websocket_test.o: CPPFLAGS += -Ibrowser/integration/brave/overlay
$(WEBSOCKET_TEST): $(BUILD_DIR)/tests/websocket_test.o $(BUILD_DIR)/src/capture/event.o \
	$(BUILD_DIR)/src/evidence/origin_trace.o
# Overlay producer and core consumer of request stack records and artifacts.
$(BUILD_DIR)/tests/request_stack_test.o: CPPFLAGS += -Ibrowser/integration/brave/overlay
$(REQUEST_STACK_TEST): $(BUILD_DIR)/tests/request_stack_test.o $(BUILD_DIR)/src/capture/event.o \
	$(ARTIFACT_OBJECTS) $(BUILD_DIR)/src/evidence/origin_trace.o
$(BUILD_DIR)/tests/debugger_observation_test.o: CPPFLAGS += -Ibrowser/integration/brave/overlay
$(DEBUGGER_OBSERVATION_TEST): $(BUILD_DIR)/tests/debugger_observation_test.o $(BUILD_DIR)/src/capture/event.o \
	$(BUILD_DIR)/src/evidence/event_broker.o $(BUILD_DIR)/src/evidence/origin_trace.o
# The overlay's wire header needs nothing from Chromium, so the host compiles
# and runs it with the repository's own flags.
$(BUILD_DIR)/tests/debugger_pause_wire_test.o: CPPFLAGS += -Ibrowser/integration/brave/overlay
$(DEBUGGER_PAUSE_WIRE_TEST): $(BUILD_DIR)/tests/debugger_pause_wire_test.o
NATIVE_JS_DISPATCH_GOLDEN := $(BUILD_DIR)/reb-native-js-dispatch-golden
.PHONY: native-js-dispatch-golden
native-js-dispatch-golden: $(NATIVE_JS_DISPATCH_GOLDEN)
$(BUILD_DIR)/tools/native-js-dispatch-golden.o: mk/config.mk mk/native.mk $(MACOS_INFO_PLIST)
$(NATIVE_JS_DISPATCH_GOLDEN): $(BUILD_DIR)/tools/native-js-dispatch-golden.o $(BUILD_DIR)/src/capture/event.o mk/native.mk
	$(CXX) $(filter %.o,$^) $(LDFLAGS) $(LDLIBS) -o $@
-include $(BUILD_DIR)/tools/native-js-dispatch-golden.d

# C++ outputs required by the native gates. CI builds this with -j before
# invoking Cargo so the two compilers do not share one jobserver.
.PHONY: cpp-build
cpp-build: $(APP_BINARIES) $(NATIVE_TEST_BINARIES) $(NATIVE_PROXY_POLICY_TEST) $(OWNED_VM_FIXTURE_TEST) \
	$(NATIVE_WASM_DISPATCH_GOLDEN) $(NATIVE_WASM_GUEST_GOLDEN) $(NATIVE_JS_DISPATCH_GOLDEN) \
	$(BUILD_DIR)/check-decoder-scale $(NATIVE_PROBE_QUEUE_OBJECT)
