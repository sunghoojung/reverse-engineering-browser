# Public commands stay here; implementation lives in mk/.
.DEFAULT_GOAL := all
.DELETE_ON_ERROR:

include mk/config.mk
include mk/native.mk
include mk/workflows.mk
include mk/quality.mk

.PHONY: native-network-capture-check all app app-build app-demo artifact-producer artifact-receiver recorder recording-verify bootstrap-brave bootstrap-dev-tools brave-doctor brave-probe-check browser-sync broker check clean deob-benchmark deob-worker-build decoder demo e2e format format-check heap-snapshot javascript-check lint live native-build-test native-probe-compile native-probe-admission-check native-recorder-check native-tests origin-trace-backend producer python-check repository-check sanitize shellcheck ui workflow-check workspace-check wire-decoder-check magic-decoder-check agent-preflight
.PHONY: native-only-check rendered-ui-check
.PHONY: native-console native-console-build native-console-check
.PHONY: native-proxy-policy-check brave-foundation-check

all: native-vm-fixture demo producer broker artifact-producer artifact-receiver recorder recording-verify heap-snapshot decoder native-console-build

.PHONY: native-vm-fixture native-vm-recorder-check owned-vm-helper-check
native-vm-fixture: $(NATIVE_VM_FIXTURE_BINARY)

.PHONY: heap-snapshot-check
