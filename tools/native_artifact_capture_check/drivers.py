"""Compile the native capture and transport drivers against the Chromium stand-ins."""

from __future__ import annotations

import os
from pathlib import Path
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[2]


OVERLAY = ROOT / "browser/integration/brave/overlay"


HEADERS = (
    "base/containers/span.h",
    "base/thread_annotations.h",
    "base/no_destructor.h",
    "base/location.h",
    "base/task/sequenced_task_runner.h",
    "base/task/bind_post_task.h",
    "base/files/file_path.h",
    "base/functional/bind.h",
    "base/process/process_handle.h",
    "base/threading/platform_thread.h",
    "base/time/time.h",
    "base/numerics/safe_conversions.h",
    "content/public/browser/browser_context.h",
    "net/http/http_response_headers.h",
    "net/url_request/redirect_info.h",
    "services/network/public/cpp/resource_request.h",
    "services/network/public/cpp/url_loader_completion_status.h",
    "services/network/public/mojom/url_response_head.mojom.h",
    "mojo/public/cpp/base/big_buffer.h",
    "mojo/public/cpp/system/data_pipe.h",
    "mojo/public/cpp/system/data_pipe_drainer.h",
    "url/gurl.h",
    "url/origin.h",
    "net/http/http_request_headers.h",
    "services/network/public/cpp/data_element.h",
    "services/network/public/cpp/resource_request_body.h",
    "base/component_export.h",
    "base/synchronization/lock.h",
    "services/network/public/mojom/http_raw_headers.mojom.h",
    "net/cookies/canonical_cookie.h",
    "net/cookies/cookie_access_result.h",
    "net/cookies/cookie_constants.h",
    "net/cookies/cookie_inclusion_status.h",
    "net/cookies/cookie_partition_key.h",
    "base/strings/string_util.h",
    "net/base/net_errors.h",
    "net/http/http_util.h",
    "services/network/public/cpp/cors/cors.h",
    "services/network/public/mojom/devtools_observer.mojom.h",
    "services/network/public/mojom/fetch_api.mojom.h",
    "brave/components/reverse_engineering_browser/browser/native_artifact_socket_client.h",
    "brave/components/reverse_engineering_browser/common/native_artifact_body_tee.h",
    "brave/components/reverse_engineering_browser/browser/native_request_body_reader.h",
    "brave/components/reverse_engineering_browser/browser/native_probe_session.h",
    "brave/components/reverse_engineering_browser/browser/native_recording_relay.h",
    "brave/components/reverse_engineering_browser/common/native_probe_transport.mojom.h",
    "base/functional/callback.h",
    "base/functional/callback_helpers.h",
    "brave/components/reverse_engineering_browser/common/native_wasm_guest_adapter.h",
    "base/memory/raw_ref.h",
    "base/memory/scoped_refptr.h",
    "base/task/thread_pool.h",
    "base/memory/weak_ptr.h",
    "base/memory/shared_memory_mapping.h",
    "base/memory/unsafe_shared_memory_region.h",
    "content/public/browser/child_process_security_policy.h",
    "content/public/browser/render_frame_host.h",
    "content/public/browser/render_process_host.h",
    "content/public/browser/web_contents.h",
    "content/public/browser/weak_document_ptr.h",
    "mojo/public/cpp/bindings/associated_remote.h",
    "mojo/public/cpp/bindings/pending_associated_remote.h",
    "mojo/public/cpp/bindings/pending_receiver.h",
    "mojo/public/cpp/bindings/receiver.h",
)


# Of the WebSocket relay, on top of the ones above.
WEBSOCKET_HEADERS = (
    "base/check_op.h",
    "base/memory/stack_allocated.h",
    "base/strings/string_number_conversions.h",
    "base/strings/string_util.h",
    "base/timer/timer.h",
    "mojo/public/cpp/bindings/pending_remote.h",
    "mojo/public/cpp/bindings/remote.h",
    "mojo/public/cpp/system/simple_watcher.h",
    "net/base/ip_endpoint.h",
    "net/base/net_errors.h",
    "net/websockets/websocket_errors.h",
    "services/network/public/mojom/websocket.mojom-forward.h",
    "services/network/public/mojom/websocket.mojom.h",
    "services/network/public/mojom/websocket_observer.mojom-forward.h",
    "services/network/public/mojom/websocket_observer.mojom.h",
    "url/origin.h",
)


TRANSPORT_HEADERS = (
    "build/build_config.h",
    "base/command_line.h",
    "base/component_export.h",
    "base/containers/span.h",
    "base/files/file_path.h",
    "base/files/file_util.h",
    "base/functional/bind.h",
    "base/logging.h",
    "base/memory/scoped_refptr.h",
    "base/no_destructor.h",
    "base/process/process_handle.h",
    "base/strings/string_number_conversions.h",
    "base/synchronization/condition_variable.h",
    "base/synchronization/lock.h",
    "base/synchronization/waitable_event.h",
    "base/task/sequenced_task_runner.h",
    "base/task/thread_pool.h",
    "base/thread_annotations.h",
    "base/threading/platform_thread.h",
    "base/threading/thread.h",
    "base/time/time.h",
    "brave/components/reverse_engineering_browser/browser/native_artifact_capture_sink.h",
    "brave/components/reverse_engineering_browser/browser/native_network_capture_sink.h",
    "brave/components/reverse_engineering_browser/browser/native_probe_session.h",
)


def run(*command: str, **kwargs) -> None:
    subprocess.run(command, check=True, **kwargs)


def compiler_flags() -> list[str]:
    flags = [
        "-std=c++20",
        "-O2",
        "-g",
        "-pthread",
        "-Wall",
        "-Wextra",
        "-Wpedantic",
        "-Wconversion",
        "-Wsign-conversion",
        "-Wshadow",
        "-Werror",
    ]
    if sanitizer := os.environ.get("REB_PROBE_TEST_SANITIZERS"):
        flags.extend(["-O1", f"-fsanitize={sanitizer}", "-fno-omit-frame-pointer"])
    return flags


def compile_driver(build: Path) -> Path:
    include = build / "include"
    include.mkdir()
    (include / "brave").symlink_to(OVERLAY, target_is_directory=True)
    stubs = build / "stubs"
    for headers, stand_in in (
        (HEADERS, "chromium_stubs.h"),
        (WEBSOCKET_HEADERS, "websocket_mojo_stubs.h"),
    ):
        for header in headers:
            path = stubs / header
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(f'#include "{stand_in}"\n', encoding="utf-8")
    fixture = ROOT / "tools/native-artifact-capture"
    sources = OVERLAY / "components/reverse_engineering_browser"
    binary = build / "native-artifact-capture"
    run(
        os.environ.get("CXX", "c++"),
        *compiler_flags(),
        f"-I{fixture}",
        f"-I{stubs}",
        f"-I{ROOT / 'tools/native-test-support'}",
        f"-I{include}",
        f"-I{ROOT / 'include'}",
        # The adapter includes native_artifact_stream.h after the base types
        # it needs, so every unit reads it first, even the stream's own.
        "-include",
        str(fixture / "chromium_stubs.h"),
        str(fixture / "main.cc"),
        str(sources / "browser/native_network_capture_sink.cc"),
        str(sources / "browser/native_network_capture_answers.cc"),
        str(sources / "browser/native_network_capture_blocked.cc"),
        str(sources / "browser/native_network_capture_preflights.cc"),
        str(sources / "common/native_network_headers_hook.cc"),
        str(sources / "common/native_navigation_initiator_hook.cc"),
        str(sources / "common/native_websocket_hook.cc"),
        str(sources / "browser/native_artifact_capture_sink.cc"),
        str(sources / "browser/native_artifact_stream.cc"),
        str(sources / "browser/native_response_body_capture.cc"),
        str(sources / "browser/native_websocket_capture.cc"),
        str(sources / "browser/native_websocket_connection.cc"),
        str(sources / "browser/native_websocket_pump.cc"),
        str(sources / "browser/native_websocket_relay.cc"),
        str(sources / "browser/native_probe_host.cc"),
        str(sources / "browser/native_tab_resolver.cc"),
        str(sources / "common/native_probe_queue.cc"),
        str(ROOT / "src/evidence/artifact.cpp"),
        str(ROOT / "src/evidence/artifact_manifest.cpp"),
        str(ROOT / "src/evidence/artifact_store.cpp"),
        str(ROOT / "src/evidence/artifact_stream.cpp"),
        str(ROOT / "src/capture/event.cpp"),
        "-o",
        str(binary),
    )
    return binary


def check_transport(receiver: str) -> None:
    """Production browser socket writers against the production receiver."""
    # A short root keeps every socket path inside sockaddr_un.
    with tempfile.TemporaryDirectory(prefix="reb-at-", dir="/tmp") as temporary:
        build = Path(temporary)
        include = build / "include"
        include.mkdir()
        (include / "brave").symlink_to(OVERLAY, target_is_directory=True)
        stubs = build / "stubs"
        for header in TRANSPORT_HEADERS:
            path = stubs / header
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text('#include "chromium_stubs.h"\n', encoding="utf-8")
        fixture = ROOT / "tools/native-artifact-transport"
        sources = OVERLAY / "components/reverse_engineering_browser"
        binary = build / "native-artifact-transport"
        run(
            os.environ.get("CXX", "c++"),
            *compiler_flags(),
            f"-I{fixture}",
            f"-I{stubs}",
            f"-I{ROOT / 'tools/native-test-support'}",
            f"-I{include}",
            f"-I{ROOT / 'include'}",
            str(fixture / "main.cc"),
            str(sources / "browser/native_artifact_socket_client.cc"),
            str(sources / "browser/native_probe_socket_client.cc"),
            str(sources / "browser/native_local_ipc_client.cc"),
            str(sources / "common/native_factory_owner_hook.cc"),
            str(sources / "common/native_probe_queue.cc"),
            str(ROOT / "src/capture/event.cpp"),
            "-o",
            str(binary),
        )
        # The broker writer is single-use per process: the default scenario
        # runs the receiver and artifact checks and one whole capture, and each
        # of these ends or flushes the writer in a process of its own.
        for scenario in (
            "all",
            "lost-broker",
            "lost-broker-bounded",
            "lost-broker-spill-taken",
            "lost-broker-after-gap",
            "quit-flush",
            "quit-bounded",
            "quit-stalled",
            "quit-without-capture",
        ):
            root = build / f"run-{scenario}"
            root.mkdir()
            run(str(binary), receiver, str(root), scenario, timeout=120)
