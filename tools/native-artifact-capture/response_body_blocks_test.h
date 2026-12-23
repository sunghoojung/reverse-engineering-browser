// protocol/native-network-v3.md "Bodies the browser blocked": a body Chromium's
// ORB kept from the page, through the production network sink and response body
// capture. The page gets an empty body and a head with no headers; the server's
// own answer arrives as the raw response, on a pipe of its own.
#pragma once

struct BlockedBody {
  // Whether ORB blocked it. It strips the head either way, and the analyzer
  // reports only what withheld something from the page, by its own measure.
  bool blocked = true;
  // The Content-Length of the server's own response, if it sent one.
  std::optional<std::string> announced = "44";
  // The raw response arrives after the loader's completion.
  bool late = false;
  int status = 200;
  std::string method = "GET";

  // OpaqueResponseBlockingAnalyzer::ShouldReportBlockedResponse at the pin: an
  // empty answer is one with Content-Length 0 or status 204, and no other.
  [[nodiscard]] bool Reported() const {
    return blocked && announced != "0" && status != 204 && status >= 200 && status < 300;
  }
};

void BlockedBodies() {
  ConfigureResponses();
  NativeArtifactSocketClient::Get().transfers.clear();
  auto& network = reb::NativeNetworkCaptureSink::Get();
  auto& runner = *base::SequencedTaskRunner::GetCurrentDefault();
  // blink::mojom::ResourceType::kXhr, which fetch has too.
  constexpr int kFetched = 13;
  std::uint64_t next = 8200;
  const auto fetch = [&](const BlockedBody& spec, const std::size_t sent = 0,
                         const bool waits = true) {
    const std::uint64_t id = ++next;
    std::array<char, 24> header_id{};
    std::snprintf(header_id.data(), header_id.size(), "reb-%016llx",
                  static_cast<unsigned long long>(id));
    const auto raw = [&](const reb::NativeNetworkHeadersKind kind) {
      std::vector<network::mojom::HttpRawHeaderPairPtr> headers;
      headers.push_back(network::mojom::HttpRawHeaderPair::New("X-Server", "one"));
      if (spec.announced) {
        headers.push_back(
            network::mojom::HttpRawHeaderPair::New("content-Length", *spec.announced));
      }
      network.RecordNetworkHeaders(kind, header_id.data(), headers, {}, spec.status);
    };
    network::ResourceRequest request;
    request.resource_type = kFetched;
    request.method = spec.method;
    request.url = GURL("https://other.fixture.test/blocked/" + std::to_string(id));
    network.RecordRequestStarted(id, 0, 0, 1, kFrame, 11, 12, request);
    raw(reb::NativeNetworkHeadersKind::kRawRequest);
    if (!spec.late) {
      raw(reb::NativeNetworkHeadersKind::kRawResponse);
    }
    network::mojom::URLResponseHead head;
    head.mime_type = "application/json";
    head.headers->code = spec.status;
    head.emitted_extra_info = true;
    const auto creator = network.RecordResponseStarted(id, 0, 0, 1, kFrame, 11, 12, head);
    const int pipe = next_pipe++;
    static_cast<void>(NativeArtifactCaptureSink::Get().MaybeCaptureResponse(id, kFrame, creator,
                                                                            request, head, {pipe}));
    const auto before = events.size();
    if (sent != 0) {
      NativeArtifactBodyTee::Deliver(pipe, std::vector<std::uint8_t>(sent, 'b'));
    }
    NativeArtifactBodyTee::End(pipe, reb::NativeArtifactBodyEnd::kSourceClosed);
    network::URLLoaderCompletionStatus status;
    status.should_report_orb_blocking = spec.Reported();
    status.encoded_data_length = base::ByteSize(sent);
    network.RecordRequestCompleted(id, 0, 0, 1, kFrame, 11, 12, status);
    const auto bodies = [&] {
      return std::ranges::count_if(events.begin() + static_cast<std::ptrdiff_t>(before),
                                   events.end(), [](const NativeProbeEvent& event) {
                                     return event.header.type == NativeProbeType::kResponseBody;
                                   });
    };
    if (spec.late) {
      Check(bodies() == (waits ? 0 : 1), "The record waits only for a size that can matter");
      raw(reb::NativeNetworkHeadersKind::kRawResponse);
    }
    Check(bodies() == 1, "One body record for one response");
    const auto& record = LastOf(NativeProbeType::kResponseBody);
    Check(record.header.parent_event_id == creator && (record.header.artifact_id == 0 || sent != 0),
          "A blocked body is a child of its response and names no artifact");
    return ResponseRecord(record);
  };
  using State = reb::ResponseBodyState;
  const auto is = [](const reb::ResponseBodyPayload& payload, const State state,
                     const std::uint64_t length) {
    return StateOf(payload) == state && payload.body_length == length;
  };
  Check(is(fetch({}), State::kBlockedByOrb, 44), "The size the server announced is kept");
  Check(is(fetch({.late = true}), State::kBlockedByOrb, 44),
        "A raw response after the completion still gives the size");
  Check(is(fetch({.announced = std::nullopt}), State::kBlockedByOrb, 0),
        "A chunked answer announced no size");
  Check(is(fetch({.announced = "4x"}), State::kBlockedByOrb, 0),
        "A size that is no number is none");
  Check(is(fetch({.status = 404}), State::kBlockedByOrb, 44),
        "Chromium does not report the block of an error answer; its stripped head tells it");
  Check(is(fetch({.announced = "0", .status = 404}), State::kEmpty, 0),
        "A server that sent no byte sent an empty body");
  // An answer that can have no body, whatever length it names.
  for (const int status : {204, 205}) {
    Check(is(fetch({.announced = std::nullopt, .status = status}), State::kEmpty, 0) &&
              is(fetch({.announced = std::nullopt, .late = true, .status = status}, 0, false),
                 State::kEmpty, 0),
          "A status without a body has none to keep from the page");
  }
  Check(is(fetch({.method = "HEAD"}), State::kEmpty, 0),
        "The length a HEAD answer names is that of no body it sent");
  Check(is(fetch({.blocked = false}, 12), State::kCaptured, 12),
        "A server that sent a body and no header of its own is not blocked");
  // The raw response never comes: the wait of every body ends it.
  runner.tasks.clear();
  const auto before = events.size();
  network::ResourceRequest request;
  request.resource_type = kFetched;
  request.url = GURL("https://other.fixture.test/lost");
  network.RecordRequestStarted(8300, 0, 0, 1, kFrame, 11, 12, request);
  network::mojom::URLResponseHead head;
  head.mime_type = "application/json";
  head.emitted_extra_info = true;
  const auto creator = network.RecordResponseStarted(8300, 0, 0, 1, kFrame, 11, 12, head);
  const int pipe = next_pipe++;
  static_cast<void>(NativeArtifactCaptureSink::Get().MaybeCaptureResponse(8300, kFrame, creator,
                                                                          request, head, {pipe}));
  network::URLLoaderCompletionStatus status;
  status.should_report_orb_blocking = true;
  NativeArtifactBodyTee::End(pipe, reb::NativeArtifactBodyEnd::kSourceClosed);
  network.RecordRequestCompleted(8300, 0, 0, 1, kFrame, 11, 12, status);
  const auto wait = std::ranges::find_if(
      runner.tasks, [](const auto& task) { return task.first == 10 * kSecond; });
  Check(std::none_of(events.begin() + static_cast<std::ptrdiff_t>(before), events.end(),
                     [](const NativeProbeEvent& event) {
                       return event.header.type == NativeProbeType::kResponseBody;
                     }) &&
            wait != runner.tasks.end(),
        "The body waits for a raw response that is due");
  const auto ended = wait->second;
  ended();
  Check(is(ResponseRecord(LastOf(NativeProbeType::kResponseBody)), State::kBlockedByOrb, 0),
        "Without it the block is recorded with no size");
  runner.tasks.clear();
  ConfigureResponses();
  NativeArtifactSocketClient::Get().transfers.clear();
  std::cout << "PASS bodies ORB blocked: announced, late, chunked and unreported sizes\n";
}
