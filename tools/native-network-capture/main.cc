#include <algorithm>
#include <bit>
#include <cassert>
#include <iostream>
#include <set>
#include <string>
#include <tuple>
#include <vector>
#include "brave/components/reverse_engineering_browser/browser/native_factory_scope.h"
#include "brave/components/reverse_engineering_browser/browser/native_network_capture_sink.h"
#include "brave/components/reverse_engineering_browser/browser/native_tab_resolver.h"
#include "brave/components/reverse_engineering_browser/common/native_artifact_header.h"
#include "brave/components/reverse_engineering_browser/common/native_navigation_initiator_hook.h"
#include "brave/components/reverse_engineering_browser/common/native_network_headers.h"
#include "brave/components/reverse_engineering_browser/common/native_network_headers_hook.h"
#include "brave/components/reverse_engineering_browser/common/native_network_lifecycle.h"
#include "brave/components/reverse_engineering_browser/common/native_network_request.h"
#include "brave/components/reverse_engineering_browser/common/native_probe_queue.h"
#include "brave/components/reverse_engineering_browser/common/native_request_namespace.h"
#include "brave/components/reverse_engineering_browser/common/native_request_stack.h"
#include "chromium_stubs.h"
#include "crypto/hash.h"
#include "reb/event.hpp"
#include "reb/network_cookies.hpp"
#include "reb/network_headers.hpp"
#include "reb/network_request.hpp"
#include "reb/network_response_body.hpp"
#include "reb/tab_link.hpp"
namespace {
std::vector<reb::NativeProbeEvent> events;
reb::NativeProbeQueue queue;
// Every number any record offered to the session carried, kept for the whole
// run: a number the browser takes and never uses is "burned", which a
// completeness reader cannot tell from loss, so each taken number must be one
// of these.
std::set<std::uint64_t> offered_numbers;
void Emit(const reb::NativeProbeEvent& event) noexcept {
  offered_numbers.insert(event.header.sequence_number);
  events.push_back(event);
}
void Queue(const reb::NativeProbeEvent& event) noexcept {
  offered_numbers.insert(event.header.sequence_number);
  static_cast<void>(queue.TryPush(event));
}
std::string Payload(const reb::NativeProbeEvent& event) {
  return {reinterpret_cast<const char*>(event.inline_payload.data()), event.header.payload_size};
}
const reb::NativeProbeEvent& Last(reb::NativeProbeType type) {
  const auto found = std::find_if(events.rbegin(), events.rend(),
                                  [type](const auto& event) { return event.header.type == type; });
  assert(found != events.rend());
  return *found;
}
// Every record the browser produces must pass the broker's core validator.
bool AllValid() {
  return std::all_of(events.begin(), events.end(), [](const reb::NativeProbeEvent& event) {
    return reb::IsValidEvent(std::bit_cast<reb::EventRecord>(event));
  });
}
reb::RequestBodyPayload Body(const reb::NativeProbeEvent& event) {
  reb::RequestBodyPayload value;
  assert(event.header.type == reb::NativeProbeType::kRequestBody);
  assert(reb::DecodeRequestBodyPayload(event.inline_payload, value));
  return value;
}
reb::RequestTargetPayload Target(const reb::NativeProbeEvent& event) {
  reb::RequestTargetPayload value;
  assert(event.header.type == reb::NativeProbeType::kRequestTarget);
  assert(reb::DecodeRequestTargetPayload(event.inline_payload, value));
  return value;
}
std::shared_ptr<network::ResourceRequestBody> BytesBody(
    std::vector<std::vector<std::uint8_t>> parts) {
  auto body = std::make_shared<network::ResourceRequestBody>();
  for (auto& part : parts) {
    body->elements_mutable()->emplace_back(network::DataElementBytes(std::move(part)));
  }
  return body;
}
std::vector<std::uint8_t> Bytes(const std::string& text) {
  return {text.begin(), text.end()};
}
std::string Type(const reb::RequestBodyPayload& body) {
  return {body.content_type.data(), body.content_type_length};
}
using State = reb::RequestBodyState;
using Kind = reb::RequestBodyKind;

reb::HeaderBlockPayload Headers(const reb::NativeProbeEvent& event) {
  reb::HeaderBlockPayload value;
  assert(event.header.type == reb::NativeProbeType::kRequestHeaders ||
         event.header.type == reb::NativeProbeType::kResponseHeaders);
  assert(reb::DecodeHeaderBlockPayload(event.inline_payload, value));
  return value;
}
std::string Text(const std::vector<std::uint8_t>& bytes) {
  return {bytes.begin(), bytes.end()};
}
std::vector<network::mojom::HttpRawHeaderPairPtr> Raw(
    std::vector<std::pair<std::string, std::string>> pairs) {
  std::vector<network::mojom::HttpRawHeaderPairPtr> out;
  for (auto& [key, value] : pairs) {
    out.push_back(std::make_unique<network::mojom::HttpRawHeaderPair>(
        network::mojom::HttpRawHeaderPair{std::move(key), std::move(value)}));
  }
  return out;
}
std::size_t CountType(reb::NativeProbeType type) {
  return static_cast<std::size_t>(
      std::count_if(events.begin(), events.end(),
                    [type](const auto& event) { return event.header.type == type; }));
}
using HeaderState = reb::HeaderState;
constexpr auto kRaw = reb::NativeNetworkHeadersKind::kRawRequest;

// Test bodies, in their original order; the blank lines keep clang-format
// from sorting them.
#include "header_blocks_test.h"

#include "request_content_test.h"

#include "cookie_lists_test.h"

#include "cors_preflight_test.h"

// A navigation's request start names the renderer stack its loader noted.
void NavigationLinks() {
  auto& sink = reb::NativeNetworkCaptureSink::Get();
  events.clear();
  network::ResourceRequest request;
  request.devtools_request_id = "5E1F00D";
  const auto navigation = reb::NativeBrowserLoaderKind(0);
  assert(!reb::NotifyNativeNavigationInitiator("5E1F00D", 41, 9));
  sink.SetEmitter(Emit, 23, reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kNetwork), 200);
  assert(!reb::NotifyNativeNavigationInitiator("", 41, 9) &&
         !reb::NotifyNativeNavigationInitiator("5E1F00D", 0, 9) &&
         !reb::NotifyNativeNavigationInitiator("5E1F00D", 41, 0));
  assert(reb::NotifyNativeNavigationInitiator("5E1F00D", 41, 9));
  sink.RecordRequestStarted(300, 0, 0, 4, 5, 11, 12, request, navigation);
  const auto start = Last(reb::NativeProbeType::kRequestStarted);
  const auto link = Last(reb::NativeProbeType::kNavigationInitiatorLink);
  const auto payload = std::bit_cast<reb::NativeNavigationLinkPayload>(link.inline_payload);
  assert(link.header.parent_event_id == start.header.sequence_number &&
         link.header.request_id == 300 && link.header.tab_id == 4 && link.header.frame_id == 5 &&
         reb::IsValidNativeNavigationLinkPayload(payload) && payload.renderer_process_id == 41 &&
         payload.renderer_sequence == 9 && AllValid());
  // Taken once; a subresource with the same ID never links.
  sink.RecordRequestStarted(301, 0, 0, 4, 5, 11, 12, request, navigation);
  assert(reb::NotifyNativeNavigationInitiator("5E1F00D", 41, 10));
  sink.RecordRequestStarted(302, 0, 0, 4, 5, 11, 12, request);
  assert(CountType(reb::NativeProbeType::kNavigationInitiatorLink) == 1);
  // A navigation DevTools gave no ID has the loader's own, "reb-" and a token of
  // 32 digits, which the sink keeps.
  const std::string own = "reb-5E1F00D5E1F00D5E1F00D5E1F00D5E1F";
  request.devtools_request_id = own;
  assert(reb::NotifyNativeNavigationInitiator(own, 41, 12));
  sink.RecordRequestStarted(304, 0, 0, 4, 5, 11, 12, request, navigation);
  assert(CountType(reb::NativeProbeType::kNavigationInitiatorLink) == 2 &&
         Last(reb::NativeProbeType::kNavigationInitiatorLink).header.request_id == 304 &&
         request.devtools_request_id == own);
  request.devtools_request_id = "5E1F00D";
  // A new configuration forgets noted stacks; Network off observes nothing.
  sink.SetEmitter(Emit, 24, reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kNetwork), 200);
  sink.RecordRequestStarted(303, 0, 0, 4, 5, 11, 12, request, navigation);
  assert(CountType(reb::NativeProbeType::kNavigationInitiatorLink) == 2);
  sink.SetEmitter(Emit, 24, 1, 200);
  assert(!reb::NotifyNativeNavigationInitiator("5E1F00D", 41, 11));
  sink.SetEmitter(nullptr, 0, 0, 0);
  assert(!reb::NotifyNativeNavigationInitiator("5E1F00D", 41, 11));
  std::cout << "PASS native navigation links: disabled, malformed notes, one link per noted "
               "navigation start, never a subresource, an ID of the loader's own, configuration "
               "reset, Network off\n";
}
}  // namespace
// protocol/native-network-v3.md "Request owners and tabs": what a proxy factory
// counts, and the links a frameless browser record carries.
void FactoryOwners() {
  using Factory = reb::NativeUrlLoaderFactoryKind;
  const auto decide = [](Factory kind, std::string_view scheme, std::string_view host,
                         bool internal, reb::NativeFactoryPolicy policy = {}) {
    return reb::DecideNativeFactoryScope(static_cast<int>(kind), scheme, host, internal, policy);
  };
  const std::string extension(32, 'b');
  assert(decide(Factory::kDevTools, "devtools", "devtools", false).exclusion == 66);
  assert(decide(Factory::kServiceWorkerScript, "chrome-extension", extension, false).exclusion ==
         65);
  const auto recorded =
      decide(Factory::kServiceWorkerScript, "chrome-extension", extension, false, {false, true});
  assert(recorded.exclusion == 0 && recorded.owner.extension &&
         std::string_view(recorded.owner.extension->data(), 32) == extension);
  const auto renderer_issued = decide(Factory::kServiceWorkerSubResource, "chrome-extension",
                                      extension, false, {false, true});
  assert(renderer_issued.exclusion == 0 && !renderer_issued.owner.extension);
  assert(decide(Factory::kWorkerMainResource, "chrome-extension", "not-an-id", false, {false, true})
             .exclusion == 65);
  for (const Factory kind : {Factory::kDocumentSubResource, Factory::kWorkerSubResource,
                             Factory::kServiceWorkerSubResource, Factory::kWorkerMainResource}) {
    assert(decide(kind, "chrome", "newtab", true).exclusion == 67);
    assert(decide(kind, "chrome", "newtab", true, {true, false}).exclusion == 0);
  }
  // The new tab page navigating to a site starts the site's own document.
  assert(decide(Factory::kNavigation, "", "", true).exclusion == 0);
  assert(decide(Factory::kDocumentSubResource, "https", "a.test", false).exclusion == 0);

  // Each call is a new request's only decision, as the proxy makes it.
  std::uint32_t next_request = 1;
  const auto exclusion = [&next_request](const reb::NativeFactoryScope& scope, Factory kind,
                                         std::string_view scheme) {
    const auto value = reb::NativeProxyRequestExclusion(scope, static_cast<int>(kind), scheme,
                                                        {1, next_request++});
    return std::pair{value.exclusion_class, value.counted_here};
  };
  const reb::NativeFactoryScope plain;
  assert(exclusion(plain, Factory::kNavigation, "chrome") == std::pair(std::uint8_t{16}, true));
  assert(exclusion(plain, Factory::kNavigation, "devtools") == std::pair(std::uint8_t{19}, true));
  assert(exclusion(plain, Factory::kDocumentSubResource, "chrome-untrusted") ==
         std::pair(std::uint8_t{17}, false));
  assert(exclusion(plain, Factory::kNavigation, "https") == std::pair(std::uint8_t{0}, false));
  reb::NativeFactoryScope opted;
  opted.record_browser_internal = true;
  assert(exclusion(opted, Factory::kNavigation, "chrome").first == 0);
  reb::NativeFactoryScope webui;
  webui.exclusion = 67;
  assert(exclusion(webui, Factory::kDocumentSubResource, "https") ==
         std::pair(std::uint8_t{67}, true));
  reb::NativeFactoryScope extension_worker;
  extension_worker.exclusion = 65;
  assert(exclusion(extension_worker, Factory::kWorkerSubResource, "https").second == false);
  assert(exclusion(extension_worker, Factory::kServiceWorkerScript, "https").second == true);

  auto& sink = reb::NativeNetworkCaptureSink::Get();
  auto& resolver = reb::NativeTabResolver::Get();
  sink.SetEmitter(Emit, 31, reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kNetwork), 200);
  network::ResourceRequest request;
  const auto valid = [](const reb::NativeProbeEvent& event) {
    return reb::IsValidEvent(std::bit_cast<reb::EventRecord>(event));
  };
  const auto script = [&](std::uint64_t id, const reb::NativeBrowserRequestOwner& owner) {
    events.clear();
    sink.RecordRequestStarted(id, 0, 0, 0, 0, 11, 12, request,
                              reb::NativeLoaderKind::kServiceWorkerScript, owner);
    std::erase_if(events, [](const auto& event) {
      return event.header.type == reb::NativeProbeType::kRequestBody;
    });
  };
  // An update check of a version with two client tabs.
  resolver.ServiceWorkerControlleeAdded(70, "a", std::vector<std::uint32_t>{8});
  resolver.ServiceWorkerControlleeAdded(70, "b", std::vector<std::uint32_t>{5});
  script(300, {.service_worker_version = 70});
  assert(events.size() == 3 && events[0].header.tab_id == 0 &&
         events[1].header.type == reb::NativeProbeType::kTabSet && events[1].header.frame_id == 0 &&
         events[1].header.tab_id == 5);
  const auto& link = events[2].header;
  assert(link.type == reb::NativeProbeType::kRequestTabLink && link.request_id == 300 &&
         link.browser_context_id_high == 11 && link.browser_context_id_low == 12 &&
         link.initiator_process_id == 0 &&
         link.parent_event_id == events[0].header.sequence_number &&
         std::to_integer<int>(events[2].inline_payload[4]) == 3);
  assert(std::all_of(events.begin(), events.end(), valid));
  // A version with one client: the record names the tab, and the set is not sent again.
  resolver.ServiceWorkerControlleeAdded(71, "c", std::vector<std::uint32_t>{9});
  script(301, {.service_worker_version = 71});
  assert(events.size() == 3 && events[0].header.tab_id == 9 && events[2].header.tab_id == 9);
  script(302, {.service_worker_version = 71});
  assert(events.size() == 2 && events[1].header.type == reb::NativeProbeType::kRequestTabLink &&
         std::all_of(events.begin(), events.end(), valid));
  // A version the browser never saw a client of stays for the summary to report.
  script(303, {.service_worker_version = 72});
  assert(events.size() == 1 && events[0].header.tab_id == 0);
  // An extension's service-worker script, recorded by opt-in under its id.
  reb::NativeExtensionId id;
  assert(reb::ParseNativeExtensionId(extension, id));
  script(304, {.extension = id});
  assert(events.size() == 2 &&
         events[1].header.type == reb::NativeProbeType::kRequestExtensionLink &&
         events[1].header.request_id == 304 && events[1].header.tab_id == 0 &&
         std::to_integer<int>(events[1].inline_payload[4]) == 6 &&
         std::to_integer<char>(events[1].inline_payload[8]) == 'b' &&
         std::all_of(events.begin(), events.end(), valid));
  reb::NativeExtensionId bad;
  assert(!reb::ParseNativeExtensionId(std::string(32, 'q'), bad) &&
         !reb::ParseNativeExtensionId(std::string(31, 'a'), bad));
  // A version a page's register() installed links to that page as its registrant.
  resolver.ServiceWorkerJobStarted(73, true, 6, -1);
  script(305, {.service_worker_version = 73});
  assert(events.size() == 3 && events[0].header.tab_id == 6 &&
         events[1].header.type == reb::NativeProbeType::kTabSet &&
         std::to_integer<int>(events[2].inline_payload[4]) == 5 &&
         std::all_of(events.begin(), events.end(), valid));
  // An update with no caller takes the updated version's clients as its registrant.
  resolver.ServiceWorkerJobStarted(74, false, 0, 70);
  script(306, {.service_worker_version = 74});
  assert(events.size() == 3 && events[0].header.tab_id == 0 &&
         std::to_integer<int>(events[2].inline_payload[4]) == 5 &&
         std::to_integer<int>(events[2].inline_payload[16]) == 2 &&
         std::all_of(events.begin(), events.end(), valid));
  // A renderer-issued service-worker record is linked through its renderer record.
  events.clear();
  sink.RecordRequestStarted(307, 4, 123, 0, 0, 11, 12, request,
                            reb::NativeLoaderKind::kServiceWorkerSubresource,
                            {.service_worker_version = 70, .service_worker_without_caller = true});
  std::erase_if(events, [](const auto& event) {
    return event.header.type == reb::NativeProbeType::kRequestBody;
  });
  assert(events.size() == 1 && events[0].header.tab_id == 0);

  // Class 68: decided per request, from the version's page state.
  reb::NativeFactoryScope pageless;
  pageless.owner.service_worker_without_caller = true;
  pageless.owner.service_worker_version = 75;
  assert(exclusion(pageless, Factory::kServiceWorkerScript, "https") ==
         std::pair(std::uint8_t{68}, true));
  assert(exclusion(pageless, Factory::kServiceWorkerSubResource, "https") ==
         std::pair(std::uint8_t{68}, false));
  pageless.owner.service_worker_version = -1;
  assert(exclusion(pageless, Factory::kServiceWorkerScript, "https").first == 68);
  // A client that never committed still names a page; so does a caller or a client tab.
  pageless.owner.service_worker_version = 75;
  resolver.ServiceWorkerControlleeAdded(75, "uncommitted", std::vector<std::uint32_t>{});
  assert(exclusion(pageless, Factory::kServiceWorkerScript, "https").first == 0);
  pageless.owner.service_worker_version = 70;
  assert(exclusion(pageless, Factory::kServiceWorkerScript, "https").first == 0);
  pageless.owner.service_worker_version = 76;
  resolver.ServiceWorkerJobStarted(76, true, 0, -1);
  assert(exclusion(pageless, Factory::kServiceWorkerScript, "https").first == 0);
  pageless.owner.service_worker_version = 77;
  pageless.tab_id = 3;
  assert(exclusion(pageless, Factory::kServiceWorkerScript, "https").first == 0);
  pageless.tab_id = 0;
  pageless.owner.service_worker_without_caller = false;
  assert(exclusion(pageless, Factory::kServiceWorkerScript, "https").first == 0);
  // A registration whose earlier version had clients is not pageless.
  resolver.ServiceWorkerStarted(78, {0xb1, 0xb2}, {}, "https://scope.test/");
  resolver.ServiceWorkerControlleeAdded(78, "d", std::vector<std::uint32_t>{4});
  resolver.ServiceWorkerControlleeRemoved(78, "d");
  resolver.ServiceWorkerScope(79, "https://scope.test/");
  assert(!resolver.ServiceWorkerHasNoPage(79) && resolver.ServiceWorkerHasNoPage(80));
  // Class 69: a prefetch with no page is counted where the proxy sees it.
  reb::NativeFactoryScope prefetch;
  prefetch.exclusion = 69;
  assert(exclusion(prefetch, Factory::kPrefetch, "https") == std::pair(std::uint8_t{69}, true));
  sink.SetEmitter(nullptr, 0, 0, 0);
  events.clear();
  using Files = reb::NativeBodyFileAccess;
  assert(reb::DecideNativeBodyFileAccess(static_cast<int>(Factory::kNavigation)) ==
             Files::kNavigationValidated &&
         reb::DecideNativeBodyFileAccess(static_cast<int>(Factory::kDocumentSubResource)) ==
             Files::kRendererChecked &&
         reb::DecideNativeBodyFileAccess(static_cast<int>(Factory::kWorkerSubResource)) ==
             Files::kRendererChecked &&
         reb::DecideNativeBodyFileAccess(static_cast<int>(Factory::kServiceWorkerSubResource)) ==
             Files::kRendererChecked &&
         reb::DecideNativeBodyFileAccess(static_cast<int>(Factory::kDownload)) == Files::kRefused &&
         reb::DecideNativeBodyFileAccess(static_cast<int>(Factory::kWorkerMainResource)) ==
             Files::kRefused &&
         reb::DecideNativeBodyFileAccess(-1) == Files::kRefused);
  std::cout
      << "PASS native factory scope: DevTools, extension, WebUI and internal-scheme loads are "
         "counted where they are not recorded; frameless scripts link to clients, registrants or "
         "extensions; pageless service workers and prefetches are counted\n";
}

int main() {
  auto& sink = reb::NativeNetworkCaptureSink::Get();
  network::ResourceRequest request;
  auto start = [&] { sink.RecordRequestStarted(17, 9, 42, 3, 5, 11, 12, request); };
  start();
  assert(events.empty() && base::test_clock_reads == 0);
  assert(!sink.IsEnabled() && !reb::NativeNetworkCaptureSink::IsArmed() &&
         base::test_clock_reads == 0);
  content::BrowserContext owned(base::FilePath("/owned/Default"), false);
  content::BrowserContext other(base::FilePath("/other/Default"), false);
  content::BrowserContext system(base::FilePath("/owned/System Profile"), false);
  content::BrowserContext otr(base::FilePath("/owned/Default"), true);
  assert(!sink.IsOwnedContext(&owned));
  sink.SetOwnedProfilePath(base::FilePath("/owned/Default"));
  assert(sink.IsOwnedContext(&owned) && !sink.IsOwnedContext(&other));
  assert(!sink.IsOwnedContext(&system) && !sink.IsOwnedContext(&otr));
  assert(!sink.IsOwnedContext(nullptr));
  const auto mask = reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kNetwork);
  sink.SetEmitter(Emit, 22, mask, 200);
  assert(reb::NativeNetworkCaptureSink::IsArmed());
  reb::NativeNetworkLifecycle active(sink.generation());
  reb::NativeNetworkLifecycle disabled;
  assert(active.Open() && !disabled.Open() && !disabled.IsCurrent(sink.generation()));
  start();
  const auto* started = &Last(reb::NativeProbeType::kRequestStarted);
  assert(started->header.session_id == 22 && started->header.request_id == 17);
  assert(started->header.browser_context_id_high == 11 &&
         started->header.browser_context_id_low == 12);
  assert(started->header.tab_id == 3 && started->header.frame_id == 5);
  assert(Payload(*started) == "GET fixture.test" && started->header.scheme_class == 2);
  assert(Body(events.back()).state == static_cast<std::uint8_t>(State::kNoBody) && AllValid());
  request.originated_from_service_worker = true;
  request.resource_type = -1;
  start();
  started = &Last(reb::NativeProbeType::kRequestStarted);
  assert(started->header.resource_type == 0 && (started->header.flags & 4) != 0);
  request.method.assign(200, 'A');
  start();
  started = &Last(reb::NativeProbeType::kRequestStarted);
  assert(started->header.payload_size == 128 && (started->header.flags & 1) != 0);
  net::RedirectInfo redirect;
  network::mojom::URLResponseHead head;
  head.headers = std::make_shared<net::HttpResponseHeaders>();
  head.headers->code = 302;
  sink.RecordRequestRedirected(17, 9, 42, 3, 5, 11, 12, redirect, head);
  assert(events.back().header.status_code == 302 && Payload(events.back()) == "GET fixture.test");
  // Without its scheme a target that has no host would be nothing at all.
  for (const auto& [target, named] : std::initializer_list<std::pair<GURL, std::string_view>>{
           {{"myapp", "", "open"}, "GET myapp:"},
           {{"ftp", "files.test", "/x"}, "GET ftp://files.test"},
           {{"chrome", "settings", "/"}, "GET chrome://settings"},
           {{"data", "", "text/plain,x"}, "GET data:"},
           {{"", "", ""}, "GET "}}) {
    redirect.new_url = target;
    sink.RecordRequestRedirected(17, 9, 42, 3, 5, 11, 12, redirect, head);
    assert(Payload(events.back()) == named);
  }
  // A start spells out only the scheme its class does not say.
  request.method = "GET";
  for (const auto& [url, named, scheme_class] :
       std::initializer_list<std::tuple<GURL, std::string_view, int>>{
           {{"myapp", "", "open"}, "GET myapp:", 15},
           {{"ftp", "files.test", "/x"}, "GET ftp://files.test", 15},
           {{"data", "", "text/plain,x"}, "GET ", 5},
           {{"chrome", "settings", "/"}, "GET settings", 16}}) {
    request.url = url;
    start();
    started = &Last(reb::NativeProbeType::kRequestStarted);
    assert(Payload(*started) == named && started->header.scheme_class == scheme_class);
  }
  request.url = GURL();
  head.headers->code = 200;
  head.was_fetched_via_cache = true;
  head.was_fetched_via_service_worker = true;
  assert(sink.RecordResponseStarted(17, 9, 42, 3, 5, 11, 12, head) != 0);
  assert(events.back().header.status_code == 200 && (events.back().header.flags & 6) == 6);
  assert(sink.RecordResponseStarted(17, 9, 42, 3, 5, 11, 12, head, true) != 0);
  assert(Payload(events.back()) == "synthetic_shields; text/plain");
  network::URLLoaderCompletionStatus status;
  status.error_code = -3;
  if (active.Finish(sink.generation()))
    sink.RecordRequestCompleted(17, 9, 42, 3, 5, 11, 12, status, "proxy_destroyed");
  assert(Payload(events.back()) == "proxy_destroyed" && events.back().header.error_code == -3);
  sink.RecordRequestCompleted(17, 9, 42, 3, 5, 11, 12, status, {}, true);
  assert(Payload(events.back()) == "failed; redirect_not_followed");
  sink.RecordRequestCompleted(17, 9, 42, 3, 5, 11, 12, status, "blocked_by_shields", true);
  assert(Payload(events.back()) == "blocked_by_shields; redirect_not_followed" &&
         events.back().header.flags == 0 && events.back().header.error_code == -3);
  assert(events.back().header.type == reb::NativeProbeType::kRequestFailed);
  assert(!active.Open() && !active.Finish(sink.generation()) &&
         !active.IsCurrent(sink.generation()));
  reb::NativeNetworkLifecycle old(sink.generation());
  sink.SetEmitter(Emit, 22, mask, 200);
  assert(!old.IsCurrent(sink.generation()) && !old.Finish(sink.generation()));
  const auto before_expiry = events.size();
  base::test_now_ns = 200;
  start();
  assert(!sink.IsEnabled() && events.size() == before_expiry);
  base::test_now_ns = 100;
  sink.SetEmitter(Emit, 22, 1, 200, true);
  start();
  assert(!sink.IsEnabled() && events.size() == before_expiry);
  // A script waits for its answer's end in a session without this category too.
  auto& ends = reb::NativeArtifactCaptureSink::Get().ends;
  ends.clear();
  sink.RecordRequestCompleted(17, 9, 42, 3, 5, 11, 12, status);
  assert(events.size() == before_expiry && ends.size() == 1 && ends[0].first == 17 &&
         ends[0].second == -3);
  // Each admitted metadata-only start now produces its start and body records.
  sink.SetEmitter(Queue, 22, mask, 200);
  for (std::size_t i = 0; i < reb::kNativeProbeQueueCapacity + 7; ++i)
    start();
  assert(queue.DroppedCount() == reb::kNativeProbeQueueCapacity + 14);
  reb::NativeProbeEvent event;
  assert(queue.TryPop(event));
  const auto gap = reb::MakeNativeProbeGapEvent(event, queue.DroppedCount());
  assert(gap.header.type == reb::NativeProbeType::kGap);
  assert(reb::NativeProbeDropWeight(gap) == reb::kNativeProbeQueueCapacity + 14);
  assert(gap.header.tab_id == 0 && gap.header.request_id == 0);
  sink.SetEmitter(nullptr, 0, 0, 0);
  const auto reads = base::test_clock_reads;
  start();
  assert(base::test_clock_reads == reads);
  assert(reb::NativeRendererIssuedRequestId(2));
  assert(reb::NativeRendererIssuedRequestId(4));
  assert(reb::NativeRendererIssuedRequestId(6));
  for (const int browser_issued : {0, 1, 3, 5, 7, 8, 9}) {
    assert(!reb::NativeRendererIssuedRequestId(browser_issued));
  }
  std::cout
      << "PASS native network sink: disabled/expiry/category, owned profile, stable identity, "
         "synthetic/abort provenance, terminal-once/session rollover, truncation/queue loss\n";
  RequestContent();
  BodyReadWaits();
  RequestBodyNumbering();
  HeaderBlocks();
  LateHeaderBlocks();
  CookieLists();
  CorsPreflights();
  UnreportedCorsPreflights();
  NavigationLinks();
  FactoryOwners();
  // No path of the network sink, the response body capture or the tab links
  // took a browser sequence number it did not put on a record.
  const std::uint64_t taken = reb::NativeProbeSession::Get().Taken();
  assert(taken > 0);
  for (std::uint64_t number = 1; number <= taken; ++number) {
    assert(offered_numbers.contains(number));
  }
  std::cout << "PASS every one of the " << taken
            << " browser sequence numbers the network capture took is on a record it offered\n";
}
