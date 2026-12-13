// Request and response header blocks through the production network sink and
// headers hook. Included by main.cc inside its anonymous namespace, after the
// shared helpers it uses.
#pragma once

// protocol/native-network-v3.md, through the production sink and hook.
void HeaderBlocks() {
  auto& sink = reb::NativeNetworkCaptureSink::Get();
  auto& artifacts = reb::NativeArtifactCaptureSink::Get();
  const auto mask = reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kNetwork);
  base::test_now_ns = 100;
  network::ResourceRequest request;
  request.url = GURL("https", "echo.test", "/start", "a=1");
  request.referrer_policy = net::ReferrerPolicy::NO_REFERRER;
  request.headers.SetHeader("Accept", "*/*");
  request.headers.SetHeader("X-Trace", "one: two");
  request.cors_exempt_headers.SetHeader("Purpose", "prefetch");
  const auto start = [&](std::uint64_t id) {
    sink.RecordRequestStarted(id, 0, 0, 4, 5, 11, 12, request);
    sink.AssignNetworkHeadersId(id, request);
  };
  const std::string id = "reb-00000000000001f4";

  // Metadata-only: no header record, no ID and no hook observer.
  sink.SetEmitter(Emit, 30, mask, 200);
  events.clear();
  artifacts.header_calls.clear();
  start(500);
  reb::NotifyNativeNetworkHeaders(kRaw, id, Raw({{"cookie", "sid=1"}}));
  assert(CountType(reb::NativeProbeType::kRequestHeaders) == 0 && !request.devtools_request_id &&
         artifacts.header_calls.empty());
  // So patch 0058 gives factories no agentless DevTools observer either.
  assert(!reb::NativeNetworkHeadersObserved());

  // Provisional request headers at start, retained as one block.
  sink.SetEmitter(Emit, 30, mask, 200, true);
  assert(reb::NativeNetworkHeadersObserved());
  events.clear();
  start(500);
  assert(request.devtools_request_id == id && AllValid());
  const auto started = Last(reb::NativeProbeType::kRequestStarted).header;
  const auto& provisional = Last(reb::NativeProbeType::kRequestHeaders);
  auto value = Headers(provisional);
  const std::string provisional_text = "Accept: */*\r\nX-Trace: one: two\r\nPurpose: prefetch\r\n";
  assert(provisional.header.parent_event_id == started.sequence_number &&
         value.source == static_cast<std::uint8_t>(reb::HeaderSource::kBrowser) &&
         value.state == static_cast<std::uint8_t>(HeaderState::kCaptured) &&
         value.header_count == 3 && value.block_length == provisional_text.size() &&
         value.referrer_policy == 8 && value.hop == 0 && value.address_family == 0 &&
         value.sha256 == crypto::hash::Sha256(provisional_text));
  assert(artifacts.header_calls.size() == 1);
  const auto& provisional_call = artifacts.header_calls.back();
  assert(provisional_call.kind == reb::NativeArtifactKind::kRequestHeaders &&
         provisional_call.creator_event_id == provisional.header.sequence_number &&
         provisional_call.url == "https://echo.test/start?a=1" &&
         Text(provisional_call.content) == provisional_text &&
         provisional.header.artifact_id == artifacts.next_artifact_id - 1);
  const auto provisional_artifact = provisional.header.artifact_id;

  // Hop 0: the network stack's headers, pseudo-headers and Cookie included.
  reb::NotifyNativeNetworkHeaders(
      kRaw, id, Raw({{":method", "GET"}, {":path", "/start?a=1"}, {"cookie", "sid=1"}}));
  const auto& sent = events.back();
  value = Headers(sent);
  assert(AllValid() && sent.header.parent_event_id == started.sequence_number &&
         value.source == static_cast<std::uint8_t>(reb::HeaderSource::kNetwork) &&
         value.referrer_policy == 0 && value.hop == 0 && value.header_count == 3 &&
         Text(artifacts.header_calls.back().content) ==
             ":method: GET\r\n:path: /start?a=1\r\ncookie: sid=1\r\n");

  // Its raw response is what the network stack received, Set-Cookie included,
  // joined to the hop of that raw request.
  events.clear();
  reb::NotifyNativeNetworkHeaders(reb::NativeNetworkHeadersKind::kRawResponse, id,
                                  Raw({{"location", "/second"}, {"set-cookie", "a=b; Secure"}}), {},
                                  302);
  value = Headers(events.back());
  assert(events.size() == 1 && AllValid() &&
         events.back().header.type == reb::NativeProbeType::kResponseHeaders &&
         events.back().header.parent_event_id == started.sequence_number &&
         value.source == static_cast<std::uint8_t>(reb::HeaderSource::kNetwork) &&
         value.status_code == 302 && value.hop == 0 && value.referrer_policy == 0 &&
         value.address_family == 0 &&
         artifacts.header_calls.back().kind == reb::NativeArtifactKind::kResponseHeaders &&
         Text(artifacts.header_calls.back().content) ==
             "location: /second\r\nset-cookie: a=b; Secure\r\n" &&
         artifacts.header_calls.back().url == "https://echo.test/start?a=1");

  // Hop 0 ends in a 302 with Set-Cookie and a remote endpoint.
  net::RedirectInfo redirect;
  redirect.new_url = GURL("https", "echo.test", "/second");
  network::mojom::URLResponseHead head;
  head.headers = std::make_shared<net::HttpResponseHeaders>();
  head.headers->code = 302;
  head.headers->lines = {{"Location", "/second"}, {"Set-Cookie", "a=b; Secure"}};
  head.emitted_extra_info = true;
  head.remote_endpoint.ip.value = {{127, 0, 0, 1}, 4};
  head.remote_endpoint.port_number = 8443;
  events.clear();
  sink.RecordRequestRedirected(500, 0, 0, 4, 5, 11, 12, redirect, head);
  const auto first_redirect = events.front().header;
  value = Headers(events.back());
  assert(AllValid() && events.back().header.type == reb::NativeProbeType::kResponseHeaders &&
         events.back().header.parent_event_id == first_redirect.sequence_number &&
         value.status_code == 302 && value.hop == 0 && value.address_family == 4 &&
         value.remote_port == 8443 && value.remote_address[0] == 127 &&
         value.remote_address[3] == 1 &&
         Text(artifacts.header_calls.back().content) ==
             "Location: /second\r\nSet-Cookie: a=b; Secure\r\n" &&
         artifacts.header_calls.back().url == "https://echo.test/start?a=1");

  // Hop 1 ends before its raw request arrives; that block still joins hop 1.
  redirect.new_url = GURL("https", "echo.test", "/final");
  head.headers->code = 307;
  head.headers->lines = {{"Location", "/final"}};
  events.clear();
  sink.RecordRequestRedirected(500, 0, 0, 4, 5, 11, 12, redirect, head);
  const auto second_redirect = events.front().header;
  assert(Headers(events.back()).hop == 1 &&
         artifacts.header_calls.back().url == "https://echo.test/second");
  events.clear();
  reb::NotifyNativeNetworkHeaders(kRaw, id, Raw({{":path", "/second"}}));
  reb::NotifyNativeNetworkHeaders(kRaw, id, Raw({{":path", "/final"}}));
  assert(events.size() == 2 && AllValid() &&
         events[0].header.parent_event_id == first_redirect.sequence_number &&
         Headers(events[0]).hop == 1 &&
         events[1].header.parent_event_id == second_redirect.sequence_number &&
         Headers(events[1]).hop == 2 &&
         artifacts.header_calls.back().url == "https://echo.test/final");

  // A 103 joins the open hop.
  events.clear();
  reb::NotifyNativeNetworkHeaders(reb::NativeNetworkHeadersKind::kEarlyHints, id,
                                  Raw({{"link", "</app.css>; rel=preload"}}));
  value = Headers(events.back());
  assert(AllValid() && events.back().header.type == reb::NativeProbeType::kResponseHeaders &&
         events.back().header.parent_event_id == second_redirect.sequence_number &&
         value.source == static_cast<std::uint8_t>(reb::HeaderSource::kEarlyHints) &&
         value.status_code == 103 && value.hop == 2);

  // A 200 KiB response block is retained whole, before Brave's own rewrite.
  head.headers->code = 200;
  head.headers->lines = {{"X-Large", std::string(200 * 1024, 'v')}, {"Set-Cookie", "c=d"}};
  network::mojom::URLResponseHead rewritten = head;
  rewritten.headers = std::make_shared<net::HttpResponseHeaders>();
  rewritten.headers->lines = {{"X-Rewritten", "1"}};
  events.clear();
  const auto response_sequence =
      sink.RecordResponseStarted(500, 0, 0, 4, 5, 11, 12, rewritten, false, head.headers.get());
  value = Headers(events.back());
  const std::string large_text =
      "X-Large: " + std::string(200 * 1024, 'v') + "\r\nSet-Cookie: c=d\r\n";
  assert(AllValid() && events.back().header.parent_event_id == response_sequence &&
         value.state == static_cast<std::uint8_t>(HeaderState::kCaptured) && value.hop == 2 &&
         value.block_length == large_text.size() &&
         Text(artifacts.header_calls.back().content) == large_text);

  // Completion ends tracking; a later raw block is counted, not attached.
  network::URLLoaderCompletionStatus status;
  sink.RecordRequestCompleted(500, 0, 0, 4, 5, 11, 12, status);
  events.clear();
  reb::NotifyNativeNetworkHeaders(kRaw, id, Raw({{"cookie", "late"}}));
  reb::NotifyNativeNetworkHeaders(kRaw, "preflight-token", Raw({{"origin", "x"}}));
  assert(events.empty());

  // Once accepted, identical provisional headers are retained once; the count
  // shows the loss.
  sink.HeaderBlockSettled(provisional_artifact, true);
  const auto calls = artifacts.header_calls.size();
  request.devtools_request_id.reset();
  start(501);
  value = Headers(Last(reb::NativeProbeType::kRequestHeaders));
  assert(AllValid() && value.state == static_cast<std::uint8_t>(HeaderState::kCapturedShared) &&
         Last(reb::NativeProbeType::kRequestHeaders).header.artifact_id == provisional_artifact &&
         value.unattributed_blocks == 1 && artifacts.header_calls.size() == calls);

  // A DevTools-owned ID is kept and matched by value.
  request.devtools_request_id = "1234.5";
  start(502);
  assert(request.devtools_request_id == "1234.5");
  events.clear();
  reb::NotifyNativeNetworkHeaders(kRaw, "1234.5", Raw({{"host", "echo.test"}}));
  assert(events.size() == 1 && Headers(events[0]).hop == 0 && events[0].header.request_id == 502);
  // A raw response status outside 100 to 999 is recorded as 0.
  events.clear();
  reb::NotifyNativeNetworkHeaders(reb::NativeNetworkHeadersKind::kRawResponse, "1234.5",
                                  Raw({{"server", "echo"}}), {}, 42);
  assert(events.size() == 1 && AllValid() &&
         events[0].header.type == reb::NativeProbeType::kResponseHeaders &&
         Headers(events[0]).status_code == 0 &&
         Headers(events[0]).source == static_cast<std::uint8_t>(reb::HeaderSource::kNetwork));

  // A block past version 1's 320 KiB limit is retained whole.
  const std::string huge_value(1024U * 1024U, 'h');
  head.headers->lines = {{"X-Huge", huge_value}};
  events.clear();
  static_cast<void>(sink.RecordResponseStarted(502, 0, 0, 4, 5, 11, 12, head));
  value = Headers(events.back());
  const std::string huge_text = "X-Huge: " + huge_value + "\r\n";
  assert(AllValid() && value.state == static_cast<std::uint8_t>(HeaderState::kCaptured) &&
         value.block_length == huge_text.size() && value.header_count == 1 &&
         value.sha256 == crypto::hash::Sha256(huge_text) &&
         events.back().header.artifact_id == artifacts.next_artifact_id - 1 &&
         Text(artifacts.header_calls.back().content) == huge_text);

  // Synthetic Shields responses and empty blocks.
  events.clear();
  static_cast<void>(sink.RecordResponseStarted(502, 0, 0, 4, 5, 11, 12, head, true));
  assert(CountType(reb::NativeProbeType::kResponseHeaders) == 0);
  head.headers->lines.clear();
  static_cast<void>(sink.RecordResponseStarted(502, 0, 0, 4, 5, 11, 12, head));
  assert(AllValid() &&
         Headers(events.back()).state == static_cast<std::uint8_t>(HeaderState::kEmpty));

  // Unavailable, refused and unsupported-URL outcomes.
  request.devtools_request_id.reset();
  request.headers.SetHeader("X-Unique", "1");
  artifacts.enabled = false;
  start(503);
  assert(Headers(Last(reb::NativeProbeType::kRequestHeaders)).state ==
         static_cast<std::uint8_t>(HeaderState::kNotCapturedArtifactUnavailable));
  artifacts.enabled = true;
  artifacts.refuse = true;
  start(503);
  assert(Headers(Last(reb::NativeProbeType::kRequestHeaders)).state ==
         static_cast<std::uint8_t>(HeaderState::kNotCapturedTransferRefused));
  artifacts.refuse = false;
  request.url = GURL("wss", "socket.test", "/stream");
  start(503);
  assert(AllValid() && Headers(Last(reb::NativeProbeType::kRequestHeaders)).state ==
                           static_cast<std::uint8_t>(HeaderState::kNotCapturedUrl));

  // No session budget: distinct blocks far past what an older session's
  // 64 MiB allowed are all retained.
  sink.SetEmitter(Emit, 30, mask, 200, true);
  request.url = GURL("https", "echo.test", "/beacon");
  const std::size_t block = 300 * 1024;
  const auto next_block = [&](const std::size_t i) {
    request.headers = {};
    request.headers.SetHeader("X-Fill", std::string(block - 12, 'r') + std::to_string(i % 10) +
                                            static_cast<char>('a' + (i / 10) % 26) +
                                            static_cast<char>('a' + (i / 260) % 26));
    events.clear();
    start(1000 + i);
    return Last(reb::NativeProbeType::kRequestHeaders);
  };
  const auto captured = [](const reb::NativeProbeEvent& event) {
    return Headers(event).state == static_cast<std::uint8_t>(HeaderState::kCaptured);
  };
  std::size_t retained = 0;
  std::size_t index = 0;
  for (; retained <= 70U * 1024U * 1024U; ++index) {
    const auto kept = next_block(index);
    assert(AllValid() && captured(kept));
    retained += Headers(kept).block_length;
    sink.HeaderBlockSettled(kept.header.artifact_id, true);
  }
  // A refused block is not shared, so its repeat is sent again; an accepted
  // one is, so its repeat names it.
  const auto refused = next_block(++index);
  assert(captured(refused));
  sink.HeaderBlockSettled(refused.header.artifact_id, false);
  const auto resent = next_block(index);
  assert(captured(resent) && resent.header.artifact_id != refused.header.artifact_id);
  sink.HeaderBlockSettled(resent.header.artifact_id, true);
  const auto shared = next_block(index);
  assert(Headers(shared).state == static_cast<std::uint8_t>(HeaderState::kCapturedShared) &&
         shared.header.artifact_id == resent.header.artifact_id);

  // The early-hints factory gate (patch 0058) opens only for a current,
  // unexpired content session with the Network category: no header record
  // exists without that category, and the session's expiry closes it.
  base::test_now_ns = 199;
  assert(reb::NativeNetworkHeadersObserved());
  base::test_now_ns = 200;
  assert(!reb::NativeNetworkHeadersObserved());
  base::test_now_ns = 100;
  sink.SetEmitter(Emit, 30, reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kArtifact), 200,
                  true);
  assert(!reb::NativeNetworkHeadersObserved());
  sink.SetEmitter(Emit, 30, mask, 200, true);
  assert(reb::NativeNetworkHeadersObserved());

  // Ending the session removes the hook observer, and with it the factory gate.
  sink.SetEmitter(nullptr, 0, 0, 0, true);
  events.clear();
  reb::NotifyNativeNetworkHeaders(kRaw, "reb-0000000000000257", Raw({{"a", "b"}}));
  assert(events.empty() && !reb::NativeNetworkHeadersObserved());
  std::cout
      << "PASS native header blocks: metadata-only none, provisional/network/response over "
         "two redirect hops, raw response with Set-Cookie and its status, out-of-order raw "
         "request, early hints, pseudo-headers, "
         "200 KiB retained whole, network headers before rewrite, sharing, unattributed "
         "count, DevTools-owned ID, a block past 320 KiB kept whole, unavailable/refused/URL, 70 "
         "MiB with no "
         "session budget, refused blocks resent, "
         "early-hints factory gate only in a current, unexpired content session with Network\n";
}
