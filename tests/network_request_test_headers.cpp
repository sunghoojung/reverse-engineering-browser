#include <cstddef>
#include <cstdint>
#include <functional>
#include <string>

#include "components/reverse_engineering_browser/common/native_network_cookies.h"
#include "components/reverse_engineering_browser/common/native_network_headers.h"
#include "network_request_test_support.hpp"
#include "reb/event.hpp"
#include "reb/network_cookies.hpp"
#include "reb/network_headers.hpp"

namespace network_request_test {
namespace {

reb::EventRecord HeaderEvent(const bool response,
                             const reb::NativeHeaderBlockSummary& summary,
                             const std::uint64_t artifact_id = 0) {
  auto event = Event(response ? reb::EventType::kResponseHeaders : reb::EventType::kRequestHeaders,
                     reb::EncodeNativeHeaderBlockPayload(summary));
  event.header.artifact_id = artifact_id;
  return event;
}

}  // namespace

// Every state and source of native-network-v3.md, valid and malformed, through
// the overlay encoder and the core decoder; each joins the golden.
void CheckHeaderBlocks() {
  using Source = reb::NativeHeaderSource;
  using State = reb::NativeHeaderState;
  const auto block = [](const Source source, const State state) {
    reb::NativeHeaderBlockSummary value;
    value.source = source;
    value.state = state;
    value.referrer_policy = source == Source::kBrowser ? 4 : 0;
    value.header_count = state == State::kEmpty ? 0 : 2;
    value.block_length = state == State::kEmpty ? 0
                         : state == State::kNotCapturedBlockLimit
                             ? static_cast<std::uint32_t>(reb::kNativeHeaderLengthUnrepresentable)
                             : 40;
    if (state != State::kNotCapturedBlockLimit) {
      value.sha256.fill(0xcd);
    }
    value.hop = 1;
    return value;
  };
  const auto response = [&block](const Source source, const State state) {
    auto value = block(source, state);
    value.referrer_policy = 0;
    value.status_code = source == Source::kEarlyHints ? 103 : 302;
    if (source == Source::kBrowser) {
      value.address_family = 6;
      value.remote_port = 443;
      value.remote_address.fill(0x20);
    }
    return value;
  };
  const auto add = [](const std::string& name, const reb::EventRecord& event, const bool valid) {
    golden.emplace_back(name, event);
    Check(reb::IsValidEvent(event) == valid, "header record verdict: " + name);
  };
  for (const State state :
       {State::kCaptured, State::kCapturedShared, State::kEmpty, State::kNotCapturedBlockLimit,
        State::kNotCapturedArtifactUnavailable, State::kNotCapturedTransferRefused,
        State::kNotCapturedSessionBudget, State::kNotCapturedUrl}) {
    const bool retained = state == State::kCaptured || state == State::kCapturedShared;
    const std::uint64_t artifact = retained ? 77 : 0;
    const std::string suffix = std::to_string(static_cast<unsigned>(state));
    add("request headers browser state " + suffix,
        HeaderEvent(false, block(Source::kBrowser, state), artifact), true);
    add("request headers network state " + suffix,
        HeaderEvent(false, block(Source::kNetwork, state), artifact), true);
    add("response headers browser state " + suffix,
        HeaderEvent(true, response(Source::kBrowser, state), artifact), true);
    add("response headers network state " + suffix,
        HeaderEvent(true, response(Source::kNetwork, state), artifact), true);
    add("response headers early hints state " + suffix,
        HeaderEvent(true, response(Source::kEarlyHints, state), artifact), true);
    add("header artifact disagrees with state " + suffix,
        HeaderEvent(false, block(Source::kBrowser, state), retained ? 0 : 77), false);
  }
  const auto captured = block(Source::kBrowser, State::kCaptured);
  const auto answered = response(Source::kBrowser, State::kCaptured);
  struct Bad {
    const char* name;
    bool response;
    std::function<void(reb::NativeHeaderBlockSummary&)> mutate;
  };
  const Bad bad[] = {
      {"request status", false, [](auto& v) { v.status_code = 200; }},
      {"request address", false, [](auto& v) { v.address_family = 4; }},
      {"request early hints source", false, [](auto& v) { v.source = Source::kEarlyHints; }},
      {"request browser without policy", false, [](auto& v) { v.referrer_policy = 0; }},
      {"request policy out of range", false, [](auto& v) { v.referrer_policy = 9; }},
      {"network request with policy", false,
       [](auto& v) {
         v.source = Source::kNetwork;
         v.referrer_policy = 1;
       }},
      {"source zero", false, [](auto& v) { v.source = static_cast<Source>(0); }},
      {"state zero", false, [](auto& v) { v.state = static_cast<State>(0); }},
      {"state nine", false, [](auto& v) { v.state = static_cast<State>(9); }},
      {"count without length", false, [](auto& v) { v.block_length = 0; }},
      {"length below five per header", false, [](auto& v) { v.block_length = 9; }},
      {"empty with headers", false, [](auto& v) { v.state = State::kEmpty; }},
      {"limit state under the limit", false,
       [](auto& v) {
         v.state = State::kNotCapturedBlockLimit;
         v.sha256 = {};
       }},
      {"limit state below the length ceiling", false,
       [](auto& v) {
         v.state = State::kNotCapturedBlockLimit;
         v.block_length = 400 * 1024;
         v.sha256 = {};
       }},
      {"captured at the length ceiling", false,
       [](auto& v) { v.block_length = reb::kHeaderLengthUnrepresentable; }},
      {"missing digest", false, [](auto& v) { v.sha256 = {}; }},
      {"response policy", true, [](auto& v) { v.referrer_policy = 1; }},
      {"network response address", true, [](auto& v) { v.source = Source::kNetwork; }},
      {"network response status below 100", true,
       [](auto& v) {
         v.source = Source::kNetwork;
         v.address_family = 0;
         v.remote_port = 0;
         v.remote_address = {};
         v.status_code = 42;
       }},
      {"response status above 999", true, [](auto& v) { v.status_code = 1000; }},
      {"response status below 100", true, [](auto& v) { v.status_code = 42; }},
      {"early hints status", true,
       [](auto& v) {
         v.source = Source::kEarlyHints;
         v.address_family = 0;
         v.remote_port = 0;
         v.remote_address = {};
         v.status_code = 200;
       }},
      {"early hints address", true,
       [](auto& v) {
         v.source = Source::kEarlyHints;
         v.status_code = 103;
       }},
      {"address family five", true, [](auto& v) { v.address_family = 5; }},
      {"IPv4 tail", true, [](auto& v) { v.address_family = 4; }},
      {"port without address", true,
       [](auto& v) {
         v.address_family = 0;
         v.remote_address = {};
       }},
  };
  for (const auto& item : bad) {
    auto value = item.response ? answered : captured;
    item.mutate(value);
    add(std::string("header ") + item.name, HeaderEvent(item.response, value, 77), false);
  }
  // Version 2 retains a block of any length; version 1 had a 320 KiB limit.
  auto long_block = captured;
  long_block.block_length = 400 * 1024;
  add("header captured past 320 KiB", HeaderEvent(false, long_block, 77), true);
  const auto version = [](reb::EventRecord event, const std::uint16_t number) {
    event.inline_payload[0] = static_cast<std::byte>(number & 0xffU);
    event.inline_payload[1] = static_cast<std::byte>(number >> 8U);
    return event;
  };
  add("header version 1 captured past 320 KiB", version(HeaderEvent(false, long_block, 77), 1),
      false);
  add("header version 1 captured", version(HeaderEvent(false, captured, 77), 1), true);
  auto v1_limited = block(Source::kBrowser, State::kNotCapturedBlockLimit);
  v1_limited.block_length = 400 * 1024;
  add("header version 1 past its 320 KiB limit", version(HeaderEvent(false, v1_limited, 0), 1),
      true);
  add("header version 3", version(HeaderEvent(false, captured, 77), 3), false);
  auto unparsed = answered;
  unparsed.status_code = 0;
  add("response status unparsed", HeaderEvent(true, unparsed, 77), true);
  auto received = unparsed;
  received.source = reb::NativeHeaderSource::kNetwork;
  received.address_family = 0;
  received.remote_port = 0;
  received.remote_address = {};
  add("network response status unparsed", HeaderEvent(true, received, 77), true);
  auto ipv4 = answered;
  ipv4.address_family = 4;
  ipv4.remote_address = {127, 0, 0, 1};
  add("response IPv4 endpoint", HeaderEvent(true, ipv4, 77), true);
  auto event = HeaderEvent(false, captured, 77);
  event.inline_payload[44] = std::byte{1};
  add("header reserved word", event, false);
  event = HeaderEvent(false, captured, 77);
  event.inline_payload[127] = std::byte{1};
  add("header reserved tail", event, false);
  event = HeaderEvent(false, captured, 77);
  event.header.status_code = 200;
  add("header envelope status", event, false);
  event = HeaderEvent(false, captured, 77);
  event.header.parent_event_id = event.header.sequence_number;
  add("header parent not earlier", event, false);
  event = HeaderEvent(false, captured, 77);
  event.inline_payload[0] = std::byte{0};
  add("header payload version", event, false);
}

// Cookie lists and script cookie records ("Cookies" in native-network-v3.md),
// through the overlay encoders and the core decoders; each joins the golden.
void CheckCookies() {
  using State = reb::NativeHeaderState;
  const auto add = [](const std::string& name, const reb::EventRecord& event, const bool valid) {
    golden.emplace_back(name, event);
    Check(reb::IsValidEvent(event) == valid, "cookie record verdict: " + name);
  };
  const auto list = [](const reb::NativeCookieDirection direction, const State state) {
    reb::NativeCookieListSummary value;
    value.direction = direction;
    value.state = state;
    value.cookie_count = state == State::kEmpty ? 0 : 2;
    value.blocked_count = state == State::kEmpty ? 0 : 1;
    value.list_length = state == State::kEmpty ? 0
                        : state == State::kNotCapturedBlockLimit
                            ? static_cast<std::uint32_t>(reb::kNativeHeaderLengthUnrepresentable)
                            : 200;
    if (state != State::kNotCapturedBlockLimit) {
      value.sha256.fill(0xab);
    }
    value.hop = 2;
    value.unattributed_lists = 1;
    return value;
  };
  const auto list_event = [](const reb::NativeCookieListSummary& value,
                             const std::uint64_t artifact) {
    auto event = Event(reb::EventType::kCookieList, reb::EncodeNativeCookieListPayload(value));
    event.header.artifact_id = artifact;
    return event;
  };
  for (const State state :
       {State::kCaptured, State::kCapturedShared, State::kEmpty, State::kNotCapturedBlockLimit,
        State::kNotCapturedArtifactUnavailable, State::kNotCapturedTransferRefused,
        State::kNotCapturedSessionBudget, State::kNotCapturedUrl}) {
    const bool retained = state == State::kCaptured || state == State::kCapturedShared;
    const std::string suffix = std::to_string(static_cast<unsigned>(state));
    add("cookie list sent state " + suffix,
        list_event(list(reb::NativeCookieDirection::kSent, state), retained ? 78 : 0), true);
    add("cookie list received state " + suffix,
        list_event(list(reb::NativeCookieDirection::kReceived, state), retained ? 78 : 0), true);
    add("cookie list artifact disagrees with state " + suffix,
        list_event(list(reb::NativeCookieDirection::kSent, state), retained ? 0 : 78), false);
  }
  const auto captured = list(reb::NativeCookieDirection::kSent, State::kCaptured);
  struct BadList {
    const char* name;
    std::function<void(reb::NativeCookieListSummary&)> mutate;
  };
  const BadList bad_lists[] = {
      {"direction zero", [](auto& v) { v.direction = static_cast<reb::NativeCookieDirection>(0); }},
      {"direction three",
       [](auto& v) { v.direction = static_cast<reb::NativeCookieDirection>(3); }},
      {"state nine", [](auto& v) { v.state = static_cast<State>(9); }},
      {"blocked above count", [](auto& v) { v.blocked_count = 3; }},
      {"count without length", [](auto& v) { v.list_length = 0; }},
      {"length below one entry each", [](auto& v) { v.list_length = 143; }},
      {"captured at the length ceiling",
       [](auto& v) { v.list_length = reb::kHeaderLengthUnrepresentable; }},
      {"limit state below the length ceiling",
       [](auto& v) {
         v.state = State::kNotCapturedBlockLimit;
         v.list_length = 3U * 1024U * 1024U;
         v.sha256 = {};
       }},
      {"missing digest", [](auto& v) { v.sha256 = {}; }},
      {"empty with cookies", [](auto& v) { v.state = State::kEmpty; }},
  };
  for (const auto& item : bad_lists) {
    auto value = captured;
    item.mutate(value);
    add(std::string("cookie list ") + item.name, list_event(value, 78), false);
  }
  auto minimal = captured;
  minimal.list_length = 144;
  add("cookie list minimal length", list_event(minimal, 78), true);
  // Version 2 retains a list of any length; version 1 had a 2 MiB limit.
  auto long_list = captured;
  long_list.list_length = 3U * 1024U * 1024U;
  add("cookie list captured past 2 MiB", list_event(long_list, 78), true);
  const auto version = [](reb::EventRecord record, const std::uint16_t number) {
    record.inline_payload[0] = static_cast<std::byte>(number & 0xffU);
    record.inline_payload[1] = static_cast<std::byte>(number >> 8U);
    return record;
  };
  add("cookie list version 1 captured past 2 MiB", version(list_event(long_list, 78), 1), false);
  add("cookie list version 1 captured", version(list_event(captured, 78), 1), true);
  auto v1_limited = list(reb::NativeCookieDirection::kSent, State::kNotCapturedBlockLimit);
  v1_limited.list_length = 3U * 1024U * 1024U;
  add("cookie list version 1 past its 2 MiB limit", version(list_event(v1_limited, 0), 1), true);
  add("cookie list version 3", version(list_event(captured, 78), 3), false);
  auto event = list_event(captured, 78);
  event.inline_payload[6] = std::byte{1};
  add("cookie list reserved word", event, false);
  event = list_event(captured, 78);
  event.inline_payload[127] = std::byte{1};
  add("cookie list reserved tail", event, false);
  event = list_event(captured, 78);
  event.header.parent_event_id = 0;
  add("cookie list without parent", event, false);

  const auto script = [](const reb::NativeScriptCookieApi api) {
    reb::NativeScriptCookieSummary value;
    value.api = api;
    const bool write = api == reb::NativeScriptCookieApi::kDocumentCookieSet ||
                       api == reb::NativeScriptCookieApi::kCookieStoreSet ||
                       api == reb::NativeScriptCookieApi::kCookieStoreDelete;
    value.name_length = 3;
    value.name_prefix = {'s', 'i', 'd'};
    value.value_length = write ? 6 : 0;
    value.count = write ? 1 : 4;
    value.string_length = api == reb::NativeScriptCookieApi::kDocumentCookieSet   ? 20
                          : api == reb::NativeScriptCookieApi::kDocumentCookieGet ? 64
                                                                                  : 0;
    if (write) {
      value.value_sha256.fill(0x5a);
    }
    value.frame = {1, 0, 0, 77, 1234, 0};
    value.flags = reb::kNativeScriptCookieFrameRecorded;
    value.thread = 1;  // the document main thread
    return value;
  };
  const auto script_event = [](const reb::NativeScriptCookieSummary& value) {
    auto record = Event(reb::EventType::kScriptCookie, reb::EncodeNativeScriptCookiePayload(value));
    record.header.request_id = 0;
    record.header.parent_event_id = 0;
    record.header.frame_id = 9;
    return record;
  };
  for (const auto api :
       {reb::NativeScriptCookieApi::kDocumentCookieSet,
        reb::NativeScriptCookieApi::kDocumentCookieGet, reb::NativeScriptCookieApi::kCookieStoreSet,
        reb::NativeScriptCookieApi::kCookieStoreGet, reb::NativeScriptCookieApi::kCookieStoreGetAll,
        reb::NativeScriptCookieApi::kCookieStoreDelete}) {
    add("script cookie api " + std::to_string(static_cast<unsigned>(api)),
        script_event(script(api)), true);
  }
  const auto set = script(reb::NativeScriptCookieApi::kDocumentCookieSet);
  const auto get = script(reb::NativeScriptCookieApi::kDocumentCookieGet);
  auto value = set;
  value.flags = 0;
  value.frame = {};
  add("script cookie without frame", script_event(value), true);
  value = set;
  value.name_length = 30;
  value.string_length = 40;
  value.name_prefix.fill('n');
  value.flags |= reb::kNativeScriptCookieNameTruncated;
  add("script cookie long name", script_event(value), true);
  value = set;
  value.stack_digest.fill(0x11);
  value.flags |= reb::kNativeScriptCookieStackRecorded;
  add("script cookie with stack", script_event(value), true);
  // Version 3: a document.cookie read is a nameless read record, whose offset
  // 16 counts the names no name record counts, plus one record per name.
  const auto read_record = [&get] {
    auto read = get;
    read.name_length = 0;
    read.name_prefix = {};
    read.flags |= reb::kNativeScriptCookieReadRecord;
    read.unrecorded_names = 7;
    return read;
  }();
  event = script_event(read_record);
  add("script cookie read record", event, true);
  reb::ScriptCookiePayload decoded;
  Check(reb::DecodeScriptCookiePayload(event.inline_payload, decoded) &&
            decoded.value_length == 7 && reb::IsScriptCookieReadRecord(decoded),
        "a read record carries its unrecorded names at offset 16");
  value = read_record;
  value.flags |= reb::kNativeScriptCookieTableFull;
  value.count = 1;
  add("script cookie read table full", script_event(value), true);
  value = get;
  value.name_length = 0;
  value.name_prefix = {};
  add("script cookie empty name read", script_event(value), true);
  // Version 1 and 2 reads were the whole jar, with no name record.
  event = script_event(get);
  event.inline_payload[0] = std::byte{2};
  add("script cookie version 2 read", event, true);
  event = script_event(read_record);
  event.inline_payload[0] = std::byte{2};
  add("script cookie version 2 read record flag", event, false);
  // Version 2 names the isolate: a service worker's cookieStore write names
  // the worker by its context ID as frame_id.
  value = script(reb::NativeScriptCookieApi::kCookieStoreSet);
  value.thread = 4;  // a service worker
  value.stack_digest.fill(0x22);
  value.flags |= reb::kNativeScriptCookieStackRecorded;
  event = script_event(value);
  event.header.frame_id = 0x5157;
  add("script cookie service worker", event, true);
  event.header.frame_id = 0;
  add("script cookie service worker without its context ID", event, false);
  value = set;
  value.thread = 0;
  value.flags = 0;
  value.frame = {};
  add("script cookie thread not named", script_event(value), true);
  // Version 1 records, written before the thread byte, read as the document's.
  event = script_event(set);
  event.inline_payload[0] = std::byte{1};
  event.inline_payload[6] = std::byte{0};
  add("script cookie version 1", event, true);
  event.inline_payload[6] = std::byte{1};
  add("script cookie version 1 thread byte", event, false);
  struct BadScript {
    const char* name;
    reb::NativeScriptCookieSummary base;
    std::function<void(reb::NativeScriptCookieSummary&)> mutate;
  };
  const BadScript bad_scripts[] = {
      {"api zero", set, [](auto& v) { v.api = static_cast<reb::NativeScriptCookieApi>(0); }},
      {"api seven", set, [](auto& v) { v.api = static_cast<reb::NativeScriptCookieApi>(7); }},
      {"write count two", set, [](auto& v) { v.count = 2; }},
      {"read count zero", get, [](auto& v) { v.count = 0; }},
      {"write without digest", set, [](auto& v) { v.value_sha256 = {}; }},
      {"read with digest", get, [](auto& v) { v.value_sha256.fill(1); }},
      {"read with value", get, [](auto& v) { v.value_length = 1; }},
      {"short set string", set, [](auto& v) { v.string_length = 8; }},
      {"store string length", script(reb::NativeScriptCookieApi::kCookieStoreSet),
       [](auto& v) { v.string_length = 9; }},
      {"long name unmarked", set,
       [](auto& v) {
         v.name_length = 30;
         v.string_length = 40;
       }},
      {"short name marked", set, [](auto& v) { v.flags |= reb::kNativeScriptCookieNameTruncated; }},
      {"name tail dirty", set, [](auto& v) { v.name_prefix[10] = 'x'; }},
      {"frame flag without frame", set, [](auto& v) { v.frame = {}; }},
      {"frame without flag", set, [](auto& v) { v.flags = 0; }},
      {"frame kind three", set, [](auto& v) { v.frame.kind = 3; }},
      {"frame combinator", set, [](auto& v) { v.frame.combinator = 1; }},
      {"stack without flag", set, [](auto& v) { v.stack_digest.fill(1); }},
      {"stack flag without digest", set,
       [](auto& v) { v.flags |= reb::kNativeScriptCookieStackRecorded; }},
      {"table full write", set, [](auto& v) { v.flags |= reb::kNativeScriptCookieTableFull; }},
      {"unknown flag", set, [](auto& v) { v.flags |= 0x20; }},
      {"read record on a write", set,
       [](auto& v) { v.flags |= reb::kNativeScriptCookieReadRecord; }},
      {"read record on a store read", script(reb::NativeScriptCookieApi::kCookieStoreGet),
       [](auto& v) { v.flags |= reb::kNativeScriptCookieReadRecord; }},
      {"read record with a name", get,
       [](auto& v) { v.flags |= reb::kNativeScriptCookieReadRecord; }},
      {"name read table full", get, [](auto& v) { v.flags |= reb::kNativeScriptCookieTableFull; }},
      {"name read shorter than its name", get, [](auto& v) { v.string_length = 2; }},
      {"thread five", set, [](auto& v) { v.thread = 5; }},
      {"frame without thread", set, [](auto& v) { v.thread = 0; }},
  };
  for (const auto& item : bad_scripts) {
    value = item.base;
    item.mutate(value);
    add(std::string("script cookie ") + item.name, script_event(value), false);
  }
  event = script_event(set);
  event.header.request_id = 17;
  add("script cookie with request", event, false);
  event = script_event(set);
  event.header.parent_event_id = 3;
  add("script cookie with parent", event, false);
  event = script_event(set);
  event.inline_payload[7] = std::byte{1};
  add("script cookie reserved byte", event, false);
}

}  // namespace network_request_test
