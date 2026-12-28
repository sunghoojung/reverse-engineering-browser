#!/usr/bin/env bash

set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
readonly script_dir
repository_root="$(cd "${script_dir}/.." && pwd)"
readonly repository_root
readonly brave_directory="${REB_BRAVE_DIRECTORY:-${repository_root}/browser/worktree/src/brave}"
chromium_directory="$(cd "${brave_directory}/.." 2>/dev/null && pwd)" || chromium_directory=""
readonly chromium_directory
host_system="$(uname -s)"
readonly host_system
# Brave names its development output Component on the architecture it treats
# as the default for the host system and Component_<arch> on any other: an
# Apple silicon Mac builds out/Component_arm64, an x64 Linux host out/Component.
default_output_directory() {
  if [[ "${host_system}" == Darwin ]]; then
    echo "out/Component_arm64"
    return
  fi
  case "$(uname -m)" in
    x86_64 | amd64) echo "out/Component" ;;
    aarch64 | arm64) echo "out/Component_arm64" ;;
    *) echo "out/Component" ;;
  esac
}
# GN ships per host under buildtools/.
gn_binary() {
  if [[ "${host_system}" == Darwin ]]; then
    echo "buildtools/mac/gn"
  else
    echo "buildtools/linux64/gn"
  fi
}
readonly output_directory="${REB_BRAVE_OUTPUT_DIRECTORY:-$(default_output_directory)}"
readonly brave_jobs="${REB_BRAVE_JOBS:-}"
# Every overlay source linked into the browser and every upstream browser source
# the Brave, Chromium and V8 stacks change (not tests, and not the DrumBrake
# interpreter, which Mac builds leave out). The integrated build compiles these in
# foundation-check before the aggregate browser build, so a compile error in
# integration code stops there instead of hours into the full build. A path
# follows the GN target that compiles the file: obj/<dir>/<target>/<name>.o.
readonly probe_objects=(
  "obj/brave/components/reverse_engineering_browser/queue/native_probe_queue.o"
  "obj/brave/components/reverse_engineering_browser/renderer_sink/native_probe_sink.o"
  "obj/brave/components/reverse_engineering_browser/worker_metadata/native_worker_observation.o"
  "obj/brave/components/reverse_engineering_browser/worker_metadata/native_worker_transfer.o"
  "obj/brave/components/reverse_engineering_browser/browser/native_worker_authority.o"
  "obj/brave/components/reverse_engineering_browser/browser/native_worker_transfer_gate.o"
  "obj/brave/components/reverse_engineering_browser/renderer_sink/native_worker_observation_sink.o"
  "obj/brave/components/reverse_engineering_browser/renderer_sink/native_worker_source.o"
  "obj/brave/components/reverse_engineering_browser/renderer_sink/native_worker_source_sink.o"
  "obj/brave/components/reverse_engineering_browser/renderer_sink/native_script_cookie_sink.o"
  "obj/brave/components/reverse_engineering_browser/renderer_sink/native_debugger_observation.o"
  "obj/brave/components/reverse_engineering_browser/renderer_sink/native_request_stack.o"
  "obj/brave/components/reverse_engineering_browser/browser/native_recording_relay.o"
  "obj/brave/components/reverse_engineering_browser/renderer/native_probe_thread_observer.o"
  "obj/brave/components/reverse_engineering_browser/renderer_sink/native_recording_sink.o"
  "obj/brave/components/reverse_engineering_browser/renderer/native_console_agent.o"
  "obj/brave/components/reverse_engineering_browser/renderer/native_console_messages.o"
  "obj/brave/components/reverse_engineering_browser/renderer/native_console_values.o"
  "obj/brave/components/reverse_engineering_browser/renderer/native_console_runtime.o"
  "obj/brave/components/reverse_engineering_browser/renderer/native_console_execution.o"
  "obj/brave/components/reverse_engineering_browser/renderer/native_console_document_start.o"
  "obj/brave/components/reverse_engineering_browser/renderer/native_debugger_pause_agent.o"
  "obj/brave/components/reverse_engineering_browser/renderer/native_debugger_pause_session.o"
  "obj/brave/components/reverse_engineering_browser/renderer/native_debugger_inspector.o"
  "obj/brave/components/reverse_engineering_browser/renderer/native_debugger_values.o"
  "obj/brave/components/reverse_engineering_browser/debugger_pause_protocol/native_debugger_pause_reply.o"
  "obj/brave/components/reverse_engineering_browser/browser/native_console_exchange.o"
  "obj/brave/components/reverse_engineering_browser/browser/native_console_session.o"
  "obj/brave/components/reverse_engineering_browser/browser/native_console_document_start.o"
  "obj/brave/components/reverse_engineering_browser/browser/native_console_io.o"
  "obj/brave/components/reverse_engineering_browser/browser/native_debugger_pause_host.o"
  "obj/brave/components/reverse_engineering_browser/browser/native_debugger_leave.o"
  "obj/brave/components/reverse_engineering_browser/browser/native_factory_scope.o"
  "obj/brave/components/reverse_engineering_browser/browser/native_tab_registry.o"
  "obj/brave/components/reverse_engineering_browser/browser/native_tab_resolver.o"
  "obj/brave/components/reverse_engineering_browser/renderer/native_probe_transport.o"
  "obj/brave/components/reverse_engineering_browser/renderer/native_script_position.o"
  "obj/brave/components/reverse_engineering_browser/body_tee/native_artifact_body_tee.o"
  "obj/brave/components/reverse_engineering_browser/browser/native_artifact_capture_sink.o"
  "obj/brave/components/reverse_engineering_browser/browser/native_artifact_socket_client.o"
  "obj/brave/components/reverse_engineering_browser/browser/native_artifact_stream.o"
  "obj/brave/components/reverse_engineering_browser/browser/native_local_ipc_client.o"
  "obj/brave/components/reverse_engineering_browser/browser/native_network_capture_sink.o"
  "obj/brave/components/reverse_engineering_browser/network_headers_hook/native_network_headers_hook.o"
  "obj/brave/components/reverse_engineering_browser/network_headers_hook/native_navigation_initiator_hook.o"
  "obj/brave/components/reverse_engineering_browser/factory_owner_hook/native_factory_owner_hook.o"
  "obj/brave/components/reverse_engineering_browser/browser/native_probe_host.o"
  "obj/brave/components/reverse_engineering_browser/browser/native_probe_session.o"
  "obj/brave/components/reverse_engineering_browser/browser/native_probe_socket_client.o"
  "obj/brave/components/reverse_engineering_browser/browser/native_request_body_reader.o"
  "obj/brave/components/reverse_engineering_browser/browser/native_response_body_capture.o"
  "obj/brave/browser/core/brave_browser_main_parts.o"
  "obj/brave/browser/core/brave_proxying_url_loader_factory.o"
  "obj/brave/browser/core/brave_content_browser_client.o"
  "obj/brave/browser/core/resource_context_data.o"
  "obj/content/browser/browser/network_service_devtools_observer.o"
  # Content makes its own class from V8's protocol file, which patches change.
  "obj/content/browser/browser/debugger_handler.o"
  "obj/content/browser/browser/render_frame_devtools_agent_host.o"
  "obj/content/browser/browser/render_frame_host_impl.o"
  "obj/content/browser/browser/child_process_security_policy_impl.o"
  "obj/content/browser/browser/embedded_worker_instance.o"
  "obj/content/browser/browser/navigation_request.o"
  "obj/content/browser/browser/navigation_url_loader_impl.o"
  "obj/content/browser/browser/payment_app_installer.o"
  "obj/content/browser/browser/prefetch_url_loader_factory_utils.o"
  "obj/content/browser/browser/service_worker_container_host.o"
  "obj/content/browser/browser/service_worker_devtools_agent_host.o"
  "obj/content/browser/browser/service_worker_register_job.o"
  "obj/content/browser/browser/url_loader_factory_params_helper.o"
  "obj/content/browser/browser/worker_script_fetcher.o"
  "obj/content/renderer/renderer/render_frame_impl.o"
  "obj/content/renderer/renderer/service_worker_subresource_loader.o"
  "obj/third_party/blink/common/common/cloneable_message.o"
  "obj/third_party/blink/common/common/cloneable_message_mojom_traits.o"
  "obj/chrome/renderer/renderer/brave_content_renderer_client.o"
  "obj/third_party/blink/renderer/core/core/html_canvas_element.o"
  "obj/third_party/blink/renderer/core/core/cookie_jar.o"
  "obj/third_party/blink/renderer/modules/cookie_store/cookie_store/cookie_store.o"
  "obj/third_party/blink/renderer/core/core/use_counter_callback.o"
  "obj/third_party/blink/renderer/modules/canvas/canvas/base_rendering_context_2d.o"
  "obj/third_party/blink/renderer/modules/canvas/canvas/canvas_2d_recorder_context.o"
  "obj/third_party/blink/renderer/modules/canvas/canvas/canvas_path.o"
  "obj/third_party/blink/renderer/modules/webgl/webgl/webgl_rendering_context_base.o"
  "obj/third_party/blink/renderer/core/core/v8_initializer.o"
  "obj/third_party/blink/renderer/core/core/v8_script_runner.o"
  "obj/third_party/blink/renderer/core/core/worker_global_scope.o"
  "obj/third_party/blink/renderer/core/core/dedicated_worker.o"
  "obj/third_party/blink/renderer/core/core/dedicated_worker_global_scope.o"
  "obj/third_party/blink/renderer/core/core/dedicated_worker_messaging_proxy.o"
  "obj/third_party/blink/renderer/core/core/worker_thread.o"
  "obj/third_party/blink/renderer/core/core/blink_transferable_message.o"
  "obj/third_party/blink/renderer/core/core/base_fetch_context.o"
  "obj/third_party/blink/renderer/core/core/blink_cloneable_message_mojom_traits.o"
  "obj/third_party/blink/renderer/core/core/dom_timer.o"
  "obj/third_party/blink/renderer/core/core/execution_context_csp_delegate.o"
  "obj/third_party/blink/renderer/core/core/frame_fetch_context.o"
  "obj/third_party/blink/renderer/core/core/html_form_element.o"
  "obj/third_party/blink/renderer/core/core/js_based_event_listener.o"
  "obj/third_party/blink/renderer/core/core/local_dom_window.o"
  "obj/third_party/blink/renderer/core/core/frame_loader.o"
  "obj/third_party/blink/renderer/core/core/local_frame_client_impl.o"
  "obj/third_party/blink/renderer/core/core/location.o"
  "obj/third_party/blink/renderer/core/core/message_port.o"
  "obj/third_party/blink/renderer/core/core_hot/container_node.o"
  "obj/third_party/blink/renderer/core/core_hot/element.o"
  "obj/third_party/blink/renderer/core/exported/exported/web_dev_tools_agent_impl.o"
  "obj/third_party/blink/renderer/core/exported/exported/web_native_debugger.o"
  "obj/third_party/blink/renderer/core/exported/exported/web_node.o"
  "obj/third_party/blink/renderer/core/probe/probe/async_task_context.o"
  "obj/third_party/blink/renderer/core/probe/probe/core_probes.o"
  "obj/third_party/blink/renderer/modules/broadcastchannel/broadcastchannel/broadcast_channel.o"
  "obj/third_party/blink/renderer/bindings/modules/v8/v8/v8_canvas_rendering_context_2d.o"
  "obj/third_party/blink/renderer/bindings/core/v8/v8/v8_element.o"
  "obj/third_party/blink/renderer/bindings/core/v8/v8/v8_performance.o"
  "obj/third_party/blink/renderer/bindings/core/v8/v8/v8_svg_graphics_element.o"
  "obj/third_party/blink/renderer/bindings/core/v8/v8/v8_window.o"
  "obj/third_party/blink/renderer/bindings/modules/v8/v8/v8_gpu.o"
  "obj/third_party/blink/renderer/bindings/modules/v8/v8/v8_gpu_adapter_info.o"
  "obj/third_party/blink/renderer/bindings/modules/v8/v8/v8_gpu_supported_limits.o"
  "obj/third_party/blink/renderer/bindings/modules/v8/v8/v8_html_iframe_element.o"
  "obj/third_party/blink/renderer/bindings/modules/v8/v8/v8_media_recorder.o"
  "obj/third_party/blink/renderer/bindings/modules/v8/v8/v8_media_device_info.o"
  "obj/third_party/blink/renderer/bindings/modules/v8/v8/v8_media_source.o"
  "obj/third_party/blink/renderer/bindings/modules/v8/v8/v8_navigator.o"
  "obj/third_party/blink/renderer/bindings/modules/v8/v8/v8_permissions.o"
  "obj/third_party/blink/renderer/bindings/modules/v8/v8/v8_rtc_peer_connection.o"
  "obj/third_party/blink/renderer/bindings/modules/v8/v8/v8_screen.o"
  "obj/third_party/blink/renderer/bindings/modules/v8/v8/v8_storage.o"
  "obj/third_party/blink/renderer/bindings/modules/v8/v8/v8_speech_synthesis_voice.o"
  "obj/third_party/blink/renderer/bindings/modules/v8/v8/v8_webgl_rendering_context.o"
  "obj/third_party/blink/renderer/platform/loader/loader/resource_request_sender.o"
  "obj/third_party/blink/renderer/platform/loader/loader/background_url_loader.o"
  "obj/third_party/blink/renderer/platform/loader/loader/resource_fetcher.o"
  "obj/third_party/blink/renderer/platform/loader/loader/resource_loader.o"
  "obj/third_party/blink/renderer/platform/loader/loader/sync_load_context.o"
  "obj/third_party/blink/renderer/core/core/classic_script.o"
  "obj/third_party/blink/renderer/core/core/js_event_handler_for_content_attribute.o"
  "obj/third_party/blink/renderer/core/core/script_promise_resolver.o"
  "obj/third_party/blink/renderer/core/core/worker_backing_thread.o"
  "obj/v8/v8_base_without_compiler/api.o"
  "obj/v8/v8_base_without_compiler/isolate.o"
  "obj/v8/v8_base_without_compiler/wasm-js.o"
  "obj/v8/v8_base_without_compiler/builtins-arraybuffer.o"
  "obj/v8/v8_base_without_compiler/bytecode-generator.o"
  "obj/v8/v8_base_without_compiler/code-serializer.o"
  "obj/v8/v8_base_without_compiler/compiler.o"
  "obj/v8/v8_base_without_compiler/debug-interface.o"
  "obj/v8/v8_base_without_compiler/external-reference.o"
  "obj/v8/v8_base_without_compiler/interpreter.o"
  "obj/v8/v8_base_without_compiler/liftoff-compiler.o"
  "obj/v8/v8_base_without_compiler/reb-js-dispatch.o"
  "obj/v8/v8_base_without_compiler/reb-js-invocation.o"
  "obj/v8/v8_base_without_compiler/runtime-debug.o"
  "obj/v8/v8_base_without_compiler/runtime-internal.o"
  "obj/v8/v8_base_without_compiler/runtime-typedarray.o"
  "obj/v8/v8_base_without_compiler/runtime-wasm.o"
  "obj/v8/v8_base_without_compiler/wasm-code-manager.o"
  "obj/v8/v8_base_without_compiler/wasm-engine.o"
  "obj/v8/v8_base_without_compiler/wasm-serialization.o"
  "obj/v8/v8_base_without_compiler/accessors.o"
  "obj/v8/v8_base_without_compiler/baseline-compiler.o"
  "obj/v8/v8_base_without_compiler/builtins-function.o"
  "obj/v8/v8_base_without_compiler/bytecode-array-builder.o"
  "obj/v8/v8_base_without_compiler/context-deserializer.o"
  "obj/v8/v8_base_without_compiler/date.o"
  "obj/v8/v8_base_without_compiler/debug-evaluate.o"
  "obj/v8/v8_base_without_compiler/deserializer.o"
  "obj/v8/v8_base_without_compiler/execution.o"
  "obj/v8/v8_base_without_compiler/factory.o"
  "obj/v8/v8_base_without_compiler/function-compiler.o"
  "obj/v8/v8_base_without_compiler/futex-emulation.o"
  "obj/v8/v8_base_without_compiler/heap.o"
  "obj/v8/v8_base_without_compiler/js-array-buffer.o"
  "obj/v8/v8_base_without_compiler/js-objects.o"
  "obj/v8/v8_base_without_compiler/js-temporal-objects.o"
  "obj/v8/v8_base_without_compiler/js-weak-refs.o"
  "obj/v8/v8_base_without_compiler/maglev-graph-builder.o"
  "obj/v8/v8_base_without_compiler/math-random.o"
  "obj/v8/v8_base_without_compiler/messages.o"
  "obj/v8/v8_base_without_compiler/microtask-queue.o"
  "obj/v8/v8_base_without_compiler/module-compiler.o"
  "obj/v8/v8_base_without_compiler/module-instantiate.o"
  "obj/v8/v8_base_without_compiler/reb-host-inputs.o"
  "obj/v8/v8_base_without_compiler/reb-js-recording.o"
  "obj/v8/v8_base_without_compiler/reb-recorder.o"
  "obj/v8/v8_base_without_compiler/runtime-compiler.o"
  "obj/v8/v8_base_without_compiler/runtime-promise.o"
  "obj/v8/v8_base_without_compiler/source-text-module.o"
  "obj/v8/v8_base_without_compiler/stack-guard.o"
  "obj/v8/v8_base_without_compiler/streaming-decoder.o"
  "obj/v8/v8_base_without_compiler/synthetic-module.o"
  "obj/v8/v8_base_without_compiler/value-serializer.o"
  "obj/v8/v8_base_without_compiler/wasm-external-refs.o"
  "obj/v8/v8_base_without_compiler/wasm-module.o"
  "obj/v8/v8_base_without_compiler/wasm-objects.o"
  "obj/v8/v8_base_without_compiler/wasm-reb-recording.o"
  "obj/v8/src/inspector/inspector/v8-debugger.o"
  "obj/v8/v8_initializers/builtins-date-gen.o"
  "obj/v8/v8_initializers/builtins-typed-array-gen.o"
  "obj/v8/v8_initializers/builtins-wasm-gen.o"
  "obj/v8/v8_initializers/code-stub-assembler.o"
  "obj/v8/v8_compiler/bytecode-graph-builder.o"
  "obj/v8/v8_initializers/builtins-microtask-queue-gen.o"
  "obj/v8/v8_initializers/interpreter-assembler.o"
  "obj/v8/v8_initializers/interpreter-generator.o"
  "obj/v8/v8_initializers/setup-builtins-internal.o"
  "obj/v8/torque_generated_definitions/math-tq.o"
  "obj/v8/torque_generated_initializers/math-tq-csa.o"
  "obj/brave/components/reverse_engineering_browser/browser/native_network_capture_answers.o"
  "obj/brave/components/reverse_engineering_browser/browser/native_network_capture_blocked.o"
  "obj/brave/components/reverse_engineering_browser/browser/native_network_capture_preflights.o"
  "obj/brave/components/reverse_engineering_browser/browser/native_websocket_capture.o"
  "obj/brave/components/reverse_engineering_browser/browser/native_websocket_connection.o"
  "obj/brave/components/reverse_engineering_browser/browser/native_websocket_relay.o"
  "obj/brave/components/reverse_engineering_browser/network_headers_hook/native_websocket_hook.o"
  "obj/brave/components/reverse_engineering_browser/network_headers_hook/native_page_close_hook.o"
  "obj/brave/components/reverse_engineering_browser/proxy_partition_adapter/native_proxy_partition_adapter.o"
  "obj/brave/components/reverse_engineering_browser/proxy_policy/native_proxy_policy.o"
  "obj/brave/components/reverse_engineering_browser/renderer_sink/native_service_worker_answer.o"
  "obj/brave/browser/core/brave_browser_process_impl.o"
  "obj/brave/browser/core/brave_proxying_web_socket.o"
  "obj/brave/components/cosmetic_filters/renderer/renderer/cosmetic_filters_js_handler.o"
  "obj/chrome/browser/lifetime/impl/application_lifetime_desktop.o"
  "obj/chrome/browser/ui/startup/impl/startup_browser_creator_impl.o"
  "obj/components/streaming_client/streaming_client/streaming_websocket_client.o"
  "obj/content/browser/browser/gpu_process_host.o"
  "obj/content/browser/browser/peer_connection_tracker_host.o"
  "obj/content/browser/browser/render_process_host_impl.o"
  "obj/content/browser/browser/service_worker_host.o"
  "obj/content/browser/browser/websocket_connector_impl.o"
  "obj/content/browser/browser/web_transport_connector_impl.o"
  "obj/device/fido/fido/fido_tunnel_device.o"
  "obj/device/fido/cablev2_authenticator/v2_authenticator.o"
  "obj/device/fido/fido/enclave_websocket_client.o"
  "obj/net/net/http_cache_transaction.o"
  "obj/net/net/websocket_channel.o"
  "obj/net/net/websocket_deflate_stream.o"
  "obj/services/network/network_service/network_context.o"
  "obj/services/network/network_service/network_service_network_delegate.o"
  "obj/services/network/network_service/url_loader.o"
  "obj/services/network/network_service/websocket.o"
  "obj/services/network/network_service/websocket_factory.o"
  "obj/third_party/blink/renderer/core/core/fetch_manager.o"
  "obj/third_party/blink/renderer/core/core/html_plugin_element.o"
  "obj/third_party/blink/renderer/core/core/html_media_element.o"
  "obj/third_party/blink/renderer/core/core_hot/html_document_parser.o"
  "obj/third_party/blink/renderer/core/core/html_track_element.o"
  "obj/third_party/blink/renderer/core/core/ping_loader.o"
  "obj/third_party/blink/renderer/core/core/abstract_worker.o"
  "obj/third_party/blink/renderer/core/core/worker_classic_script_loader.o"
  "obj/third_party/blink/renderer/core/core/xml_document_parser.o"
  "obj/third_party/blink/renderer/modules/eventsource/eventsource/event_source.o"
  "obj/third_party/blink/renderer/modules/service_worker/service_worker/service_worker_container.o"
  "obj/third_party/blink/renderer/modules/websockets/websockets/dom_websocket.o"
  "obj/third_party/blink/renderer/modules/websockets/websockets/websocket_channel_impl.o"
  "obj/third_party/blink/renderer/modules/websockets/websockets/websocket_common.o"
  "obj/third_party/blink/renderer/modules/websockets/websockets/websocket_stream.o"
  "obj/third_party/blink/renderer/platform/loader/loader/resource_load_scheduler.o"
  "obj/v8/v8_base_without_compiler/debug-property-iterator.o"
  "obj/v8/v8_base_without_compiler/debug.o"
  "obj/v8/v8_base_without_compiler/builtins-typed-array.o"
  "obj/v8/v8_base_without_compiler/reb-call-places.o"
  "obj/v8/v8_base_without_compiler/reb-memory-request.o"
  "obj/v8/v8_base_without_compiler/reb-page-variables.o"
  "obj/v8/v8_base_without_compiler/regexp.o"
  "obj/v8/src/inspector/inspector/injected-script.o"
  "obj/v8/src/inspector/inspector/string-util.o"
  "obj/v8/src/inspector/inspector/v8-debugger-agent-impl.o"
  "obj/v8/src/inspector/inspector/v8-inspector-impl.o"
  "obj/v8/src/inspector/inspector/v8-inspector-session-impl.o"
  "obj/v8/src/inspector/inspector/v8-runtime-agent-impl.o"
  "obj/v8/src/inspector/inspector/value-mirror.o"
  "obj/v8/v8_base_without_compiler/reb-wasm-dispatch-skip.o"
  "obj/v8/v8_base_without_compiler/wasm-debug.o"
)
readonly web_audio_objects=(
  "obj/third_party/blink/renderer/modules/webaudio/webaudio/audio_buffer.o"
  "obj/third_party/blink/renderer/modules/webaudio/webaudio/audio_node.o"
  "obj/third_party/blink/renderer/modules/webaudio/webaudio/audio_scheduled_source_node.o"
  "obj/third_party/blink/renderer/modules/webaudio/webaudio/base_audio_context.o"
  "obj/third_party/blink/renderer/modules/webaudio/webaudio/offline_audio_context.o"
  "obj/third_party/blink/renderer/modules/webaudio/webaudio/analyser_node.o"
)

usage() {
  echo "Usage: $0 <doctor|gen|probe-check|foundation-check|build|start> [arguments...]"
}

configure_xcode() {
  # Linux builds with the Clang and sysroot Chromium downloads; there is no
  # host toolchain to select.
  if [[ "${host_system}" != Darwin ]]; then
    return
  fi
  if [[ -z "${DEVELOPER_DIR:-}" ]] &&
     [[ -d /Applications/Xcode.app/Contents/Developer ]]; then
    export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
  fi

  if ! xcodebuild -version >/dev/null 2>&1; then
    echo "Full Xcode is required. Install it at /Applications/Xcode.app or set DEVELOPER_DIR." >&2
    exit 1
  fi
  if ! xcodebuild -license check >/dev/null 2>&1; then
    echo "The Xcode license has not been accepted." >&2
    exit 1
  fi
}

configure_node() {
  local node_version
  local node_major
  local node_minor
  local candidate
  local candidates=()

  if [[ -n "${REB_NODE_DIRECTORY:-}" ]]; then
    candidates+=("${REB_NODE_DIRECTORY}/bin")
  fi
  candidates+=(/opt/homebrew/opt/node@24/bin /usr/local/opt/node@24/bin)

  node_version="$(node -p 'process.versions.node' 2>/dev/null || true)"
  IFS=. read -r node_major node_minor _ <<< "${node_version}"
  if [[ "${node_major:-}" == 24 && "${node_minor:-0}" =~ ^[0-9]+$ &&
        "${node_minor}" -ge 16 ]]; then
    return
  fi

  for candidate in "${candidates[@]}"; do
    if [[ -x "${candidate}/node" && -x "${candidate}/npm" ]]; then
      export PATH="${candidate}:${PATH}"
      node_version="$(node -p 'process.versions.node')"
      IFS=. read -r node_major node_minor _ <<< "${node_version}"
      if [[ "${node_major}" == 24 && "${node_minor}" =~ ^[0-9]+$ &&
            "${node_minor}" -ge 16 ]]; then
        return
      fi
    fi
  done

  echo "Brave needs Node.js >=24.16.0; this checkout pins it to the 24 line. Set REB_NODE_DIRECTORY or install node@24." >&2
  exit 1
}

configure_brave_python() {
  local candidate
  local candidates=()
  shopt -s nullglob
  candidates=(
    "${brave_directory}"/vendor/depot_tools/bootstrap-*_bin/python3/bin
  )
  shopt -u nullglob

  for candidate in "${candidates[@]}"; do
    if [[ -x "${candidate}/python3" ]]; then
      export PATH="${candidate}:${brave_directory}/vendor/depot_tools:${PATH}"
      export PYTHONPATH="${brave_directory}/script${PYTHONPATH:+:${PYTHONPATH}}"
      return
    fi
  done

  echo "Brave's bundled Python is missing. Run ./scripts/bootstrap-brave.sh --init first." >&2
  exit 1
}

touch_brave_overrides() {
  local override_path
  local relative_path
  local siso_config="${chromium_directory}/build/config/siso/brave_siso_config.star"
  local redirect_config_is_newer=0
  while IFS= read -r -d '' override_path; do
    relative_path="${override_path#chromium_src/}"
    if [[ -f "${chromium_directory}/${relative_path}" &&
          -f "${siso_config}" &&
          "${siso_config}" -nt "${chromium_directory}/${relative_path}" ]]; then
      redirect_config_is_newer=1
      break
    fi
  done < <(git -C "${brave_directory}" ls-files -z --cached --others --exclude-standard -- chromium_src)

  if ((redirect_config_is_newer == 1)); then
    echo "Siso redirect config changed; refreshing Brave override timestamps."
    force_touch_brave_overrides
    return
  fi

  while IFS= read -r -d '' override_path; do
    relative_path="${override_path#chromium_src/}"
    if [[ -f "${brave_directory}/${override_path}" ]] &&
       { [[ ! -f "${chromium_directory}/${relative_path}" ]] ||
         [[ "${brave_directory}/${override_path}" -nt "${chromium_directory}/${relative_path}" ]]; }; then
      (
        cd "${brave_directory}"
        node --input-type=module -e \
          "import util from './build/commands/lib/util.ts'; util.touchOverriddenFiles()"
      )
      return
    fi
  done < <(git -C "${brave_directory}" ls-files -z --cached --others --exclude-standard -- chromium_src)

  echo "Brave override targets are current."
}

force_touch_brave_overrides() {
  local override_path
  local relative_path
  (
    cd "${brave_directory}"
    node --input-type=module -e \
      "import util from './build/commands/lib/util.ts'; util.touchOverriddenFiles()"

    # Brave's helper only touches Chromium sources when the override mtime is
    # newer. A newly enabled Siso redirect can otherwise leave an older object
    # built from the Chromium source, so make the redirected source inputs
    # newer once after the redirect configuration changes.
    while IFS= read -r -d '' override_path; do
      relative_path="${override_path#chromium_src/}"
      if [[ -f "${chromium_directory}/${relative_path}" ]]; then
        touch "${chromium_directory}/${relative_path}"
      fi
    done < <(find chromium_src -type f -print0)
  )
}

run_pnpm() {
  if command -v corepack >/dev/null 2>&1; then
    corepack pnpm "$@"
  elif command -v pnpm >/dev/null 2>&1; then
    pnpm "$@"
  else
    echo "Corepack or pnpm is required." >&2
    exit 1
  fi
}

# The sync below takes, or reuses, the Brave source lock. Compilers and the
# cache daemons they start must not inherit a caller's lock descriptor, or the
# lock would outlive the integrated build that took it.
release_inherited_source_lock() {
  local descriptor="${REB_BRAVE_SOURCE_LOCK_FD:-}"
  if [[ -z "${descriptor}" ]]; then
    return
  fi
  if [[ ! "${descriptor}" =~ ^[0-9]+$ ]]; then
    echo "REB_BRAVE_SOURCE_LOCK_FD must name an open descriptor." >&2
    exit 2
  fi
  eval "exec ${descriptor}<&-"
  unset REB_BRAVE_SOURCE_LOCK_FD
}

generated_probe_present() {
  local generated_file="$1"
  local operation="$2"
  awk -v operation="\"${operation}\"" '
    index($0, "NativeProbeSink::Get().Record") && index($0, operation) {
      found = 1
    }
    END { exit found ? 0 : 1 }
  ' "${generated_file}"
}

if (($# == 0)); then
  usage >&2
  exit 2
fi

readonly command_name="$1"
shift

if [[ ! -d "${brave_directory}" ]]; then
  echo "Brave checkout is missing: ${brave_directory}" >&2
  echo "Run ./scripts/bootstrap-brave.sh first." >&2
  exit 1
fi

configure_xcode
configure_node

case "${command_name}" in
  doctor)
    if [[ "${host_system}" == Darwin ]]; then
      echo "Developer directory: ${DEVELOPER_DIR:-$(xcode-select -p)}"
      xcodebuild -version
    else
      echo "Host: ${host_system} $(uname -m); output ${output_directory}"
    fi
    if command -v node >/dev/null 2>&1; then
      echo "Node.js: $(node --version)"
    fi
    run_pnpm --version
    depot_tools_pin="$(tr -d '[:space:]' < "${repository_root}/browser/config/depot_tools.rev")"
    if [[ -d "${brave_directory}/vendor/depot_tools/.git" ]]; then
      depot_tools_head="$(git -C "${brave_directory}/vendor/depot_tools" rev-parse HEAD)"
      echo "depot_tools: ${depot_tools_head}"
      if [[ "${depot_tools_head}" != "${depot_tools_pin}" ]]; then
        echo "depot_tools does not match browser/config/depot_tools.rev (${depot_tools_pin})." >&2
        echo "Initialize a fresh pinned worktree with ./scripts/bootstrap-brave.sh --init." >&2
        exit 1
      fi
    else
      echo "depot_tools: not installed yet (pin ${depot_tools_pin})"
    fi
    ;;
  gen)
    "${repository_root}/scripts/sync-browser-integration.sh"
    release_inherited_source_lock
    configure_brave_python
    touch_brave_overrides
    (
      cd "${chromium_directory}"
      "$(gn_binary)" gen "${output_directory}"
    )
    ;;
  probe-check|foundation-check)
    "${repository_root}/scripts/sync-browser-integration.sh"
    release_inherited_source_lock
    configure_brave_python
    touch_brave_overrides
    (
      cd "${chromium_directory}"
      "$(gn_binary)" gen "${output_directory}"
      autoninja_arguments=(-C "${output_directory}")
      if [[ -n "${brave_jobs}" ]]; then
        if [[ ! "${brave_jobs}" =~ ^[1-9][0-9]*$ ]]; then
          echo "REB_BRAVE_JOBS must be a positive integer." >&2
          exit 2
        fi
        autoninja_arguments+=("-j${brave_jobs}")
      fi
      autoninja "${autoninja_arguments[@]}" "${probe_objects[@]}" \
        "${web_audio_objects[@]}"
      if [[ "${command_name}" == foundation-check ]]; then
        # These preparation-only targets are intentionally outside :browser.
        # A successful full browser build would otherwise never compile them.
        autoninja "${autoninja_arguments[@]}" \
          brave/components/reverse_engineering_browser:proxy_partition_adapter_unittests
        "${output_directory}/proxy_partition_adapter_unittests"
      fi
      generated_bindings="${output_directory}/gen/third_party/blink/renderer/bindings/modules/v8"
      generated_core_bindings="${output_directory}/gen/third_party/blink/renderer/bindings/core/v8"
      declare -a generated_probe_expectations=(
        "v8_gpu_adapter_info.cc:GPUAdapterInfo.vendor"
        "v8_gpu_supported_limits.cc:GPUSupportedLimits.maxTextureDimension2D"
        "v8_html_iframe_element.cc:HTMLIFrameElement.contentWindow"
        "v8_media_device_info.cc:MediaDeviceInfo.deviceId"
        "v8_navigator.cc:Navigator.userAgent"
        "v8_permissions.cc:Permissions.query"
        "v8_rtc_peer_connection.cc:RTCPeerConnection.getStats"
        "v8_screen.cc:Screen.width"
        "v8_storage.cc:Storage.getItem"
        "v8_speech_synthesis_voice.cc:SpeechSynthesisVoice.voiceURI"
        "v8_webgl_rendering_context.cc:WebGLRenderingContext.getSupportedExtensions"
        "v8_window.cc:Window.devicePixelRatio"
      )
      for expectation in "${generated_probe_expectations[@]}"; do
        generated_file="${expectation%%:*}"
        operation="${expectation#*:}"
        if ! generated_probe_present "${generated_bindings}/${generated_file}" "${operation}"; then
          echo "Generated fingerprint probe is missing: ${operation}" >&2
          exit 1
        fi
      done
      declare -a generated_core_probe_expectations=(
        "v8_element.cc:Element.getBoundingClientRect"
        "v8_performance.cc:Performance.now"
        "v8_svg_graphics_element.cc:SVGGraphicsElement.getBBox"
      )
      for expectation in "${generated_core_probe_expectations[@]}"; do
        generated_file="${expectation%%:*}"
        operation="${expectation#*:}"
        if ! generated_probe_present "${generated_core_bindings}/${generated_file}" "${operation}"; then
          echo "Generated fingerprint probe is missing: ${operation}" >&2
          exit 1
        fi
      done
      declare -a excluded_core_probe_expectations=(
        "v8_document.cc:Document.createElement"
        "v8_element.cc:Element.classList"
        "v8_html_element.cc:HTMLElement.style"
        "v8_window.cc:Window.performance"
      )
      for expectation in "${excluded_core_probe_expectations[@]}"; do
        generated_file="${expectation%%:*}"
        operation="${expectation#*:}"
        if generated_probe_present "${generated_core_bindings}/${generated_file}" "${operation}"; then
          echo "Routine DOM operation was incorrectly generated as a fingerprint probe: ${operation}" >&2
          exit 1
        fi
      done
      if ! generated_probe_present "${generated_bindings}/v8_gpu.cc" 'GPU.requestAdapter'; then
        echo "Generated fingerprint probe is missing: GPU.requestAdapter" >&2
        exit 1
      fi
      if ! grep -Fq 'kRebMathAcos' "${chromium_directory}/v8/src/builtins/math.tq"; then
        echo "V8 Math fingerprint probes are missing." >&2
        exit 1
      fi
    )
    ;;
  build|start)
    (
      cd "${brave_directory}"
      run_pnpm run "${command_name}" "$@"
    )
    ;;
  *)
    echo "Unknown command: ${command_name}" >&2
    usage >&2
    exit 2
    ;;
esac
