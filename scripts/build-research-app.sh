#!/usr/bin/env bash

set -euo pipefail

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "Origin Trace application builds currently require macOS" >&2
  exit 1
fi

# The native smoke checks run by default. REB_APP_SMOKE_CHECKS=0 builds the
# same bundle without them; CI's rendered-UI job uses it because the
# macos-package job of the same run executes every one on the same source.
# The agent CLI stand-in is always built: the rendered UI runs it as Claude.
smoke_checks="${REB_APP_SMOKE_CHECKS:-1}"
case "${smoke_checks}" in
  0 | 1) ;;
  *)
    echo "REB_APP_SMOKE_CHECKS must be 0 or 1, not ${smoke_checks}" >&2
    exit 2
    ;;
esac
smoke() {
  if [[ "${smoke_checks}" == 1 ]]; then
    "$@"
  fi
}

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# A release carries the replay program of the browser it is paired with, which
# scripts/prepare-release-brave.sh checked against the pin and leaves in
# build/release-pair/replay/reb-replay. A local build has none: the program
# plays only what its own browser build recorded, and which one that is only
# the pin says. The app then says that no replay program is installed.
replay_program="${REB_APP_REPLAY_PROGRAM:-}"
if [[ -n "${replay_program}" ]]; then
  python3 "${repo_root}/tools/replay_package.py" check "${replay_program}"
fi
final_app_path="${repo_root}/build/Origin Trace.app"
# Assemble and sign a private copy, then replace the bundle in one rename. A
# failed or interrupted build leaves the previous complete bundle, never an
# unsigned partial one that only looks like an app.
mkdir -p "${repo_root}/build"
staging_root="$(mktemp -d "${repo_root}/build/.origin-trace-app.XXXXXX")"
trap 'rm -rf "${staging_root}"' EXIT
app_path="${staging_root}/Origin Trace.app"
contents_path="${app_path}/Contents"
macos_path="${contents_path}/MacOS"
resources_path="${contents_path}/Resources"
info_plist="${repo_root}/apps/research-ui/macos/Info.plist"
# Swift otherwise targets the build host's release. Every Swift executable,
# smoke checks included, targets the oldest macOS the bundle declares, as
# mk/config.mk does for the C++ helpers.
minimum_macos="$(plutil -extract LSMinimumSystemVersion raw -o - "${info_plist}")"
swiftc=(xcrun swiftc -target "$(uname -m)-apple-macos${minimum_macos}")
swift_source="${repo_root}/apps/research-ui/macos/OriginTraceApp.swift"
# What OriginTraceApp.swift held besides the application delegate's launch and
# the reb:// routes, one file per type or extension. Only the app compiles them.
app_sources=(
  "${repo_root}/apps/research-ui/macos/NativeUIURL.swift"
  "${repo_root}/apps/research-ui/macos/SchemeTaskRegistry.swift"
  "${repo_root}/apps/research-ui/macos/EvidenceStores.swift"
  "${repo_root}/apps/research-ui/macos/LocalContentHandler.swift"
  "${repo_root}/apps/research-ui/macos/LocalContentHandler+APICollection.swift"
  "${repo_root}/apps/research-ui/macos/LocalContentHandler+AnalystWorkspace.swift"
  "${repo_root}/apps/research-ui/macos/LocalContentHandler+AnalystRunner.swift"
  "${repo_root}/apps/research-ui/macos/LocalContentHandler+Artifacts.swift"
  "${repo_root}/apps/research-ui/macos/LocalContentHandler+RequestSignals.swift"
  "${repo_root}/apps/research-ui/macos/OriginTraceApp+Menus.swift"
  "${repo_root}/apps/research-ui/macos/OriginTraceApp+Settings.swift"
  "${repo_root}/apps/research-ui/macos/SettingsStoragePane.swift"
  "${repo_root}/apps/research-ui/macos/SessionStorage.swift"
  "${repo_root}/apps/research-ui/macos/AppearanceBridge.swift"
  "${repo_root}/apps/research-ui/macos/SettingsConnect.swift"
  "${repo_root}/apps/research-ui/macos/SettingsControls.swift"
  "${repo_root}/apps/research-ui/macos/SettingsCapturePane.swift"
  "${repo_root}/apps/research-ui/macos/SettingsAgentsPane.swift"
  "${repo_root}/apps/research-ui/macos/SettingsBrowserPane.swift"
  "${repo_root}/apps/research-ui/macos/SettingsAppearancePane.swift"
  "${repo_root}/apps/research-ui/macos/OriginTraceApp+SessionReview.swift"
  "${repo_root}/apps/research-ui/macos/OriginTraceApp+LiveSession.swift"
  "${repo_root}/apps/research-ui/macos/OriginTraceApp+Navigation.swift"
)
stored_evidence_backend_source="${repo_root}/apps/research-ui/macos/StoredEvidenceBackend.swift"
workspace_lease_source="${repo_root}/apps/research-ui/macos/NativeWorkspaceLease.swift"
analyst_runner_source="${repo_root}/apps/research-ui/macos/AnalystRunner.swift"
analyst_runner_entitlements="${repo_root}/apps/research-ui/macos/OriginTraceAnalystRunner.entitlements"
close_smoke_source="${repo_root}/apps/research-ui/macos/NativeCloseGuardSmoke.swift"
close_guard_source="${repo_root}/apps/research-ui/macos/NativeCloseGuard.swift"
har_save_source="${repo_root}/apps/research-ui/macos/HarSave.swift"
har_save_smoke_source="${repo_root}/apps/research-ui/macos/HarSaveSmoke.swift"
live_session_source="${repo_root}/apps/research-ui/macos/LiveSessionCoordinator.swift"
live_session_options_source="${repo_root}/apps/research-ui/macos/LiveSessionOptions.swift"
preferences_source="${repo_root}/apps/research-ui/macos/Preferences.swift"
settings_window_source="${repo_root}/apps/research-ui/macos/SettingsWindow.swift"
recorded_session_source="${repo_root}/apps/research-ui/macos/RecordedSession.swift"
decoder_service_source="${repo_root}/apps/research-ui/macos/DecoderService.swift"
decoder_binary="${repo_root}/build/reb-decoder"
agent_core_source="${repo_root}/apps/research-ui/macos/AgentCore.swift"
agent_bridge_source="${repo_root}/apps/research-ui/macos/AgentBridge.swift"
session_panel_source="${repo_root}/apps/research-ui/macos/SessionPanel.swift"
page_outbox_source="${repo_root}/apps/research-ui/macos/NativePageOutbox.swift"
agent_cli_source="${repo_root}/apps/research-ui/macos/AgentCLI.swift"
agent_chatgpt_source="${repo_root}/apps/research-ui/macos/AgentChatGPTAuth.swift"
# What AgentCore.swift and AgentCLI.swift held besides the agent's boundaries
# and the shared CLI turn, one file per type. The app and the check-agent-core
# binary both compile them.
agent_sources=(
  "${repo_root}/apps/research-ui/macos/AgentChildProcess.swift"
  "${repo_root}/apps/research-ui/macos/AgentCLILocator.swift"
  "${repo_root}/apps/research-ui/macos/AgentCLIStatus.swift"
  "${repo_root}/apps/research-ui/macos/AgentClaudeDriver.swift"
  "${repo_root}/apps/research-ui/macos/AgentGrokDriver.swift"
  "${repo_root}/apps/research-ui/macos/AgentProviderProxy.swift"
  "${repo_root}/apps/research-ui/macos/AgentMCPClient.swift"
  "${repo_root}/apps/research-ui/macos/AgentTranscript.swift"
  "${repo_root}/apps/research-ui/macos/AgentSession.swift"
)
cargo build --locked --release --manifest-path "${repo_root}/apps/deobfuscator-worker/Cargo.toml"
deobfuscation_binary="${repo_root}/apps/deobfuscator-worker/target/release/reb-deobfuscator-worker"
icon_source="${repo_root}/apps/research-ui/macos/assets/origin-trace-icon.png"
iconset_path="${repo_root}/build/OriginTrace.iconset"
research_ui_resources="${resources_path}/research-ui"

mkdir -p "${macos_path}" "${resources_path}"
cp "${info_plist}" "${contents_path}/Info.plist"
# Remember a reused local browser output without copying its source or bundle.
# This optional hint never substitutes for the runtime bundle/executable checks.
REB_PACKAGE_REPOSITORY="${repo_root}" REB_PACKAGE_RESOURCES="${resources_path}" \
  REB_PACKAGE_HEAD="$(git -C "${repo_root}" rev-parse HEAD 2>/dev/null || echo unknown)" python3 - <<'PY'
import json
import os
from pathlib import Path
import plistlib

root = Path(os.environ["REB_PACKAGE_REPOSITORY"])
brave = os.environ.get("REB_BRAVE_DIRECTORY")
receipt = root / "build/integrated-brave-state.json"
if not brave and receipt.is_file():
    state = json.loads(receipt.read_text())
    brave = state.get("brave")
    head = os.environ["REB_PACKAGE_HEAD"]
    if state.get("integration") != head:
        # Only a location hint; the launcher's own checks still govern the browser.
        print(f"Note: BraveBuild.plist names the Brave checkout recorded for integration "
              f"{state.get('integration')}, not this source {head}; rebuild Brave to pair them.")
output = os.environ.get("REB_BRAVE_OUTPUT_DIRECTORY")
if not output:
    output = Path(brave).parent / "out/Component_arm64" if brave else root / "browser/worktree/src/out/Component_arm64"
application = Path(output) / "Brave Browser Development.app"
if application.is_dir():
    configuration = Path(os.environ["REB_PACKAGE_RESOURCES"]) / "BraveBuild.plist"
    with configuration.open("wb") as destination:
        plistlib.dump({"ApplicationPath": str(application.resolve())}, destination)
PY
mkdir -p "${research_ui_resources}"
# One explicit packaged copy serves both the native scheme and live HTTP UI.
for asset in index.html app.css traffic_inspector.css fingerprinting.css sources_view.css tool_workspaces.css shell_layout.css traffic_ledger.css console_workbench.css evidence_notebook.css vm_workspace.css vm_workbench.css vm_states.css screen_polish.css workbench_polish.css control_system.css color_system.css traffic_messages.css block_graph.css block_graph.js block_graph_view.js block_graph_panels.js wasm_diff_view.css wasm_diff_view.js wasm_comments.css wasm_comments.js wasm_carry.js wasm_readable.css wasm_readable.js block_graph_model.js block_graph_layout.js graph_layout_client.js flow_graph.css flow_graph.js flow_graph_viewport.js flow_graph_draw.js flow_graph_select.js flow_graph_details.js flow_graph_input.js flow_graph_model.js flow_graph_layout_order.js flow_graph_layout_place.js flow_graph_layout_route.js flow_graph_layout.js flow_graph_worker.js flow_timeline.js flow_workspace.css flow_workspace.js flow_workspace_cfg.js flow_workspace_related.js flow_workspace_keys.js entropy_map.css entropy_map.js wasm_identification.css wasm_identification.js backend_map.css backend_map.js wasm_inspection.js command_palette.js count_text.js evidence_chips.js evidence_chips.css app_state.js evidence_models.js evidence_models_chromium.js evidence_models_vm_records.js evidence_models_request_records.js evidence_models_sockets.js evidence_models_responses.js evidence_models_requests.js evidence_models_vm.js evidence_models_vm_opcodes.js evidence_models_vm_dispatch.js evidence_models_vm_workspace.js evidence_records.js evidence_observations.js evidence_package.js float32_inspector.js evidence_comparison.js source_syntax.js source_syntax_mapping.js source_syntax_pretty.js source_syntax_tokens.js source_syntax_highlight.js source_format.js code_view.js source_facts.js source_search.js source_tree.js traffic_view.js traffic_view_rows.js traffic_view_coverage.js traffic_payload_model.js traffic_payload.js traffic_index.js traffic_filter.js traffic_columns.js traffic_overview.js traffic_copy.js network_scope.js request_tabs.js traffic_body_view.js traffic_response.js traffic_messages.js traffic_message_list.js traffic_headers.js traffic_cookies.js captured_client_templates.js captured_client.js captured_export_dialog.js captured_export_formats.js vm_debugger.js vm_static.js vm_static_view.js vm_contextual.js vm_contextual_evidence.js vm_contextual_view.js vm_analysis_packs.js vm_opcode_ledger.js vm_opcode_ledger_view.js vm_states_model.js vm_states_draw.js vm_states_values.js vm_states_program.js vm_states_time.js vm_states_steps.js vm_states.js vm_semantics.js pane_layout.js native_console_completion.js native_console_transcript.js native_console_results.js native_console_document_start.js native_console.js investigation_navigation.js investigation_notebook.js evidence_names.js wasm_function_names.js invocation_sites.js request_stack.js fingerprint_canvas.js fingerprint_view.js vm_lab_sections.js vm_lab_workspace.js vm_lab.js traffic_list.js traffic_requests.js traffic_selection.js request_inspector.js origin_trace_view.js api_collection.js local_analyst.js local_analyst_view.js decoder_tools.js local_analyst_actions.js source_catalog.js source_window.js source_content.js source_deobfuscation.js source_loading.js evidence_poll.js screen_controls.js app_start.js app.js agent_panel.js agent_panel_model.js agent_panel_choices.js agent_panel_transcript.js agent_panel_tools.js agent_panel_loop.js agent_panel_session.js agent_panel_menus.js agent_panel_surface.js agent_panel.css session_panel.js session_panel.css vm_program_workspace.js xrefs_view.js xrefs_view.css value_flow_view.js value_flow_view.css wasm_runner.js wasm_runner.css debugger_sidebar.js debugger_sidebar_records.js debugger_sidebar_dom.js debugger_sidebar_threads.js debugger_sidebar_watch.js debugger_sidebar_observations.js debugger_sidebar_mount.js debugger_sidebar.css debugger_pause.js debugger_pause.css analyst_runner_core.js analyst_runner_node.js; do
  cp "${repo_root}/apps/research-ui/${asset}" "${research_ui_resources}/${asset}"
done
# The agent dock's LangGraph loop: one browser bundle per provider, built from
# the lockfile and loaded from these resources only when the agent is turned on.
"${repo_root}/scripts/build-agent-runtime.sh" "${repo_root}/build/agent-runtime"
for provider in claude chatgpt; do
  cp "${repo_root}/build/agent-runtime/agent_runtime_${provider}.js" "${research_ui_resources}/agent_runtime_${provider}.js"
done
cp "${repo_root}/build/agent-runtime/agent_runtime.LICENSES.txt" "${resources_path}/AgentRuntimeLicenses.txt"
node "${repo_root}/tools/check-agent-runtime.mjs" \
  "${research_ui_resources}/agent_runtime_claude.js" "${research_ui_resources}/agent_runtime_chatgpt.js"
cargo build --locked --release --manifest-path "${repo_root}/apps/origin-trace-backend/Cargo.toml"
# The backend links the vendored Triskel (MPL-2.0) and {fmt} (MIT) graph layout
# code. Ship both notices and where Triskel's source is; see
# apps/origin-trace-backend/vendor/README.md.
graph_layout_vendor="${repo_root}/apps/origin-trace-backend/vendor"
triskel_revision="196ba112eba992c1460af3097c038defcf7a7e45"
{
  echo "OriginTraceBackend includes these projects for graph layout."
  echo
  echo "Triskel, commit ${triskel_revision}, under the Mozilla Public License 2.0."
  echo "Source: https://github.com/triskellib/triskel/tree/${triskel_revision}"
  echo "The compiled files are lib/include and lib/src without lib/src/renderer and"
  echo "lib/src/llvm, also in this application's source at"
  echo "apps/origin-trace-backend/vendor/triskel. Two are modified, by changes"
  echo "apps/origin-trace-backend/build.rs makes to copies at build time:"
  echo "lib/src/layout/sugiyama/sugiyama.cpp is compiled with std::ranges::stable_sort"
  echo "in place of std::ranges::sort in coordinate_assignment_iteration, and"
  echo "lib/src/layout/sugiyama/network_simplex.cpp with init_rank throwing"
  echo "std::runtime_error once it has made more passes than the graph has nodes."
  echo
  cat "${graph_layout_vendor}/triskel/LICENSE"
  echo
  echo "{fmt} 12.2.0, header only and unmodified, under the MIT license."
  echo "Source: https://github.com/fmtlib/fmt/tree/12.2.0"
  echo
  cat "${graph_layout_vendor}/fmt/LICENSE"
} > "${resources_path}/GraphLayoutLicenses.txt"
cp "${repo_root}/apps/origin-trace-backend/target/release/origin-trace-backend" "${macos_path}/OriginTraceBackend"
cp "${repo_root}/apps/origin-trace-backend/target/release/origin-trace-vm" "${macos_path}/OriginTraceVMAnalyzer"
cp "${repo_root}/apps/origin-trace-backend/target/release/reb-api" "${macos_path}/OriginTraceAPI"
# Stored-evidence Wasm analyses are forwarded to OriginTraceBackend, which
# hosts the same provider; never retain the retired helper in a rebuilt bundle.
rm -f "${macos_path}/OriginTraceWasmInspector"
chmod 755 "${macos_path}/OriginTraceBackend" "${macos_path}/OriginTraceVMAnalyzer" "${macos_path}/OriginTraceAPI"
cp "${repo_root}/scripts/run-live-session.sh" "${resources_path}/run-live-session.sh"
chmod 755 "${resources_path}/run-live-session.sh"
# The launcher sources its parts from live-session/ beside itself.
mkdir "${resources_path}/live-session"
cp "${repo_root}/scripts/live-session/"*.sh "${resources_path}/live-session/"
chmod 644 "${resources_path}/live-session/"*.sh
# The backend runs a replay of a recording only through this launcher, which cuts
# the replay program off from the network and from what it does not need.
cp "${repo_root}/tools/replay-recording.py" "${resources_path}/replay-recording.py"
chmod 755 "${resources_path}/replay-recording.py"
# The program looks for V8's data beside itself, and data in Contents/MacOS would
# be code without a signature. In Resources the seal of the app covers all of it.
if [[ -n "${replay_program}" ]]; then
  cp -R "${replay_program}" "${resources_path}/reb-replay"
fi
cp "${decoder_binary}" "${macos_path}/OriginTraceDecoder"
chmod 755 "${macos_path}/OriginTraceDecoder"
cp "${repo_root}/build/reb-event-broker" "${macos_path}/OriginTraceEventBroker"
cp "${repo_root}/build/reb-artifact-receiver" "${macos_path}/OriginTraceArtifactReceiver"
# A complete recording session (the start panel option, start_live_session)
# stores the page threads' streams with the recorder and checks them with the
# verifier when it ends. The launcher takes both from the bundle, so a session
# started from the app never depends on a build/ folder.
cp "${repo_root}/build/reb-recorder" "${macos_path}/OriginTraceRecorder"
cp "${repo_root}/build/reb-recording-verify" "${macos_path}/OriginTraceRecordingVerify"
# Never retain a retired helper in an incrementally rebuilt app bundle.
rm -f "${macos_path}/OriginTraceDebuggerTransport" "${macos_path}/OriginTraceHeapSnapshot"
cp "${repo_root}/build/reb-native-vm-fixture" "${macos_path}/OriginTraceOwnedVmFixture"
chmod 755 "${macos_path}/OriginTraceOwnedVmFixture"
cp "${repo_root}/build/reb-console" "${macos_path}/OriginTraceNativeConsole"
chmod 755 "${macos_path}/OriginTraceNativeConsole"
chmod 755 \
  "${macos_path}/OriginTraceEventBroker" \
  "${macos_path}/OriginTraceArtifactReceiver" \
  "${macos_path}/OriginTraceRecorder" \
  "${macos_path}/OriginTraceRecordingVerify"
cp "${deobfuscation_binary}" "${macos_path}/OriginTraceDeobfuscator"
chmod 755 "${macos_path}/OriginTraceDeobfuscator"
rm -rf "${iconset_path}"
mkdir -p "${iconset_path}"

render_icon() {
  local pixels="$1"
  local filename="$2"
  sips -z "${pixels}" "${pixels}" "${icon_source}" \
    --out "${iconset_path}/${filename}" >/dev/null
}

render_icon 16 icon_16x16.png
render_icon 32 icon_16x16@2x.png
render_icon 32 icon_32x32.png
render_icon 64 icon_32x32@2x.png
render_icon 128 icon_128x128.png
render_icon 256 icon_128x128@2x.png
render_icon 256 icon_256x256.png
render_icon 512 icon_256x256@2x.png
render_icon 512 icon_512x512.png
render_icon 1024 icon_512x512@2x.png
xcrun iconutil -c icns "${iconset_path}" -o "${resources_path}/OriginTrace.icns"

if [[ "${smoke_checks}" == 0 ]]; then
  echo "Skipping the native smoke checks (REB_APP_SMOKE_CHECKS=0)."
fi

smoke "${swiftc[@]}" -parse-as-library \
  "${workspace_lease_source}" "${repo_root}/apps/research-ui/macos/NativeWorkspaceLeaseChecks.swift" \
  -o "${repo_root}/build/check-native-workspace-lease"
smoke "${repo_root}/build/check-native-workspace-lease"
smoke env REB_WORKSPACE_LEASE_TEST_HELPER="${repo_root}/build/check-native-workspace-lease" \
  cargo test --locked --manifest-path "${repo_root}/apps/origin-trace-backend/Cargo.toml" \
  workspace_native_lock_interoperability -- --ignored

smoke "${swiftc[@]}" -parse-as-library \
  "${live_session_source}" "${live_session_options_source}" "${preferences_source}" "${recorded_session_source}" "${repo_root}/tools/check-live-session-failure.swift" \
  -o "${repo_root}/build/check-live-session-failure"
smoke "${repo_root}/build/check-live-session-failure"

smoke "${swiftc[@]}" -parse-as-library \
  "${repo_root}/apps/research-ui/macos/SessionStorage.swift" "${repo_root}/tools/check-session-storage.swift" \
  -o "${repo_root}/build/check-session-storage"
smoke "${repo_root}/build/check-session-storage"

"${swiftc[@]}" -parse-as-library -framework Cocoa -framework WebKit \
  "${agent_core_source}" "${agent_cli_source}" "${agent_chatgpt_source}" "${agent_bridge_source}" "${page_outbox_source}" \
  "${agent_sources[@]}" \
  "${repo_root}/apps/research-ui/macos/SettingsConnect.swift" \
  "${repo_root}/tools/check-agent-core.swift" "${repo_root}/tools/check-agent-subscriptions.swift" \
  "${repo_root}/tools/check-agent-sharing.swift" "${repo_root}/tools/agent-cli-stand-in.swift" \
  -o "${repo_root}/build/check-agent-core"
smoke "${repo_root}/build/check-agent-core" "${repo_root}/apps/origin-trace-backend/target/release/reb-api"

smoke "${swiftc[@]}" -parse-as-library -framework Cocoa -framework WebKit \
  "${har_save_source}" "${repo_root}/tools/check-har-save.swift" \
  -o "${repo_root}/build/check-har-save"
smoke "${repo_root}/build/check-har-save"

smoke "${swiftc[@]}" -parse-as-library \
  "${stored_evidence_backend_source}" "${repo_root}/tools/check-stored-evidence-backend.swift" \
  -o "${repo_root}/build/check-stored-evidence-backend"
smoke "${repo_root}/build/check-stored-evidence-backend" "${macos_path}/OriginTraceBackend"

"${swiftc[@]}" \
  -parse-as-library \
  -framework Cocoa \
  -framework WebKit \
  -framework Security \
  "${swift_source}" "${stored_evidence_backend_source}" "${workspace_lease_source}" "${decoder_service_source}" "${agent_core_source}" "${agent_cli_source}" "${agent_chatgpt_source}" "${agent_bridge_source}" "${session_panel_source}" "${page_outbox_source}" "${live_session_source}" "${live_session_options_source}" "${preferences_source}" "${settings_window_source}" "${recorded_session_source}" "${close_guard_source}" "${close_smoke_source}" "${har_save_source}" "${har_save_smoke_source}" \
  "${app_sources[@]}" \
  "${agent_sources[@]}" \
  -o "${macos_path}/OriginTrace"

"${macos_path}/OriginTrace" --check-native-ui-url

"${swiftc[@]}" \
  -parse-as-library \
  -framework JavaScriptCore \
  "${analyst_runner_source}" \
  -o "${macos_path}/OriginTraceAnalystRunner"

codesign --force --deep --sign - "${app_path}" >/dev/null
# Without allow-jit, JavaScriptCore interprets every analyst script: summing a
# 57 MB artifact's bytes takes 4.4 s instead of 0.09 s. Only the runner gets
# it, and the app is sealed again over the re-signed runner.
codesign --force --sign - --entitlements "${analyst_runner_entitlements}" \
  "${macos_path}/OriginTraceAnalystRunner" >/dev/null
codesign --force --sign - "${app_path}" >/dev/null
# Signing the app has to leave the program as its record names it.
if [[ -n "${replay_program}" ]]; then
  python3 "${repo_root}/tools/replay_package.py" check "${resources_path}/reb-replay"
fi
# macOS opens the app on any release LSMinimumSystemVersion admits, but will
# not start a helper built for a newer one. Never replace the bundle with one
# that has such a helper.
python3 "${repo_root}/tools/check-macos-deployment-target.py" "${app_path}"
rm -rf "${final_app_path}"
mv "${app_path}" "${final_app_path}"
echo "Built ${final_app_path}"
