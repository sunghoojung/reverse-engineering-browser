#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <functional>
#include <string>
#include <string_view>
#include <utility>

#include "components/reverse_engineering_browser/common/native_network_request.h"
#include "network_request_test_support.hpp"
#include "reb/event.hpp"
#include "reb/network_request.hpp"

namespace network_request_test {
namespace {

// A version 2 record the UI thread wrote without reading the body
// (native-network-v3.md): only an empty in-memory body has a digest there.
reb::NativeRequestBodySummary Summary(const reb::NativeRequestBodyKind kind,
                                      const reb::NativeRequestBodyState state,
                                      const bool content,
                                      const std::uint64_t length,
                                      const std::uint64_t captured = 0) {
  using S = reb::NativeRequestBodyState;
  reb::NativeRequestBodySummary value;
  value.kind = kind;
  value.state = state;
  value.body_length = length;
  value.captured_length = captured;
  value.element_count = kind == reb::NativeRequestBodyKind::kNone    ? 0
                        : kind == reb::NativeRequestBodyKind::kMixed ? 2
                                                                     : 1;
  value.flags = content ? reb::kNativeRequestBodyContentCapture : 0;
  if (state == S::kEmpty) {
    value.flags |= reb::kNativeRequestBodyDigestPresent;
    value.sha256.fill(0xab);
  }
  if (state == S::kNotCapturedCredentialForm) {
    value.flags |= reb::kNativeRequestBodyCredentialForm;
  }
  if (kind != reb::NativeRequestBodyKind::kNone && kind != reb::NativeRequestBodyKind::kBytes) {
    value.flags |= reb::kNativeRequestBodyLengthPartial;
  }
  std::uint8_t type_length = 0;
  if (reb::NormalizeNativeContentType("application/json", value.content_type, type_length)) {
    value.content_type_length = type_length;
    value.flags |= reb::kNativeRequestBodyContentTypePresent;
  }
  return value;
}

// A body read, or in a Metadata only session hashed, off the UI thread: its
// lengths and digest are exact when it was read whole.
reb::NativeRequestBodySummary Read(const reb::NativeRequestBodyKind kind,
                                   const reb::NativeRequestBodyState state,
                                   const std::uint64_t length,
                                   const std::uint64_t captured = 0,
                                   const bool content = true) {
  using S = reb::NativeRequestBodyState;
  auto value = Summary(kind, state, content, length, captured);
  value.flags |= reb::kNativeRequestBodyRead;
  if (state == S::kEmpty || state == S::kCaptured || state == S::kMetadataOnly) {
    value.flags &= static_cast<std::uint8_t>(~reb::kNativeRequestBodyLengthPartial);
    value.flags |= reb::kNativeRequestBodyDigestPresent;
    value.sha256.fill(0xab);
  }
  return value;
}

// A stored version 1 record (native-network-v2.md): in-memory bodies up to
// 4 MiB were hashed, and a read kept at most a 16 MiB prefix.
reb::NativeRequestBodySummary Version1(const reb::NativeRequestBodyKind kind,
                                       const reb::RequestBodyState state,
                                       const bool content,
                                       const std::uint64_t length,
                                       const std::uint64_t captured = 0,
                                       const bool read = false) {
  using S = reb::RequestBodyState;
  auto value =
      Summary(kind, static_cast<reb::NativeRequestBodyState>(state), content, length, captured);
  value.flags &= static_cast<std::uint8_t>(
      ~(reb::kNativeRequestBodyDigestPresent | reb::kNativeRequestBodyCredentialForm));
  value.sha256 = {};
  if (read) {
    value.flags |= reb::kNativeRequestBodyRead;
  }
  if (read && (state == S::kEmpty || state == S::kCaptured || state == S::kCapturedTruncated)) {
    value.flags &= static_cast<std::uint8_t>(~reb::kNativeRequestBodyLengthPartial);
  }
  const bool hashed =
      read ? state == S::kEmpty || state == S::kCaptured
           : kind == reb::NativeRequestBodyKind::kBytes && state != S::kNotCapturedCredentialForm;
  if (hashed && (read || length <= reb::kRequestBodyDigestBytes)) {
    value.flags |= reb::kNativeRequestBodyDigestPresent;
    value.sha256.fill(0xab);
  } else if (hashed || (read && state == S::kCapturedTruncated)) {
    value.flags |= reb::kRequestBodyDigestSizeLimit;
  }
  return value;
}

reb::EventRecord BodyEvent(const reb::NativeRequestBodySummary& summary,
                           const std::uint64_t artifact_id = 0,
                           const std::uint16_t version = reb::kNativeRequestBodyPayloadVersion) {
  auto event = Event(reb::EventType::kRequestBody, reb::EncodeNativeRequestBodyPayload(summary));
  // Older records differ only in their version and the rules it selects.
  event.inline_payload[0] = static_cast<std::byte>(version);
  event.header.artifact_id = artifact_id;
  return event;
}

}  // namespace

void CheckBodyStates() {
  using K = reb::NativeRequestBodyKind;
  using S = reb::NativeRequestBodyState;
  using V1 = reb::RequestBodyState;
  constexpr std::uint16_t kVersion1 = 1;
  constexpr std::uint64_t kMiB = 1ULL << 20U;
  struct Valid {
    const char* name;
    reb::NativeRequestBodySummary summary;
    std::uint64_t artifact_id;
    std::uint16_t version = reb::kNativeRequestBodyPayloadVersion;
  };
  auto no_body = Summary(K::kNone, S::kNoBody, false, 0);
  no_body.flags &= static_cast<std::uint8_t>(~reb::kNativeRequestBodyContentTypePresent);
  no_body.content_type = {};
  no_body.content_type_length = 0;
  auto credential = Read(K::kBytes, S::kCaptured, 40, 40);
  credential.flags |= reb::kNativeRequestBodyCredentialForm;
  auto refused_credential = Read(K::kBytes, S::kNotCapturedDiskReserve, 40);
  refused_credential.flags |= reb::kNativeRequestBodyCredentialForm;
  const Valid valid[] = {
      {"no body, metadata session", no_body, 0},
      {"no body, content session", Summary(K::kNone, S::kNoBody, true, 0), 0},
      {"empty bytes body", Summary(K::kBytes, S::kEmpty, false, 0), 0},
      {"empty bytes body, content session", Summary(K::kBytes, S::kEmpty, true, 0), 0},
      {"metadata-only JSON body", Read(K::kBytes, S::kMetadataOnly, 816, 0, false), 0},
      {"metadata-only body hashed past 4 MiB",
       Read(K::kBytes, S::kMetadataOnly, 70 * kMiB, 0, false), 0},
      {"metadata-only body not hashed", Summary(K::kBytes, S::kMetadataOnly, false, 816), 0},
      {"metadata-only file body", Summary(K::kFile, S::kMetadataOnly, false, 0), 0},
      {"captured body", Read(K::kBytes, S::kCaptured, 816, 816), 901},
      {"captured body past 16 MiB", Read(K::kBytes, S::kCaptured, 70 * kMiB, 70 * kMiB), 902},
      {"captured credential form", credential, 903},
      {"credential form refused by the disk reserve", refused_credential, 0},
      {"file not captured", Summary(K::kFile, S::kNotCapturedBodyKind, true, 0), 0},
      {"blob data pipe not captured", Summary(K::kDataPipe, S::kNotCapturedBodyKind, true, 0), 0},
      {"stream not captured", Summary(K::kChunkedDataPipe, S::kNotCapturedBodyKind, true, 0), 0},
      {"mixed not captured", Summary(K::kMixed, S::kNotCapturedBodyKind, true, 12), 0},
      {"unknown element not captured", Summary(K::kUnknown, S::kNotCapturedBodyKind, true, 0), 0},
      {"artifact channel unavailable",
       Summary(K::kBytes, S::kNotCapturedArtifactUnavailable, true, 10), 0},
      {"transfer refused", Summary(K::kBytes, S::kNotCapturedTransferRefused, true, 10), 0},
      {"unsupported URL", Summary(K::kBytes, S::kNotCapturedUrl, true, 10), 0},
      {"credential form, metadata", Summary(K::kBytes, S::kNotCapturedCredentialForm, false, 40),
       0},
      {"file body unavailable before read",
       Summary(K::kFile, S::kNotCapturedArtifactUnavailable, true, 0), 0},
      {"multipart body refused before read",
       Summary(K::kMixed, S::kNotCapturedTransferRefused, true, 120), 0},
      {"blob body on unsupported URL", Summary(K::kDataPipe, S::kNotCapturedUrl, true, 0), 0},
      {"read multipart body with a file", Read(K::kMixed, S::kCaptured, 4096, 4096), 904},
      {"read stream body", Read(K::kChunkedDataPipe, S::kCaptured, 77, 77), 905},
      {"read empty blob", Read(K::kDataPipe, S::kEmpty, 0), 0},
      {"read file past 16 MiB", Read(K::kFile, S::kCaptured, 16 * kMiB + 9, 16 * kMiB + 9), 906},
      {"read refused by the disk reserve", Read(K::kFile, S::kNotCapturedDiskReserve, 65536), 0},
      {"read in-memory body refused", Read(K::kBytes, S::kNotCapturedTransferRefused, 816), 0},
      {"read stream refused", Read(K::kChunkedDataPipe, S::kNotCapturedTransferRefused, 12), 0},
      {"read incomplete", Read(K::kFile, S::kNotCapturedReadIncomplete, 0), 0},
      // Stored version 1 records keep their meaning.
      {"version 1 metadata-only JSON body", Version1(K::kBytes, V1::kMetadataOnly, false, 816), 0,
       kVersion1},
      {"version 1 metadata-only over digest bound",
       Version1(K::kBytes, V1::kMetadataOnly, false, 5 * kMiB), 0, kVersion1},
      {"version 1 captured body", Version1(K::kBytes, V1::kCaptured, true, 816, 816), 901,
       kVersion1},
      {"version 1 truncated body",
       Version1(K::kBytes, V1::kCapturedTruncated, true, 300000, 262144), 902, kVersion1},
      {"version 1 truncated over digest bound",
       Version1(K::kBytes, V1::kCapturedTruncated, true, 5 * kMiB, 262144), 903, kVersion1},
      {"version 1 session budget", Version1(K::kBytes, V1::kNotCapturedSessionBudget, true, 10), 0,
       kVersion1},
      {"version 1 stream body past the session budget before read",
       Version1(K::kChunkedDataPipe, V1::kNotCapturedSessionBudget, true, 0), 0, kVersion1},
      {"version 1 credential form, content",
       Version1(K::kBytes, V1::kNotCapturedCredentialForm, true, 40), 0, kVersion1},
      {"version 1 read file past 16 MiB",
       Version1(K::kFile, V1::kCapturedTruncated, true, 16 * kMiB + 9, 16 * kMiB, true), 906,
       kVersion1},
      {"version 1 read stopped by the session budget",
       Version1(K::kDataPipe, V1::kNotCapturedSessionBudget, true, 70000, 0, true), 0, kVersion1},
  };
  for (const Valid& item : valid) {
    golden.emplace_back(item.name, BodyEvent(item.summary, item.artifact_id, item.version));
    Check(reb::IsValidEvent(golden.back().second), std::string("valid body state: ") + item.name);
  }

  using Mutation = std::function<void(reb::NativeRequestBodySummary&, reb::EventRecord&)>;
  struct Invalid {
    const char* name;
    reb::NativeRequestBodySummary base;
    std::uint64_t artifact_id;
    Mutation mutate;
    std::uint16_t version = reb::kNativeRequestBodyPayloadVersion;
  };
  const auto captured = Read(K::kBytes, S::kCaptured, 816, 816);
  const auto metadata = Read(K::kBytes, S::kMetadataOnly, 816, 0, false);
  const auto file = Summary(K::kFile, S::kNotCapturedBodyKind, true, 0);
  const auto refused = Read(K::kFile, S::kNotCapturedTransferRefused, 40);
  const auto state = [](const V1 value) { return static_cast<S>(value); };
  const auto payload = [](std::size_t offset, std::byte value) {
    return [offset, value](reb::NativeRequestBodySummary&, reb::EventRecord& event) {
      event.inline_payload[offset] = value;
    };
  };
  const auto digest = [](auto& s, auto&) {
    s.flags |= reb::kNativeRequestBodyDigestPresent;
    s.sha256.fill(1);
  };
  const auto credential_flag = [](auto& s, auto&) {
    s.flags |= reb::kNativeRequestBodyCredentialForm;
  };
  const Invalid invalid[] = {
      {"version", captured, 901, payload(0, std::byte{3})},
      {"version 0", captured, 901, payload(0, std::byte{0})},
      {"payload size field", captured, 901, payload(2, std::byte{127})},
      {"reserved bytes", captured, 901, payload(28, std::byte{1})},
      {"unknown kind", captured, 901, payload(4, std::byte{7})},
      {"zero state", captured, 901, payload(5, std::byte{0})},
      {"unknown state", captured, 901, payload(5, std::byte{14})},
      {"retired truncation", Read(K::kFile, state(V1::kCapturedTruncated), 40, 39), 904, {}},
      {"retired session budget",
       Summary(K::kBytes, state(V1::kNotCapturedSessionBudget), true, 10),
       0,
       {}},
      {"retired digest size flag", Summary(K::kBytes, S::kMetadataOnly, false, 816), 0,
       [](auto& s, auto&) { s.flags |= reb::kRequestBodyDigestSizeLimit; }},
      {"disk reserve without read flag",
       Summary(K::kFile, S::kNotCapturedDiskReserve, true, 0),
       0,
       {}},
      {"read incomplete without read flag",
       Summary(K::kFile, S::kNotCapturedReadIncomplete, true, 0),
       0,
       {}},
      {"captured without a read", Summary(K::kBytes, S::kCaptured, true, 816, 816), 901, {}},
      {"read flag on an unknown element",
       Read(K::kUnknown, S::kNotCapturedReadIncomplete, 0),
       0,
       {}},
      {"read flag on no body", Read(K::kNone, S::kNoBody, 0), 0, {}},
      {"read capture without digest", Read(K::kFile, S::kCaptured, 40, 40), 904,
       [](auto& s, auto&) {
         s.flags &= static_cast<std::uint8_t>(~2U);
         s.sha256 = {};
       }},
      {"read capture with partial length", Read(K::kFile, S::kCaptured, 40, 40), 904,
       [](auto& s, auto&) { s.flags |= 8; }},
      {"read capture short of the body", Read(K::kFile, S::kCaptured, 40, 39), 904, {}},
      {"read capture of an empty body", Read(K::kFile, S::kCaptured, 0, 0), 904, {}},
      {"read capture without artifact", Read(K::kDataPipe, S::kCaptured, 40, 40), 0, {}},
      {"read refusal with exact length", refused, 0,
       [](auto& s, auto&) { s.flags &= static_cast<std::uint8_t>(~8U); }},
      {"read refusal with digest", refused, 0, digest},
      {"read refusal keeping bytes", refused, 0, [](auto& s, auto&) { s.captured_length = 10; }},
      {"read in-memory refusal with partial length",
       Read(K::kBytes, S::kNotCapturedTransferRefused, 816), 0,
       [](auto& s, auto&) { s.flags |= 8; }},
      {"read stream of two elements", Read(K::kChunkedDataPipe, S::kCaptured, 40, 40), 905,
       [](auto& s, auto&) { s.element_count = 2; }},
      {"read state outside the read set", Read(K::kFile, S::kNotCapturedUrl, 0), 0, {}},
      {"read metadata state in a content session", metadata, 0,
       [](auto& s, auto&) { s.flags |= 1; }},
      {"metadata read of a file", Read(K::kFile, S::kMetadataOnly, 40, 0, false), 0, {}},
      {"metadata read of an empty body", Read(K::kBytes, S::kMetadataOnly, 0, 0, false), 0, {}},
      {"metadata read of a credential form", metadata, 0, credential_flag},
      {"metadata read keeping bytes", Read(K::kBytes, S::kCaptured, 816, 816, false), 901, {}},
      {"metadata read refused",
       Read(K::kBytes, S::kNotCapturedTransferRefused, 816, 0, false),
       0,
       {}},
      {"content type dirty tail", captured, 901, payload(100, std::byte{'x'})},
      {"content type upper case", captured, 901, payload(64, std::byte{'A'})},
      {"content type length past field", captured, 901, payload(7, std::byte{65})},
      {"captured without artifact", captured, 0, {}},
      {"metadata with artifact", metadata, 901, {}},
      {"captured without content flag", captured, 901,
       [](auto& s, auto&) { s.flags &= static_cast<std::uint8_t>(~1U); }},
      {"metadata-only in content session", Summary(K::kFile, S::kMetadataOnly, true, 0), 0, {}},
      {"captured length past body", captured, 901, [](auto& s, auto&) { s.captured_length = 817; }},
      {"captured state with short prefix", captured, 901,
       [](auto& s, auto&) { s.captured_length = 800; }},
      {"digest bytes without flag", metadata, 0,
       [](auto& s, auto&) { s.flags &= static_cast<std::uint8_t>(~2U); }},
      {"digest flag without bytes", metadata, 0, [](auto& s, auto&) { s.sha256 = {}; }},
      {"digest on a file body", file, 0, digest},
      {"digest on an unread body", Summary(K::kBytes, S::kMetadataOnly, false, 816), 0, digest},
      {"empty body without digest", Summary(K::kBytes, S::kEmpty, false, 0), 0,
       [](auto& s, auto&) {
         s.flags &= static_cast<std::uint8_t>(~2U);
         s.sha256 = {};
       }},
      {"file without partial length", file, 0,
       [](auto& s, auto&) { s.flags &= static_cast<std::uint8_t>(~8U); }},
      {"bytes with partial length", metadata, 0, [](auto& s, auto&) { s.flags |= 8; }},
      {"no body with elements", Summary(K::kNone, S::kNoBody, false, 0), 0,
       [](auto& s, auto&) { s.element_count = 1; }},
      {"no body with a length", Summary(K::kNone, S::kNoBody, false, 0), 0,
       [](auto& s, auto&) { s.body_length = 3; }},
      {"no body marked a credential form", Summary(K::kNone, S::kNoBody, true, 0), 0,
       credential_flag},
      {"body kind claiming no body", metadata, 0, [](auto& s, auto&) { s.state = S::kNoBody; }},
      {"mixed from one element", Summary(K::kMixed, S::kNotCapturedBodyKind, true, 1), 0,
       [](auto& s, auto&) { s.element_count = 1; }},
      {"empty state with bytes", Summary(K::kBytes, S::kEmpty, false, 0), 0,
       [](auto& s, auto&) { s.body_length = 3; }},
      {"credential form left out in a content session",
       Summary(K::kBytes, S::kNotCapturedCredentialForm, true, 40),
       0,
       {}},
      {"credential form without its flag",
       Summary(K::kBytes, S::kNotCapturedCredentialForm, false, 40), 0,
       [](auto& s, auto&) { s.flags &= static_cast<std::uint8_t>(~0x80U); }},
      {"credential flag on a metadata body", Summary(K::kFile, S::kMetadataOnly, false, 0), 0,
       credential_flag},
      {"credential form with digest", Summary(K::kBytes, S::kNotCapturedCredentialForm, false, 40),
       0, digest},
      {"body kind refusal on bytes", Summary(K::kBytes, S::kNotCapturedBodyKind, true, 10), 0, {}},
      {"refusal in metadata session",
       Summary(K::kBytes, S::kNotCapturedTransferRefused, false, 10),
       0,
       {}},
      {"type present and omitted", metadata, 0, [](auto& s, auto&) { s.flags |= 0x20; }},
      {"envelope flags", captured, 901, [](auto&, auto& e) { e.header.flags = 1; }},
      {"envelope without parent", captured, 901,
       [](auto&, auto& e) { e.header.parent_event_id = 0; }},
      {"envelope parent after child", captured, 901,
       [](auto&, auto& e) { e.header.parent_event_id = 12; }},
      {"envelope category", captured, 901,
       [](auto&, auto& e) { e.header.category = reb::EventCategory::kArtifact; }},
      {"envelope status", captured, 901, [](auto&, auto& e) { e.header.status_code = 200; }},
      {"envelope resource type", captured, 901,
       [](auto&, auto& e) { e.header.resource_type = 13; }},
      {"envelope payload size", captured, 901, [](auto&, auto& e) { e.header.payload_size = 127; }},
      {"envelope navigation", captured, 901, [](auto&, auto& e) { e.header.navigation_id = 1; }},
      // Version 1 kept its own limits and knew no credential flag.
      {"version 1 credential flag", Version1(K::kBytes, V1::kCaptured, true, 816, 816), 901,
       credential_flag, kVersion1},
      {"version 1 read capture past 16 MiB untruncated",
       Version1(K::kFile, V1::kCaptured, true, 16 * kMiB + 1, 16 * kMiB + 1, true),
       904,
       {},
       kVersion1},
      {"version 1 read truncation with a short prefix",
       Version1(K::kFile, V1::kCapturedTruncated, true, 16 * kMiB + 9, 1024, true),
       906,
       {},
       kVersion1},
      {"version 1 truncated without truncation",
       Version1(K::kBytes, V1::kCapturedTruncated, true, 816, 816),
       901,
       {},
       kVersion1},
      {"version 1 digest bound below limit", Version1(K::kBytes, V1::kMetadataOnly, false, 816), 0,
       [](auto& s, auto&) {
         s.flags = static_cast<std::uint8_t>((s.flags & ~2U) | 4U);
         s.sha256 = {};
       },
       kVersion1},
      {"version 1 read flag on in-memory bytes", Version1(K::kBytes, V1::kCaptured, true, 816, 816),
       901, [](auto& s, auto&) { s.flags |= reb::kNativeRequestBodyRead; }, kVersion1},
      {"version 1 read refused by the disk reserve",
       Version1(K::kFile, V1::kNotCapturedDiskReserve, true, 65536, 0, true),
       0,
       {},
       kVersion1},
      {"version 1 session budget in metadata session",
       Version1(K::kBytes, V1::kNotCapturedSessionBudget, false, 10),
       0,
       {},
       kVersion1},
  };
  for (const Invalid& item : invalid) {
    // A mutation edits the summary before encoding, or the encoded record
    // afterwards; each lambda touches only one of the two.
    auto summary = item.base;
    reb::EventRecord unused{};
    if (item.mutate) {
      item.mutate(summary, unused);
    }
    auto event = BodyEvent(summary, item.artifact_id, item.version);
    auto ignored = summary;
    if (item.mutate) {
      item.mutate(ignored, event);
    }
    golden.emplace_back(item.name, event);
    Check(!reb::IsValidEvent(event), std::string("malformed body rejected: ") + item.name);
  }
}

void CheckTargets() {
  using Retention = reb::NativeRequestTargetRetention;
  reb::NativeRequestTarget target;
  target.scheme = reb::NativeRequestScheme::kHttps;
  target.retention = Retention::kRetained;
  const std::string path =
      "/checksiteconfig?v=1&host=accounts.example&sitekey=" + std::string(90, 'k');
  target.target_length = static_cast<std::uint32_t>(path.size());
  std::copy_n(path.begin(), target.prefix.size(), target.prefix.begin());
  auto event = Event(reb::EventType::kRequestTarget, reb::EncodeNativeRequestTargetPayload(target));
  event.header.artifact_id = 31;
  golden.emplace_back("truncated target", event);
  Check(reb::IsValidEvent(event), "a long target names its full-target artifact");
  reb::RequestTargetPayload decoded;
  Check(reb::DecodeRequestTargetPayload(event.inline_payload, decoded) &&
            decoded.target_length == path.size() &&
            std::string_view(decoded.target_prefix.data(), decoded.target_prefix.size()) ==
                std::string_view(path).substr(0, 116),
        "target prefix and original length survive");
  for (const auto& [name, retention] :
       {std::pair{"target not retained: artifact channel",
                  Retention::kNotRetainedArtifactUnavailable},
        std::pair{"target not retained: transfer refused", Retention::kNotRetainedTransferRefused},
        std::pair{"target not retained: session budget", Retention::kNotRetainedSessionBudget},
        std::pair{"target not retained: url", Retention::kNotRetainedUrl}}) {
    auto refused = event;
    refused.header.artifact_id = 0;
    refused.inline_payload[9] = static_cast<std::byte>(retention);
    golden.emplace_back(name, refused);
    Check(reb::IsValidEvent(refused), std::string("named refusal is valid: ") + name);
  }
  auto legacy = event;
  legacy.header.artifact_id = 0;
  legacy.inline_payload[0] = std::byte{1};
  legacy.inline_payload[9] = std::byte{0};
  golden.emplace_back("version 1 truncated target", legacy);
  Check(reb::IsValidEvent(legacy), "a stored version 1 target keeps its meaning");

  reb::NativeRequestTarget empty;
  Check(reb::IsValidEvent(
            Event(reb::EventType::kRequestTarget, reb::EncodeNativeRequestTargetPayload(empty))),
        "an invalid URL reports an empty target, not a guessed one");

  const auto mutate = [&](const char* name, const std::function<void(reb::EventRecord&)>& change,
                          const reb::EventRecord& base) {
    auto copy = base;
    change(copy);
    golden.emplace_back(name, copy);
    Check(!reb::IsValidEvent(copy), std::string("malformed target rejected: ") + name);
  };
  mutate("NUL inside prefix", [](auto& e) { e.inline_payload[20] = std::byte{0}; }, event);
  mutate("scheme", [](auto& e) { e.inline_payload[8] = std::byte{5}; }, event);
  mutate("retention unknown", [](auto& e) { e.inline_payload[9] = std::byte{6}; }, event);
  mutate("retained without artifact", [](auto& e) { e.header.artifact_id = 0; }, event);
  mutate("refused with artifact", [](auto& e) { e.inline_payload[9] = std::byte{4}; }, event);
  mutate("long target marked complete", [](auto& e) { e.inline_payload[9] = std::byte{0}; }, event);
  mutate("version", [](auto& e) { e.inline_payload[0] = std::byte{3}; }, event);
  mutate("version 1 with artifact", [](auto& e) { e.header.artifact_id = 1; }, legacy);
  mutate("version 1 with retention", [](auto& e) { e.inline_payload[9] = std::byte{4}; }, legacy);
  mutate("flags", [](auto& e) { e.header.flags = 1; }, event);
  mutate("parent", [](auto& e) { e.header.parent_event_id = 0; }, event);
  reb::NativeRequestTarget short_target;
  short_target.target_length = 3;
  std::copy_n("/ab", 3, short_target.prefix.begin());
  auto dirty =
      Event(reb::EventType::kRequestTarget, reb::EncodeNativeRequestTargetPayload(short_target));
  golden.emplace_back("short target", dirty);
  Check(reb::IsValidEvent(dirty), "short target valid");
  mutate("short target not retained", [](auto& e) { e.inline_payload[9] = std::byte{2}; }, dirty);
  dirty.inline_payload[12 + 3] = std::byte{'x'};
  golden.emplace_back("target dirty tail", dirty);
  Check(!reb::IsValidEvent(dirty), "bytes after the recorded target are rejected");
}

}  // namespace network_request_test
