#include "artifact_internal.hpp"

#include <fcntl.h>
#include <unistd.h>

#include <algorithm>
#include <array>
#include <charconv>
#include <cstddef>
#include <cstdint>
#include <string_view>
#include <system_error>

#include "reb/artifact.hpp"

namespace reb {
namespace artifact_detail {
namespace {

bool ConsumePrefix(const std::string_view text,
                   std::size_t& position,
                   const std::string_view prefix) noexcept {
  if (!text.substr(position).starts_with(prefix)) {
    return false;
  }
  position += prefix.size();
  return true;
}

bool ParseUnsignedField(const std::string_view line,
                        std::size_t& position,
                        const std::string_view suffix,
                        std::uint64_t& value) noexcept {
  const std::size_t end = line.find(suffix, position);
  if (end == std::string_view::npos) {
    return false;
  }
  const std::string_view encoded = line.substr(position, end - position);
  const auto parsed = std::from_chars(encoded.data(), encoded.data() + encoded.size(), value);
  position = end + suffix.size();
  return parsed.ec == std::errc{} && parsed.ptr == encoded.data() + encoded.size() &&
         !encoded.empty();
}

bool IsLowercaseHex(const char value) noexcept {
  return (value >= '0' && value <= '9') || (value >= 'a' && value <= 'f');
}

bool SkipJsonString(const std::string_view line, std::size_t& position) noexcept {
  while (position < line.size()) {
    const unsigned char character = static_cast<unsigned char>(line[position++]);
    if (character == '"') {
      return true;
    }
    if (character < 0x20U) {
      return false;
    }
    if (character != '\\') {
      continue;
    }
    if (position >= line.size()) {
      return false;
    }
    const char escape = line[position++];
    if (escape == 'u') {
      if (position + 4 > line.size() ||
          !std::all_of(line.begin() + static_cast<std::ptrdiff_t>(position),
                       line.begin() + static_cast<std::ptrdiff_t>(position + 4), IsLowercaseHex)) {
        return false;
      }
      position += 4;
    } else if (std::string_view("\"\\/bfnrt").find(escape) == std::string_view::npos) {
      return false;
    }
  }
  return false;
}

}  // namespace

bool ParseManifestRecord(const std::string_view line,
                         std::uint64_t& artifact_id,
                         std::uint64_t& session_id) {
  std::size_t position = 0;
  std::uint64_t ignored = 0;
  std::uint64_t frame_id = 0, parent_artifact_id = 0, creator_event_id = 0;
  std::uint64_t execution_context_id = 0;
  std::string_view capture_origin;
  if (!ConsumePrefix(line, position, "{\"protocol_version\":1,\"artifact_id\":\"") ||
      !ParseUnsignedField(line, position, "\",\"session_id\":\"", artifact_id) ||
      artifact_id == 0 ||
      !ParseUnsignedField(line, position, "\",\"navigation_id\":\"", session_id) ||
      session_id == 0 || !ParseUnsignedField(line, position, "\",\"frame_id\":\"", ignored) ||
      !ParseUnsignedField(line, position, "\",\"parent_artifact_id\":\"", frame_id) ||
      !ParseUnsignedField(line, position, "\",\"creator_event_id\":\"", parent_artifact_id) ||
      !ParseUnsignedField(line, position, "\"", creator_event_id)) {
    return false;
  }

  if (ConsumePrefix(line, position, ",\"execution_context_id\":\"")) {
    if (!ParseUnsignedField(line, position, "\",\"capture_origin\":\"", execution_context_id)) {
      return false;
    }
    const std::size_t origin_end = line.find("\",\"kind\":\"", position);
    if (origin_end == std::string_view::npos) {
      return false;
    }
    capture_origin = line.substr(position, origin_end - position);
    if (capture_origin != "unknown" && capture_origin != "network_response" &&
        capture_origin != "dynamic_javascript" && capture_origin != "webassembly_compile" &&
        capture_origin != "webassembly_module" && capture_origin != "webassembly_instantiate" &&
        capture_origin != "canvas_to_data_url" && capture_origin != "runtime_typed_array" &&
        capture_origin != "runtime_allocating_script" && capture_origin != "native_wasm_guest" &&
        capture_origin != "network_request" && capture_origin != "request_stack" &&
        capture_origin != "stack_script" && capture_origin != "compiled_script" &&
        capture_origin != "webassembly_streaming" &&
        capture_origin != "webassembly_embedder_compile" &&
        capture_origin != "webassembly_imported" && capture_origin != "webassembly_deserialized" &&
        capture_origin != "webassembly_validate" && capture_origin != "shields_injected" &&
        capture_origin != "websocket") {
      return false;
    }
    position = origin_end + std::string_view("\",\"kind\":\"").size();
  } else if (!ConsumePrefix(line, position, ",\"kind\":\"")) {
    return false;
  }

  const std::size_t kind_end = line.find("\",\"url\":\"", position);
  if (kind_end == std::string_view::npos) {
    return false;
  }
  const std::string_view kind = line.substr(position, kind_end - position);
  if (kind != "javascript" && kind != "wasm" && kind != "source_map" && kind != "response_body" &&
      kind != "canvas_data_url" && kind != "bytecode_buffer" && kind != "wasm_guest_adapter" &&
      kind != "request_body" && kind != "request_target" && kind != "request_headers" &&
      kind != "response_headers" && kind != "cookie_list" && kind != "stack" &&
      kind != "wasm_error" && kind != "websocket_messages") {
    return false;
  }
  // Request content and header blocks are created by one browser network record
  // and have no renderer execution context.
  const bool network_request = kind == "request_body" || kind == "request_target" ||
                               kind == "request_headers" || kind == "response_headers" ||
                               kind == "cookie_list";
  if (network_request != (capture_origin == "network_request") ||
      (capture_origin == "network_request" && (execution_context_id != 0 || !creator_event_id))) {
    return false;
  }
  // A log of WebSocket messages is the browser's too.
  const bool websocket = kind == "websocket_messages";
  if (websocket != (capture_origin == "websocket") ||
      (websocket && (execution_context_id != 0 || !creator_event_id))) {
    return false;
  }
  // The origins that IsValidArtifactHeader takes without a context: a record it
  // let in must be readable again. A canvas readback names its record alone.
  if ((!capture_origin.empty() && capture_origin != "unknown" &&
       capture_origin != "network_response" && capture_origin != "network_request" &&
       capture_origin != "canvas_to_data_url" && !websocket && execution_context_id == 0) ||
      ((capture_origin == "dynamic_javascript" || capture_origin == "runtime_allocating_script" ||
        capture_origin == "stack_script" || capture_origin == "compiled_script" ||
        capture_origin == "shields_injected") &&
       kind != "javascript") ||
      ((kind == "stack") != (capture_origin == "request_stack")) ||
      ((capture_origin == "request_stack" || capture_origin == "stack_script") &&
       !creator_event_id) ||
      (capture_origin.starts_with("webassembly_") && kind != "wasm" && kind != "wasm_error") ||
      (kind == "wasm_error" &&
       (!capture_origin.starts_with("webassembly_") || !creator_event_id)) ||
      (capture_origin == "canvas_to_data_url" && kind != "canvas_data_url") ||
      (capture_origin == "runtime_typed_array" && kind != "bytecode_buffer") ||
      (capture_origin == "native_wasm_guest" && kind != "bytecode_buffer" &&
       kind != "wasm_guest_adapter")) {
    return false;
  }
  if ((kind == "wasm_guest_adapter" && capture_origin != "native_wasm_guest") ||
      (capture_origin == "native_wasm_guest" &&
       (!frame_id || !parent_artifact_id || !creator_event_id)))
    return false;
  position = kind_end + std::string_view("\",\"url\":\"").size();
  if (!SkipJsonString(line, position) || !ConsumePrefix(line, position, ",\"mime_type\":\"") ||
      !SkipJsonString(line, position) || !ConsumePrefix(line, position, ",\"byte_size\":")) {
    return false;
  }
  std::uint64_t byte_size = 0;
  if (!ParseUnsignedField(line, position, ",\"sha256\":\"", byte_size)) {
    return false;
  }
  const std::size_t digest_end = line.find('"', position);
  if (digest_end == std::string_view::npos || digest_end - position != 64) {
    return false;
  }
  const std::string_view digest = line.substr(position, 64);
  if (!std::all_of(digest.begin(), digest.end(), IsLowercaseHex)) {
    return false;
  }
  position = digest_end + 1;
  if (!ConsumePrefix(line, position, ",\"sensitive\":")) {
    return false;
  }
  const bool sensitive = line.substr(position).starts_with("true");
  if (sensitive) {
    position += 4;
  } else if (line.substr(position).starts_with("false")) {
    position += 5;
  } else {
    return false;
  }
  // Only a content session's log holds what the messages said.
  if ((!websocket &&
       sensitive != (kind == "response_body" || kind == "canvas_data_url" || network_request)) ||
      !ConsumePrefix(line, position, ",\"content_path\":\"blobs/") ||
      line.substr(position, digest.size()) != digest) {
    return false;
  }
  position += digest.size();
  if (!ConsumePrefix(line, position, ".bin\"")) {
    return false;
  }
  // Only a script or a module that the network sent, and not one that is whole.
  if (ConsumePrefix(line, position, ",\"completion\":\"")) {
    const std::size_t end = line.find('"', position);
    const std::string_view completion = line.substr(position, end - position);
    if (end == std::string_view::npos ||
        (completion != "aborted" && completion != "cancelled" && completion != "unobserved") ||
        capture_origin != "network_response" || (kind != "javascript" && kind != "wasm")) {
      return false;
    }
    position = end + 1;
  }
  return line.substr(position) == "}";
}

// Returns the length of the manifest prefix that ends in a newline: `size`
// when the final record is complete, or the end of the last complete record.
std::uint64_t CompleteManifestBytes(const int descriptor, const std::uint64_t size) noexcept {
  std::array<char, 4096> buffer{};
  std::uint64_t end = size;
  while (end > 0) {
    const std::uint64_t begin = end > buffer.size() ? end - buffer.size() : 0;
    const auto count = static_cast<std::size_t>(end - begin);
    if (pread(descriptor, buffer.data(), count, static_cast<off_t>(begin)) !=
        static_cast<ssize_t>(count)) {
      return kUnreadableManifest;
    }
    for (std::size_t index = count; index > 0; --index) {
      if (buffer[index - 1] == '\n') {
        return begin + index;
      }
    }
    end = begin;
  }
  return 0;
}

// Shortens the manifest to `size` bytes, durably. Opens its own descriptor so
// no buffered stream can write pending bytes back after the cut.
bool TruncateManifest(const int directory, const std::uint64_t size) noexcept {
  const int descriptor = EvidenceGuard::OpenFile(directory, "manifest.jsonl", O_WRONLY);
  if (descriptor < 0) {
    return false;
  }
  const bool truncated =
      ftruncate(descriptor, static_cast<off_t>(size)) == 0 && fsync(descriptor) == 0;
  return close(descriptor) == 0 && truncated;
}

}  // namespace artifact_detail
}  // namespace reb
