// CORS preflights through the production network sink and headers hook. Included
// by main.cc inside its anonymous namespace, after the shared helpers it uses.
#pragma once

struct PreflightCalls final {
  explicit PreflightCalls(std::string name) : id(std::move(name)) {
    info.url = GURL("https", "api.test", "/items");
    asked.SetHeader("Access-Control-Request-Method", "PUT");
  }
  void Request(const std::string& asking) const {
    reb::NativeCorsPreflight preflight = At(reb::NativeCorsPreflight::Stage::kRequest);
    preflight.asking_id = asking;
    preflight.request = &info;
    preflight.request_headers = &asked;
    reb::NotifyNativeCorsPreflight(preflight);
  }
  void Response(const int code) const {
    network::mojom::URLResponseHeadDevToolsInfo head;
    head.headers = std::make_shared<net::HttpResponseHeaders>();
    head.headers->code = code;
    head.encoded_data_length = 180;
    head.emitted_extra_info = true;
    reb::NativeCorsPreflight preflight = At(reb::NativeCorsPreflight::Stage::kResponse);
    preflight.response = &head;
    reb::NotifyNativeCorsPreflight(preflight);
  }
  void End(const int error) const {
    const network::URLLoaderCompletionStatus status(error);
    reb::NativeCorsPreflight preflight = At(reb::NativeCorsPreflight::Stage::kCompleted);
    preflight.status = &status;
    reb::NotifyNativeCorsPreflight(preflight);
  }
  // GCC refuses a designated initializer that leaves a field out.
  [[nodiscard]] reb::NativeCorsPreflight At(const reb::NativeCorsPreflight::Stage stage) const {
    reb::NativeCorsPreflight preflight;
    preflight.stage = stage;
    preflight.id = id;
    return preflight;
  }
  void RawRequest() const {
    reb::NotifyNativeNetworkHeaders(kRaw, id, Raw({{"origin", "https://shop.test"}}),
                                    {.sent = &sent});
  }
  void RawResponse() const {
    reb::NotifyNativeNetworkHeaders(reb::NativeNetworkHeadersKind::kRawResponse, id,
                                    Raw({{"access-control-allow-methods", "PUT"}}),
                                    {.received = &received}, 204);
  }

  std::string id;
  network::mojom::URLRequestDevToolsInfo info;
  net::HttpRequestHeaders asked;
  std::vector<net::CookieWithAccessResult> sent;
  std::vector<net::CookieAndLineWithAccessResult> received;
};

// protocol/native-network-v3.md "CORS preflights".
void CorsPreflights() {
  auto& sink = reb::NativeNetworkCaptureSink::Get();
  auto& excluded = reb::NativeProbeSession::Get().excluded;
  auto& bodies = reb::NativeResponseBodyCapture::Get();
  const auto mask = reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kNetwork);
  base::test_now_ns = 100;
  events.clear();
  excluded.clear();
  const auto ask = [&](const std::uint64_t id, const reb::NativeBrowserRequestOwner& owner = {}) {
    network::ResourceRequest request;
    request.method = "PUT";
    request.url = GURL("https", "api.test", "/items");
    sink.RecordRequestStarted(id, 6, 42, 4, 5, 11, 12, request,
                              reb::NativeLoaderKind::kDocumentSubresource, owner);
    sink.AssignNetworkHeadersId(id, request);
    return Last(reb::NativeProbeType::kRequestStarted).header;
  };
  const auto end = [&](const std::uint64_t id) {
    sink.RecordRequestCompleted(id, 6, 42, 4, 5, 11, 12, network::URLLoaderCompletionStatus());
  };
  // Every record of one preflight, in order, and nothing of another request.
  const auto of = [](const std::uint64_t request) {
    std::vector<reb::NativeProbeType> types;
    for (const auto& event : events) {
      if (event.header.request_id == request) {
        types.push_back(event.header.type);
      }
    }
    return types;
  };
  using Type = reb::NativeProbeType;

  // No session: one load of the hook, and no clock.
  sink.SetEmitter(nullptr, 0, 0, 0);
  assert(!reb::NativeCorsPreflightsObserved());
  const auto reads = base::test_clock_reads;
  PreflightCalls("OFF").Request("reb-0000000000000001");
  assert(events.empty() && excluded.empty() && base::test_clock_reads == reads);

  // Without content capture a request has no ID that could name it.
  sink.SetEmitter(Emit, 40, mask, 200);
  static_cast<void>(ask(700));
  PreflightCalls("METADATA").Request("");
  assert(excluded == std::vector<std::uint8_t>{72} && CountType(Type::kRequestStarted) == 1);
  excluded.clear();

  // A row of its own: the asking request's tab and frame, no renderer, and the
  // number of the start it was sent for.
  sink.SetEmitter(Emit, 40, mask, 200, true);
  events.clear();
  bodies.noted.clear();
  bodies.completions.clear();
  const auto asking = ask(701);
  const PreflightCalls answered("ANSWERED");
  answered.Request("reb-00000000000002bd");
  answered.RawRequest();
  answered.Response(204);
  answered.RawResponse();
  answered.End(0);
  const auto row = Last(Type::kRequestStarted);
  assert(row.header.loader_kind == 11 && row.header.parent_event_id == asking.sequence_number &&
         reb::IsNativePreflightRequest(row.header.request_id) &&
         row.header.request_id < (std::uint64_t{1} << 53U) && row.header.tab_id == 4 &&
         row.header.frame_id == 5 && row.header.browser_context_id_high == 11 &&
         row.header.initiator_process_id == 0 && row.header.initiator_request_id == 0 &&
         Payload(row) == "OPTIONS api.test");
  assert((of(row.header.request_id) ==
          std::vector{Type::kRequestStarted, Type::kRequestTarget, Type::kRequestBody,
                      Type::kRequestHeaders, Type::kRequestHeaders, Type::kCookieList,
                      Type::kResponseStarted, Type::kResponseHeaders, Type::kResponseHeaders,
                      Type::kCookieList, Type::kRequestCompleted}));
  assert(Last(Type::kResponseStarted).header.status_code == 204);
  const auto& done = Last(Type::kRequestCompleted);
  assert(done.header.request_id == row.header.request_id &&
         done.header.encoded_data_length == 180 && done.header.error_code == 0);
  // The network service drops a preflight's body unread, so none is claimed.
  assert(bodies.noted.empty() && AllValid() && excluded.empty());
  // The asking request goes on under its own ID.
  end(701);
  assert(base::SequencedTaskRunner::delayed.empty());

  // One that got no answer fails with the network's own error.
  static_cast<void>(ask(702));
  const PreflightCalls refused("REFUSED");
  refused.Request("reb-00000000000002be");
  refused.End(-102);
  assert(Last(Type::kRequestFailed).header.error_code == -102 &&
         reb::IsNativePreflightRequest(Last(Type::kRequestFailed).header.request_id));
  // The end that follows names nothing.
  const auto before = events.size();
  refused.End(-102);
  refused.Response(200);
  assert(events.size() == before);

  // The raw blocks come on another pipe, so they can be here first.
  static_cast<void>(ask(703));
  const PreflightCalls early("EARLY");
  events.clear();
  early.RawRequest();
  early.RawResponse();
  assert(events.empty());
  early.Request("reb-00000000000002bf");
  early.Response(200);
  early.End(0);
  const auto early_id = Last(Type::kRequestStarted).header.request_id;
  assert(CountType(Type::kCookieList) == 2 && std::ranges::all_of(events, [&](const auto& event) {
           return event.header.request_id == early_id;
         }));
  assert(AllValid());
  // Nothing of either pipe counts as a block with no request.
  events.clear();
  static_cast<void>(ask(704));
  assert(Headers(Last(Type::kRequestHeaders)).unattributed_blocks == 0);

  // The page gave up: the network service reports nothing more, so the row ends
  // after a wait in which its own end may still come.
  const PreflightCalls dropped("DROPPED");
  const PreflightCalls trailing("TRAILING");
  dropped.Request("reb-00000000000002c0");
  const auto dropped_id = Last(Type::kRequestStarted).header.request_id;
  trailing.Request("reb-00000000000002c0");
  events.clear();
  end(704);
  trailing.End(0);
  assert(base::SequencedTaskRunner::delayed.size() == 1 &&
         base::SequencedTaskRunner::RunDelayed() == 1);
  assert(events.size() == 3 && events[1].header.type == Type::kRequestCompleted &&
         events[2].header.type == Type::kRequestFailed &&
         events[2].header.request_id == dropped_id && Payload(events[2]) == "proxy_destroyed" &&
         AllValid());
  // The notification itself can trail the asking request's end too.
  static_cast<void>(ask(705));
  end(705);
  PreflightCalls("LATE").Request("reb-00000000000002c1");
  assert(base::SequencedTaskRunner::RunDelayed() == 1 &&
         Last(Type::kRequestFailed).header.request_id > dropped_id);

  // A service worker's preflight links to the pages its worker's requests do,
  // and an extension worker's names the extension.
  events.clear();
  reb::NativeBrowserRequestOwner extension;
  reb::NativeExtensionId id;
  assert(reb::ParseNativeExtensionId(std::string(32, 'b'), id));
  extension.renderer_extension = id;
  static_cast<void>(ask(706, extension));
  assert(CountType(Type::kRequestExtensionLink) == 0);
  PreflightCalls("EXTENSION").Request("reb-00000000000002c2");
  assert(CountType(Type::kRequestExtensionLink) == 1 && AllValid());

  // One sent for a request this session does not record is counted.
  excluded.clear();
  PreflightCalls("STRANGER").Request("reb-0000000000009999");
  assert(excluded == std::vector<std::uint8_t>{72});

  // Nothing reports a shared worker's preflights, so its requests that ask for
  // one are counted; a dedicated worker's come with a frame.
  excluded.clear();
  const auto worker = [&](const std::uint64_t frame, const std::string& method,
                          const std::string& header, const std::string& value) {
    network::ResourceRequest request;
    request.method = method;
    request.url = GURL("https", "api.test", "/items");
    request.mode = network::mojom::RequestMode::kCors;
    request.request_initiator = url::Origin("shop.test");
    request.headers.SetHeader(header, value);
    sink.RecordRequestStarted(707, 6, 42, 0, frame, 11, 12, request,
                              reb::NativeLoaderKind::kWorkerSubresource);
    return std::exchange(excluded, {}).size();
  };
  assert(worker(0, "PUT", "Accept", "*/*") == 1 && worker(5, "PUT", "Accept", "*/*") == 0);
  assert(worker(0, "GET", "X-Trace", "1") == 1 && worker(0, "GET", "Accept", "*/*") == 0);
  assert(worker(0, "POST", "Content-Type", "application/json") == 1 &&
         worker(0, "POST", "Content-Type", "text/plain") == 0 &&
         worker(0, "GET", "Accept", std::string(1025, 'a')) == 1 &&
         worker(0, "GET", "Cookie", "a=1") == 0);

  sink.SetEmitter(nullptr, 0, 0, 0, true);
  std::cout << "PASS CORS preflights: a row each, tied to the request it was sent for, with its "
               "headers, status, size and failure; blocks that came first; one given up; counted "
               "when no recorded request can name it\n";
}
