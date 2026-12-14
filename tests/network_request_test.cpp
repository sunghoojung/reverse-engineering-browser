#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <fstream>
#include <functional>
#include <iostream>
#include <iterator>
#include <sstream>
#include <string>
#include <string_view>
#include <system_error>
#include <utility>
#include <vector>

#include <unistd.h>

#include "components/reverse_engineering_browser/common/native_artifact_header.h"
#include "components/reverse_engineering_browser/common/native_network_cookies.h"
#include "components/reverse_engineering_browser/common/native_network_headers.h"
#include "components/reverse_engineering_browser/common/native_network_request.h"
#include "components/reverse_engineering_browser/common/native_probe_event.h"
#include "network_request_test_support.hpp"
#include "reb/artifact.hpp"
#include "reb/event.hpp"
#include "reb/network_cookies.hpp"
#include "reb/network_headers.hpp"
#include "reb/network_request.hpp"

namespace network_request_test {

int failures = 0;
// Every record checked here, for the cross-language golden (--golden).
std::vector<std::pair<std::string, reb::EventRecord>> golden;

void Check(const bool condition, const std::string& message) {
  if (!condition) {
    std::cerr << "FAIL " << message << '\n';
    ++failures;
  }
}

reb::EventRecord Event(const reb::EventType type, const std::array<std::byte, 128>& payload) {
  reb::EventRecord event{};
  event.header.category = reb::EventCategory::kNetwork;
  event.header.type = type;
  event.header.session_id = 7;
  event.header.sequence_number = 12;
  event.header.monotonic_time_ns = 99;
  event.header.process_id = 42;
  event.header.thread_id = 3;
  event.header.request_id = 17;
  event.header.parent_event_id = 11;
  event.header.payload_size = 128;
  event.inline_payload = payload;
  return event;
}

}  // namespace network_request_test

namespace {

using network_request_test::Check;
using network_request_test::CheckBodyStates;
using network_request_test::CheckCookies;
using network_request_test::CheckHeaderBlocks;
using network_request_test::CheckResponseBodies;
using network_request_test::CheckTargets;
using network_request_test::failures;
using network_request_test::golden;

static_assert(static_cast<std::uint16_t>(reb::EventType::kRequestBody) ==
              static_cast<std::uint16_t>(reb::NativeProbeType::kRequestBody));
static_assert(static_cast<std::uint16_t>(reb::EventType::kRequestTarget) ==
              static_cast<std::uint16_t>(reb::NativeProbeType::kRequestTarget));
static_assert(static_cast<std::uint16_t>(reb::ArtifactKind::kRequestBody) ==
              static_cast<std::uint16_t>(reb::NativeArtifactKind::kRequestBody));
static_assert(static_cast<std::uint16_t>(reb::ArtifactCaptureOrigin::kNetworkRequest) ==
              static_cast<std::uint16_t>(reb::NativeArtifactCaptureOrigin::kNetworkRequest));
static_assert(reb::kRequestTargetPrefixBytes == reb::kNativeRequestTargetPrefixBytes);
static_assert(reb::kRequestContentTypeBytes == reb::kNativeRequestContentTypeBytes);
static_assert(reb::kRequestBodyPayloadVersion == reb::kNativeRequestBodyPayloadVersion);
static_assert(reb::kRequestBodyRead == reb::kNativeRequestBodyRead);
static_assert(reb::kRequestBodyCredentialForm == reb::kNativeRequestBodyCredentialForm);
static_assert(static_cast<std::uint8_t>(reb::RequestBodyState::kNotCapturedCredentialForm) ==
              static_cast<std::uint8_t>(reb::NativeRequestBodyState::kNotCapturedCredentialForm));
static_assert(static_cast<std::uint8_t>(reb::RequestBodyState::kNotCapturedDiskReserve) ==
              static_cast<std::uint8_t>(reb::NativeRequestBodyState::kNotCapturedDiskReserve));
static_assert(static_cast<std::uint8_t>(reb::RequestBodyKind::kUnknown) ==
              static_cast<std::uint8_t>(reb::NativeRequestBodyKind::kUnknown));
static_assert(reb::kRequestBodyContentTypeOmitted == reb::kNativeRequestBodyContentTypeOmitted);
static_assert(static_cast<std::uint8_t>(reb::RequestScheme::kWss) ==
              static_cast<std::uint8_t>(reb::NativeRequestScheme::kWss));
static_assert(reb::kRequestTargetPayloadVersion == reb::kNativeRequestTargetPayloadVersion);
static_assert(static_cast<std::uint8_t>(reb::RequestTargetRetention::kNotRetainedUrl) ==
              static_cast<std::uint8_t>(reb::NativeRequestTargetRetention::kNotRetainedUrl));
static_assert(static_cast<std::uint16_t>(reb::ArtifactKind::kRequestTarget) ==
              static_cast<std::uint16_t>(reb::NativeArtifactKind::kRequestTarget));
static_assert(static_cast<std::uint16_t>(reb::EventType::kRequestHeaders) ==
              static_cast<std::uint16_t>(reb::NativeProbeType::kRequestHeaders));
static_assert(static_cast<std::uint16_t>(reb::EventType::kResponseHeaders) ==
              static_cast<std::uint16_t>(reb::NativeProbeType::kResponseHeaders));
static_assert(static_cast<std::uint16_t>(reb::ArtifactKind::kRequestHeaders) ==
              static_cast<std::uint16_t>(reb::NativeArtifactKind::kRequestHeaders));
static_assert(static_cast<std::uint16_t>(reb::ArtifactKind::kResponseHeaders) ==
              static_cast<std::uint16_t>(reb::NativeArtifactKind::kResponseHeaders));
static_assert(reb::kHeaderPayloadVersion == reb::kNativeHeaderPayloadVersion);
static_assert(reb::kHeaderLengthUnrepresentable == reb::kNativeHeaderLengthUnrepresentable);
static_assert(static_cast<std::uint8_t>(reb::HeaderState::kNotCapturedUrl) ==
              static_cast<std::uint8_t>(reb::NativeHeaderState::kNotCapturedUrl));
static_assert(static_cast<std::uint8_t>(reb::HeaderSource::kEarlyHints) ==
              static_cast<std::uint8_t>(reb::NativeHeaderSource::kEarlyHints));
static_assert(static_cast<std::uint16_t>(reb::EventType::kCookieList) ==
              static_cast<std::uint16_t>(reb::NativeProbeType::kCookieList));
static_assert(static_cast<std::uint16_t>(reb::EventType::kScriptCookie) ==
              static_cast<std::uint16_t>(reb::NativeProbeType::kScriptCookie));
static_assert(static_cast<std::uint16_t>(reb::ArtifactKind::kCookieList) ==
              static_cast<std::uint16_t>(reb::NativeArtifactKind::kCookieList));
static_assert(reb::kCookiePayloadVersion == reb::kNativeCookiePayloadVersion);
static_assert(reb::kCookieEntryBytes == reb::kNativeCookieEntryBytes);
static_assert(reb::kScriptCookieNamePrefixBytes == reb::kNativeScriptCookieNamePrefixBytes);
static_assert(static_cast<std::uint8_t>(reb::ScriptCookieApi::kCookieStoreDelete) ==
              static_cast<std::uint8_t>(reb::NativeScriptCookieApi::kCookieStoreDelete));
static_assert(reb::kScriptCookieTableFull == reb::kNativeScriptCookieTableFull);
static_assert(reb::kScriptCookieReadRecord == reb::kNativeScriptCookieReadRecord);
static_assert(reb::kScriptCookiePayloadVersion == reb::kNativeScriptCookiePayloadVersion);

void CheckParity() {
  reb::NativeRequestBodySummary body;
  body.kind = reb::NativeRequestBodyKind::kMixed;
  body.state = reb::NativeRequestBodyState::kNotCapturedReadIncomplete;
  body.flags = 0x2a;
  body.content_type_length = 0x3f;
  body.body_length = 0x0102030405060708ULL;
  body.captured_length = 0x1112131415161718ULL;
  body.element_count = 0x21222324U;
  for (std::size_t i = 0; i < body.sha256.size(); ++i) {
    body.sha256[i] = static_cast<std::uint8_t>(0xc0 + i);
  }
  for (std::size_t i = 0; i < body.content_type.size(); ++i) {
    body.content_type[i] = static_cast<char>('a' + i % 26);
  }
  reb::RequestBodyPayload decoded;
  Check(reb::DecodeRequestBodyPayload(reb::EncodeNativeRequestBodyPayload(body), decoded),
        "body payload decodes");
  Check(decoded.protocol_version == 2 && decoded.payload_size == 128 && decoded.kind == 5 &&
            decoded.state == 12 && decoded.flags == 0x2a && decoded.content_type_length == 0x3f &&
            decoded.body_length == body.body_length &&
            decoded.captured_length == body.captured_length &&
            decoded.element_count == body.element_count && decoded.reserved0 == 0 &&
            decoded.sha256 == body.sha256 &&
            std::equal(decoded.content_type.begin(), decoded.content_type.end(),
                       body.content_type.begin()),
        "every body field crosses the overlay/core boundary at its documented offset");

  reb::NativeRequestTarget target;
  target.target_length = 0x01020304U;
  target.scheme = reb::NativeRequestScheme::kWs;
  target.retention = reb::NativeRequestTargetRetention::kNotRetainedSessionBudget;
  target.port = 0x0506;
  for (std::size_t i = 0; i < target.prefix.size(); ++i) {
    target.prefix[i] = static_cast<char>('A' + i % 26);
  }
  reb::RequestTargetPayload target_decoded;
  Check(reb::DecodeRequestTargetPayload(reb::EncodeNativeRequestTargetPayload(target),
                                        target_decoded),
        "target payload decodes");
  Check(target_decoded.protocol_version == 2 && target_decoded.payload_size == 128 &&
            target_decoded.target_length == target.target_length && target_decoded.scheme == 3 &&
            target_decoded.reserved0 == 4 && target_decoded.port == 0x0506 &&
            std::equal(target_decoded.target_prefix.begin(), target_decoded.target_prefix.end(),
                       target.prefix.begin()),
        "every target field crosses the overlay/core boundary at its documented offset");
}

void CheckContentTypes() {
  struct Case {
    std::string_view header;
    std::string_view normalized;
  };
  for (const Case& item :
       {Case{"application/json", "application/json"},
        Case{" Application/JSON ; charset=UTF-8", "application/json"},
        Case{"multipart/form-data; boundary=----x", "multipart/form-data"},
        Case{"\ttext/plain\t", "text/plain"},
        Case{"application/x-www-form-urlencoded;charset=UTF-8",
             "application/x-www-form-urlencoded"},
        Case{"application/vnd.api+json", "application/vnd.api+json"}, Case{"", ""}, Case{";", ""},
        Case{"json", ""}, Case{"/json", ""}, Case{"application/", ""}, Case{"a/b/c", ""},
        Case{"text/pl ain", ""}, Case{"text/<b>", ""}, Case{"t\xc3\xa9xt/plain", ""}}) {
    std::array<char, reb::kNativeRequestContentTypeBytes> out{};
    std::uint8_t length = 0;
    const bool ok = reb::NormalizeNativeContentType(item.header, out, length);
    const std::string_view value(out.data(), length);
    Check(ok == !item.normalized.empty() && value == item.normalized &&
              std::all_of(out.begin() + length, out.end(), [](char c) { return c == '\0'; }),
          "content type normalization: " + std::string(item.header));
    Check(!ok || reb::IsNormalizedContentType(value), "normalized type passes the core rule");
  }
  std::array<char, reb::kNativeRequestContentTypeBytes> out{};
  std::uint8_t length = 0;
  Check(!reb::NormalizeNativeContentType("application/" + std::string(60, 'x'), out, length) &&
            length == 0,
        "a media type longer than 64 bytes is omitted, not truncated");
  Check(!reb::IsNormalizedContentType("Application/json") &&
            !reb::IsNormalizedContentType("application/json;charset=utf-8"),
        "the core rule rejects unnormalized types");
}

std::string Frame(const reb::ArtifactHeader& header,
                  const std::string& url,
                  const std::string& mime,
                  const std::string& content) {
  std::string bytes(reinterpret_cast<const char*>(&header), sizeof(header));
  return bytes + url + mime + content;
}

void CheckArtifacts() {
  reb::ArtifactHeader header;
  header.kind = reb::ArtifactKind::kRequestBody;
  header.capture_origin = reb::ArtifactCaptureOrigin::kNetworkRequest;
  header.flags = reb::kArtifactFlagSensitive;
  header.session_id = 7;
  header.artifact_id = 5;
  header.creator_event_id = 12;
  const std::string url = "https://api.example.test/getcaptcha/site?s=1";
  const std::string mime = "application/x-www-form-urlencoded";
  const std::string content = "v=1&sitekey=site&motionData=%7B%7D";
  header.url_size = static_cast<std::uint32_t>(url.size());
  header.mime_type_size = static_cast<std::uint32_t>(mime.size());
  header.content_size = content.size();
  Check(reb::IsValidArtifactHeader(header), "request body artifact header is valid");
  const auto invalid = [&](const char* name, const std::function<void(reb::ArtifactHeader&)>& f) {
    auto copy = header;
    f(copy);
    Check(!reb::IsValidArtifactHeader(copy), std::string("request body header rejected: ") + name);
  };
  invalid("not sensitive", [](auto& h) { h.flags = 0; });
  invalid("response origin",
          [](auto& h) { h.capture_origin = reb::ArtifactCaptureOrigin::kNetworkResponse; });
  invalid("unknown origin",
          [](auto& h) { h.capture_origin = reb::ArtifactCaptureOrigin::kUnknown; });
  invalid("execution context", [](auto& h) { h.execution_context_id = 3; });
  invalid("missing creator", [](auto& h) { h.creator_event_id = 0; });
  invalid("other kind with request origin", [](auto& h) {
    h.kind = reb::ArtifactKind::kJavaScript;
    h.flags = 0;
  });
  auto target_header = header;
  target_header.kind = reb::ArtifactKind::kRequestTarget;
  Check(reb::IsValidArtifactHeader(target_header), "request target artifact header is valid");
  target_header.flags = 0;
  Check(!reb::IsValidArtifactHeader(target_header), "a request target is always sensitive");
  target_header.flags = reb::kArtifactFlagSensitive;
  target_header.capture_origin = reb::ArtifactCaptureOrigin::kNetworkResponse;
  Check(!reb::IsValidArtifactHeader(target_header), "a request target has the request origin");

  const auto root = std::filesystem::temp_directory_path() /
                    ("reb-network-request-test-" + std::to_string(::getpid()));
  std::error_code ignored;
  std::filesystem::remove_all(root, ignored);
  {
    reb::ArtifactReceiver refusing(root / "refusing", {});
    std::istringstream stream(Frame(header, url, mime, content));
    Check(refusing.ReceiveOne(stream) == reb::ArtifactReceiveStatus::kSensitiveCaptureDisabled,
          "default receiver refuses request bodies");
  }
  {
    reb::ArtifactReceiver receiver(root / "allowed", {.allow_sensitive = true});
    std::istringstream stream(Frame(header, url, mime, content));
    Check(receiver.ReceiveOne(stream) == reb::ArtifactReceiveStatus::kAccepted,
          "receiver started with --allow-sensitive keeps request bodies: " + receiver.LastError());
  }
  std::ifstream manifest(root / "allowed" / "manifest.jsonl");
  const std::string line{std::istreambuf_iterator<char>(manifest), {}};
  Check(line.find("\"capture_origin\":\"network_request\",\"kind\":\"request_body\"") !=
                std::string::npos &&
            line.find("\"sensitive\":true") != std::string::npos &&
            line.find(url) != std::string::npos,
        "manifest records kind, origin, full URL and the sensitive flag");
  {
    // Reopening validates every retained manifest line again.
    reb::ArtifactReceiver reopened(root / "allowed", {.allow_sensitive = true});
    std::istringstream duplicate(Frame(header, url, mime, content));
    Check(reopened.ReceiveOne(duplicate) == reb::ArtifactReceiveStatus::kConflict,
          "reopened store accepted the request body manifest line and kept its identity");
  }
  // Header blocks share the request-body policy (native-network-v3.md).
  const std::string text = "Set-Cookie: sid=1\r\n";
  reb::ArtifactHeader block = header;
  for (const auto kind :
       {reb::ArtifactKind::kRequestHeaders, reb::ArtifactKind::kResponseHeaders}) {
    block = header;
    block.kind = kind;
    block.artifact_id = kind == reb::ArtifactKind::kRequestHeaders ? 6 : 7;
    block.content_size = text.size();
    block.mime_type_size = 10;
    Check(reb::IsValidArtifactHeader(block), "header block artifact header is valid");
    auto plain = block;
    plain.flags = 0;
    Check(!reb::IsValidArtifactHeader(plain), "header block artifact must be sensitive");
    auto other = block;
    other.capture_origin = reb::ArtifactCaptureOrigin::kNetworkResponse;
    Check(!reb::IsValidArtifactHeader(other), "header block artifact keeps the request origin");
    reb::ArtifactReceiver receiver(root / "allowed", {.allow_sensitive = true});
    std::istringstream stream(Frame(block, url, "text/plain", text));
    Check(receiver.ReceiveOne(stream) == reb::ArtifactReceiveStatus::kAccepted,
          "receiver keeps header blocks: " + receiver.LastError());
  }
  {
    reb::ArtifactReceiver reopened(root / "allowed", {.allow_sensitive = true});
    std::istringstream duplicate(Frame(block, url, "text/plain", text));
    Check(reopened.ReceiveOne(duplicate) == reb::ArtifactReceiveStatus::kConflict,
          "reopened store accepted the header block manifest lines");
    std::ifstream lines(root / "allowed" / "manifest.jsonl");
    const std::string stored{std::istreambuf_iterator<char>(lines), {}};
    Check(stored.find("\"kind\":\"request_headers\"") != std::string::npos &&
              stored.find("\"kind\":\"response_headers\"") != std::string::npos,
          "manifest names both header kinds");
  }
  {
    reb::ArtifactHeader list = header;
    list.kind = reb::ArtifactKind::kCookieList;
    list.artifact_id = 8;
    list.content_size = 16;
    list.mime_type_size = 29;
    Check(reb::IsValidArtifactHeader(list), "cookie list artifact header is valid");
    auto plain = list;
    plain.flags = 0;
    Check(!reb::IsValidArtifactHeader(plain), "cookie list artifact must be sensitive");
    reb::ArtifactReceiver receiver(root / "allowed", {.allow_sensitive = true});
    std::istringstream stream(
        Frame(list, url, "application/x-reb-cookie-list",
              std::string("RBCK\x01\x00\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00", 16)));
    Check(receiver.ReceiveOne(stream) == reb::ArtifactReceiveStatus::kAccepted,
          "receiver keeps cookie lists: " + receiver.LastError());
    std::ifstream lines(root / "allowed" / "manifest.jsonl");
    const std::string stored{std::istreambuf_iterator<char>(lines), {}};
    Check(stored.find("\"kind\":\"cookie_list\"") != std::string::npos,
          "manifest names cookie lists");
  }
  std::filesystem::remove_all(root, ignored);
}

}  // namespace

int main(int argc, char** argv) {
  CheckParity();
  CheckContentTypes();
  CheckBodyStates();
  CheckTargets();
  CheckResponseBodies();
  CheckHeaderBlocks();
  CheckCookies();
  if (failures != 0) {
    return 1;
  }
  if (argc == 2 && std::string_view(argv[1]) == "--golden") {
    // The C++ verdict is the reference the Python and UI decoders must match.
    std::string json;
    std::cout << "[";
    for (std::size_t index = 0; index < golden.size(); ++index) {
      reb::WriteEventJson(golden[index].second, json);
      std::cout << (index ? ",\n" : "\n") << "{\"name\":\"" << golden[index].first
                << "\",\"valid\":" << (reb::IsValidEvent(golden[index].second) ? "true" : "false")
                << ",\"event\":" << json << "}";
    }
    std::cout << "\n]\n";
    return 0;
  }
  CheckArtifacts();
  if (failures != 0) {
    return 1;
  }
  std::cout << "PASS network request wire: overlay/core parity, content types, every body "
               "state and malformed record, targets, request_body artifact policy, every "
               "response_body state, codings and malformed record, header blocks, cookie lists "
               "and script cookie records, header and cookie list artifact policy\n";
  return 0;
}
