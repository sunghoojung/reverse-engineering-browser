#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <functional>
#include <string>
#include <string_view>

#include "components/reverse_engineering_browser/common/native_network_response_body.h"
#include "components/reverse_engineering_browser/common/native_probe_event.h"
#include "network_request_test_support.hpp"
#include "reb/event.hpp"
#include "reb/network_response_body.hpp"

namespace network_request_test {

static_assert(static_cast<std::uint16_t>(reb::EventType::kResponseBody) ==
              static_cast<std::uint16_t>(reb::NativeProbeType::kResponseBody));
static_assert(reb::kResponseBodyPayloadVersion == reb::kNativeResponseBodyPayloadVersion);
static_assert(static_cast<std::uint8_t>(reb::ResponseBodyState::kNotCapturedDiskReserve) ==
              static_cast<std::uint8_t>(reb::NativeResponseBodyState::kNotCapturedDiskReserve));
static_assert(static_cast<std::uint8_t>(reb::ResponseBodyState::kBlockedByOrb) ==
              static_cast<std::uint8_t>(reb::NativeResponseBodyState::kBlockedByOrb));
static_assert(static_cast<std::uint8_t>(reb::ResponseBodyState::kPartial) ==
              static_cast<std::uint8_t>(reb::NativeResponseBodyState::kPartial));
static_assert(reb::kResponseBodyContentTypePresent == reb::kNativeResponseBodyContentTypePresent);
static_assert(reb::kResponseBodyCompletionUnobserved ==
              reb::kNativeResponseBodyCompletionUnobserved);
static_assert(reb::kResponseBodyShared == reb::kNativeResponseBodyShared);
static_assert(reb::kResponseBodySnapshotsWithheld == reb::kNativeResponseBodySnapshotsWithheld);

namespace {

reb::NativeResponseBodySummary ResponseSummary(const reb::NativeResponseBodyState state,
                                               const std::uint64_t body,
                                               const std::uint64_t captured = 0) {
  reb::NativeResponseBodySummary value;
  value.state = state;
  value.body_length = body;
  value.captured_length = captured;
  if (captured != 0) {
    value.sha256.fill(0xcd);
  }
  if (state == reb::NativeResponseBodyState::kPartial) {
    value.partial_index = 1;
  }
  reb::SetNativeResponseContentType("application/json", value);
  return value;
}

reb::EventRecord ResponseEvent(
    const reb::NativeResponseBodySummary& summary,
    const std::uint64_t artifact_id = 0,
    const std::uint16_t version = reb::kNativeResponseBodyPayloadVersion) {
  auto event = Event(reb::EventType::kResponseBody, reb::EncodeNativeResponseBodyPayload(summary));
  // Older records differ only in their version and the rules it selects.
  event.inline_payload[0] = static_cast<std::byte>(version);
  event.header.artifact_id = artifact_id;
  return event;
}

}  // namespace

void CheckResponseBodies() {
  using S = reb::NativeResponseBodyState;
  using Older = reb::ResponseBodyState;
  // Versions 1 and 2 kept at most this prefix of a body.
  constexpr std::uint64_t kCap = reb::kResponseBodyCaptureBytes;
  const auto older = [](const Older value) { return static_cast<S>(value); };
  reb::NativeResponseBodySummary full;
  full.state = S::kPartial;
  full.flags = 0x5a;
  full.content_type_length = 0x3f;
  full.coding_count = 3;
  full.body_length = 0x0102030405060708ULL;
  full.captured_length = 0x1112131415161718ULL;
  full.codings = {reb::NativeResponseCoding::kGzip, reb::NativeResponseCoding::kBrotli,
                  reb::NativeResponseCoding::kOther, reb::NativeResponseCoding::kZstd};
  full.partial_index = 0x2122;
  for (std::size_t i = 0; i < full.sha256.size(); ++i) {
    full.sha256[i] = static_cast<std::uint8_t>(0xc0 + i);
  }
  for (std::size_t i = 0; i < full.content_type.size(); ++i) {
    full.content_type[i] = static_cast<char>('a' + i % 26);
  }
  reb::ResponseBodyPayload decoded;
  Check(reb::DecodeResponseBodyPayload(reb::EncodeNativeResponseBodyPayload(full), decoded) &&
            decoded.protocol_version == 4 && decoded.payload_size == 128 && decoded.state == 3 &&
            decoded.flags == 0x5a && decoded.content_type_length == 0x3f &&
            decoded.coding_count == 3 && decoded.body_length == full.body_length &&
            decoded.captured_length == full.captured_length &&
            decoded.codings == std::array<std::uint8_t, 4>{1, 3, 15, 4} &&
            decoded.partial_index == 0x2122 && decoded.reserved0 == 0 &&
            decoded.sha256 == full.sha256 &&
            std::equal(decoded.content_type.begin(), decoded.content_type.end(),
                       full.content_type.begin()),
        "response body payload layout matches between overlay and core");

  const auto codings = [](std::string_view header) {
    reb::NativeResponseBodySummary value;
    reb::SetNativeResponseCodings(header, value);
    return value;
  };
  const auto two = codings(" gzip , BR ");
  Check(two.coding_count == 2 && two.codings[0] == reb::NativeResponseCoding::kGzip &&
            two.codings[1] == reb::NativeResponseCoding::kBrotli && two.flags == 0,
        "codings keep their order and case-insensitive names");
  const auto plain = codings("identity, , ");
  Check(plain.coding_count == 0 && plain.flags == 0, "identity and empty members are not codings");
  const auto many = codings("x-gzip,deflate,zstd,dcb,dcz");
  Check(many.coding_count == 4 && many.codings[0] == reb::NativeResponseCoding::kGzip &&
            many.codings[3] == reb::NativeResponseCoding::kDcb &&
            (many.flags & reb::kNativeResponseBodyCodingsOmitted) != 0,
        "a fifth coding is marked omitted");
  Check(codings("x-compress, aes128gcm").codings[1] == reb::NativeResponseCoding::kOther,
        "an unrecognized coding is kOther");

  struct Valid {
    const char* name;
    reb::NativeResponseBodySummary summary;
    std::uint64_t artifact_id;
    std::uint16_t version = reb::kNativeResponseBodyPayloadVersion;
  };
  auto shared = ResponseSummary(S::kCaptured, 900, 900);
  shared.flags |= reb::kNativeResponseBodyShared | reb::kNativeResponseBodyFromCache;
  auto encoded = ResponseSummary(S::kCaptured, 40, 40);
  reb::SetNativeResponseCodings("gzip, br", encoded);
  encoded.flags |= reb::kNativeResponseBodyStillEncoded | reb::kNativeResponseBodyServiceWorker;
  auto unobserved = ResponseSummary(S::kCaptured, 12, 12);
  unobserved.flags |= reb::kNativeResponseBodyCompletionUnobserved;
  // Bit 7: a snapshot the spacing allowed was withheld by the body's copy bound.
  auto withheld = ResponseSummary(S::kPartial, 300, 300);
  withheld.flags |= reb::kNativeResponseBodySnapshotsWithheld;
  auto withheld_end = ResponseSummary(S::kNotCapturedDiskReserve, 4096);
  withheld_end.flags |= reb::kNativeResponseBodySnapshotsWithheld;
  auto withheld_budget = ResponseSummary(older(Older::kNotCapturedSessionBudget), 4096);
  withheld_budget.flags |= reb::kNativeResponseBodySnapshotsWithheld;
  auto untyped = ResponseSummary(S::kNotModified, 0);
  untyped.flags = 0;
  untyped.content_type = {};
  untyped.content_type_length = 0;
  const Valid valid[] = {
      {"response captured", ResponseSummary(S::kCaptured, 900, 900), 911},
      {"response captured shared", shared, 911},
      {"response captured still encoded", encoded, 912},
      {"response captured unobserved completion", unobserved, 913},
      {"response captured past 16 MiB", ResponseSummary(S::kCaptured, kCap * 5, kCap * 5), 914},
      {"response partial", ResponseSummary(S::kPartial, 300, 300), 915},
      {"response partial past 16 MiB", ResponseSummary(S::kPartial, kCap + 1, kCap + 1), 916},
      {"response aborted prefix", ResponseSummary(S::kAborted, 2048, 2048), 917},
      {"response aborted past 16 MiB", ResponseSummary(S::kAborted, kCap * 3, kCap * 3), 917},
      {"response aborted nothing kept", ResponseSummary(S::kAborted, 0), 0},
      {"response cancelled prefix", ResponseSummary(S::kCancelled, 10, 10), 918},
      {"response cancelled before bytes", ResponseSummary(S::kCancelled, 0), 0},
      {"response empty", ResponseSummary(S::kEmpty, 0), 0},
      {"response not modified", untyped, 0},
      {"response redirected", ResponseSummary(S::kRedirected, 0), 0},
      {"response artifact unavailable", ResponseSummary(S::kNotCapturedArtifactUnavailable, 77), 0},
      {"response transfer refused", ResponseSummary(S::kNotCapturedTransferRefused, 0), 0},
      {"response disk reserve", ResponseSummary(S::kNotCapturedDiskReserve, 4096), 0},
      {"response blocked by ORB", ResponseSummary(S::kBlockedByOrb, 44), 0},
      {"response blocked by ORB, no size announced", ResponseSummary(S::kBlockedByOrb, 0), 0},
      {"response partial with snapshots withheld", withheld, 919},
      {"response refused with snapshots withheld", withheld_end, 0},
      {"response version 3", ResponseSummary(S::kCaptured, 900, 900), 911, 3},
      // Stored version 1 and 2 records keep their 16 MiB prefix, media choice
      // and session budget.
      {"response version 1", ResponseSummary(S::kCaptured, 900, 900), 911, 1},
      {"response version 2 truncated",
       ResponseSummary(older(Older::kCapturedTruncated), kCap + 5, kCap), 914, 2},
      {"response version 2 partial past cap", ResponseSummary(S::kPartial, kCap + 1, kCap), 916, 2},
      {"response version 2 aborted past cap", ResponseSummary(S::kAborted, kCap * 3, kCap), 917, 2},
      {"response version 2 type skipped", ResponseSummary(older(Older::kNotCapturedType), 0), 0, 2},
      {"response version 2 session budget",
       ResponseSummary(older(Older::kNotCapturedSessionBudget), 4096), 0, 2},
      {"response version 2 budget with snapshots withheld", withheld_budget, 0, 2},
      {"response version 1 session budget",
       ResponseSummary(older(Older::kNotCapturedSessionBudget), 4096), 0, 1},
  };
  for (const Valid& item : valid) {
    golden.emplace_back(item.name, ResponseEvent(item.summary, item.artifact_id, item.version));
    Check(reb::IsValidEvent(golden.back().second),
          std::string("valid response body state: ") + item.name);
  }

  using Mutation = std::function<void(reb::NativeResponseBodySummary&, reb::EventRecord&)>;
  struct Invalid {
    const char* name;
    reb::NativeResponseBodySummary base;
    std::uint64_t artifact_id;
    Mutation mutate;
    std::uint16_t version = reb::kNativeResponseBodyPayloadVersion;
  };
  const auto captured = ResponseSummary(S::kCaptured, 900, 900);
  const auto refused = ResponseSummary(S::kNotCapturedTransferRefused, 900);
  const auto summary = [](auto change) {
    return [change](reb::NativeResponseBodySummary& value, reb::EventRecord&) { change(value); };
  };
  const auto byte = [](std::size_t offset, std::byte value) {
    return [offset, value](reb::NativeResponseBodySummary&, reb::EventRecord& event) {
      event.inline_payload[offset] = value;
    };
  };
  const Invalid invalid[] = {
      {"response version 5", captured, 911, byte(0, std::byte{5})},
      {"response version 0", captured, 911, byte(0, std::byte{0})},
      {"response version 1 with bit 7", captured, 911,
       summary([](auto& value) { value.flags |= reb::kNativeResponseBodySnapshotsWithheld; }), 1},
      {"response reserved", captured, 911, byte(30, std::byte{1})},
      {"response state 0", captured, 911, byte(4, std::byte{0})},
      {"response state 15", refused, 0, byte(4, std::byte{15})},
      {"response blocked by ORB in version 3", ResponseSummary(S::kBlockedByOrb, 44), 0, {}, 3},
      {"response blocked by ORB with bytes", ResponseSummary(S::kBlockedByOrb, 44, 44), 911, {}},
      {"response truncated in version 3",
       ResponseSummary(older(Older::kCapturedTruncated), kCap + 5, kCap),
       914,
       {}},
      {"response type skipped in version 3",
       ResponseSummary(older(Older::kNotCapturedType), 0),
       0,
       {}},
      {"response session budget in version 3",
       ResponseSummary(older(Older::kNotCapturedSessionBudget), 4096),
       0,
       {}},
      {"response partial cut at 16 MiB in version 3",
       ResponseSummary(S::kPartial, kCap + 1, kCap),
       916,
       {}},
      {"response aborted cut at 16 MiB in version 3",
       ResponseSummary(S::kAborted, kCap * 3, kCap),
       917,
       {}},
      {"response captured without artifact", captured, 0, {}},
      {"response artifact without bytes", refused, 911, {}},
      {"response digest without bytes", refused, 0,
       summary([](auto& value) { value.sha256.fill(1); })},
      {"response bytes without digest", captured, 911,
       summary([](auto& value) { value.sha256 = {}; })},
      {"response captured past body", captured, 911,
       summary([](auto& value) { value.captured_length = 901; })},
      {"response captured short", captured, 911,
       summary([](auto& value) { value.captured_length = 899; })},
      {"response shared without artifact", refused, 0,
       summary([](auto& value) { value.flags |= reb::kNativeResponseBodyShared; })},
      {"response partial index on captured", captured, 911,
       summary([](auto& value) { value.partial_index = 1; })},
      {"response partial without index", ResponseSummary(S::kPartial, 30, 30), 911,
       summary([](auto& value) { value.partial_index = 0; })},
      {"response partial short", ResponseSummary(S::kPartial, 30, 29), 911, {}},
      {"response version 2 partial short of cap", ResponseSummary(S::kPartial, kCap + 1, kCap), 911,
       summary([](auto& value) { value.captured_length = kCap - 1; }), 2},
      {"response unobserved on aborted", ResponseSummary(S::kAborted, 0), 0,
       summary([](auto& value) { value.flags |= reb::kNativeResponseBodyCompletionUnobserved; })},
      {"response version 2 truncated under cap",
       ResponseSummary(older(Older::kCapturedTruncated), kCap, kCap),
       911,
       {},
       2},
      {"response version 2 disk reserve",
       ResponseSummary(S::kNotCapturedDiskReserve, 4096),
       0,
       {},
       2},
      {"response version 2 type skipped with length",
       ResponseSummary(older(Older::kNotCapturedType), 3),
       0,
       {},
       2},
      {"response empty with bytes", ResponseSummary(S::kEmpty, 0), 0,
       summary([](auto& value) { value.body_length = 3; })},
      {"response redirect with length", ResponseSummary(S::kRedirected, 0), 0,
       summary([](auto& value) { value.body_length = 3; })},
      {"response five codings", captured, 911, byte(7, std::byte{5})},
      {"response zero coding", captured, 911, summary([](auto& value) { value.coding_count = 1; })},
      {"response coding 8", captured, 911, summary([](auto& value) {
         value.coding_count = 1;
         value.codings[0] = static_cast<reb::NativeResponseCoding>(8);
       })},
      {"response coding past count", captured, 911,
       summary([](auto& value) { value.codings[0] = reb::NativeResponseCoding::kGzip; })},
      {"response codings omitted under four", captured, 911, summary([](auto& value) {
         value.flags |= reb::kNativeResponseBodyCodingsOmitted;
         value.coding_count = 1;
         value.codings[0] = reb::NativeResponseCoding::kGzip;
       })},
      {"response type without flag", captured, 911, summary([](auto& value) {
         value.flags =
             static_cast<std::uint8_t>(value.flags & ~reb::kNativeResponseBodyContentTypePresent);
       })},
      {"response unnormalized type", captured, 911, byte(64, std::byte{'A'})},
      {"response type dirty tail", captured, 911, byte(127, std::byte{'x'})},
      {"response envelope flags", captured, 911,
       [](auto&, reb::EventRecord& event) { event.header.flags = 1; }},
      {"response envelope status", captured, 911,
       [](auto&, reb::EventRecord& event) { event.header.status_code = 200; }},
      {"response envelope no parent", captured, 911,
       [](auto&, reb::EventRecord& event) { event.header.parent_event_id = 0; }},
  };
  for (const Invalid& item : invalid) {
    auto value = item.base;
    reb::EventRecord event = ResponseEvent(value, item.artifact_id, item.version);
    if (item.mutate) {
      item.mutate(value, event);
      // Summary mutations re-encode; payload and envelope mutations stand.
      const auto mutated = ResponseEvent(value, item.artifact_id, item.version);
      if (mutated.inline_payload !=
          ResponseEvent(item.base, item.artifact_id, item.version).inline_payload) {
        event.inline_payload = mutated.inline_payload;
      }
    }
    Check(!reb::IsValidEvent(event), std::string("invalid response body: ") + item.name);
    golden.emplace_back(item.name, event);
  }
}

}  // namespace network_request_test
