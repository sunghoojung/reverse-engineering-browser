// protocol/native-network-v3.md "Scripts and modules cut short": a script or a
// module whose response did not end as it should, through the calls the proxy
// makes, the production sinks and the production receiver. Every session keeps
// these, so each case runs without request content.
#pragma once

void CutSources(const std::filesystem::path& output) {
  record_corpus = false;
  auto& network = reb::NativeNetworkCaptureSink::Get();
  auto& sink = NativeArtifactCaptureSink::Get();
  auto& transfers = NativeArtifactSocketClient::Get().transfers;
  using End = reb::NativeArtifactBodyEnd;
  events.clear();
  transfers.clear();
  ConfigureResponses({.enabled = false});
  reb::ArtifactReceiver receiver(output / "cut-sources", {});
  std::uint64_t next = 7000;
  struct Cut {
    std::uint64_t request = 0;
    std::uint64_t creator = 0;
    std::uint64_t artifact = 0;
    int pipe = 0;
  };
  const auto open = [&](const std::string& mime) {
    network::ResourceRequest request;
    request.url = GURL("https://app.fixture.test/half");
    network::mojom::URLResponseHead head;
    head.mime_type = mime;
    Cut cut{.request = ++next, .pipe = next_pipe++};
    network.RecordRequestStarted(cut.request, 0, 0, 1, kFrame, 11, 12, request);
    cut.creator = network.RecordResponseStarted(cut.request, 0, 0, 1, kFrame, 11, 12, head);
    static_cast<void>(
        sink.MaybeCaptureResponse(cut.request, kFrame, cut.creator, request, head, {cut.pipe}));
    cut.artifact = transfers.rbegin()->first;
    return cut;
  };
  const auto complete = [&](const Cut& cut, const int error) {
    network::URLLoaderCompletionStatus status;
    status.error_code = error;
    network.RecordRequestCompleted(cut.request, 0, 0, 1, kFrame, 11, 12, status);
  };
  const auto half = std::span(source).first(source.size() / 2);
  const auto deliver = [&](const Cut& cut, const End end) {
    NativeArtifactBodyTee::Deliver(cut.pipe, half);
    NativeArtifactBodyTee::End(cut.pipe, end);
  };
  std::uint64_t stored = 0;
  // What the artifact's own manifest record and its artifact_captured say.
  const auto check = [&](const Cut& cut, const std::string& completion, const std::string& payload,
                         const std::string& label) {
    Check(transfers.at(cut.artifact)->ended, label + ": its bytes are stored");
    Receive(receiver, cut.artifact);
    CheckCapture(cut.artifact, cut.creator, cut.request);
    Check(Payload(events.back()) == payload, label + ": its record says how it ended");
    std::ifstream manifest(output / "cut-sources" / "manifest.jsonl");
    std::string line;
    for (++stored; manifest.peek() != std::ifstream::traits_type::eof();) {
      std::getline(manifest, line);
    }
    const std::string marked = "\"completion\":\"" + completion + "\"}";
    Check(
        line.find("\"artifact_id\":\"" + std::to_string(cut.artifact) + "\"") !=
                std::string::npos &&
            line.find("\"byte_size\":" + std::to_string(half.size()) + ",") != std::string::npos &&
            (completion.empty() ? line.find("completion") == std::string::npos
                                : line.ends_with(marked)),
        label + ": the artifact itself says so");
  };

  // The network failed: the bytes end as those of a whole script do, and the
  // loader reports the error before them or after them.
  for (const std::string mime : {"text/javascript", "application/wasm"}) {
    const auto after = open(mime);
    deliver(after, End::kSourceClosed);
    Check(!transfers.at(after.artifact)->ended, "The end of the bytes does not say it is whole");
    complete(after, -354);
    check(after, "aborted", "aborted", mime + " cut by its length");
    const auto before = open(mime);
    complete(before, -355);
    Check(!transfers.at(before.artifact)->ended, "Bytes on their way are waited for");
    deliver(before, End::kSourceClosed);
    check(before, "aborted", "aborted", mime + " cut in a chunk");
  }
  const auto broken = open("text/javascript");
  deliver(broken, End::kSourceFailed);
  check(broken, "aborted", "aborted", "A script whose pipe broke");
  // The page stopped it: the loader's own end says so, or the page's pipe does.
  const auto stopped = open("text/javascript");
  deliver(stopped, End::kSourceClosed);
  complete(stopped, -3);
  check(stopped, "cancelled", "cancelled", "A script the page stopped");
  const auto unread = open("text/javascript");
  deliver(unread, End::kTargetClosed);
  check(unread, "cancelled", "cancelled", "A script the page read no further");
  // A whole one says nothing, and one without an end says that.
  const auto whole = open("text/javascript");
  deliver(whole, End::kSourceClosed);
  complete(whole, 0);
  check(whole, "", "accepted", "A whole script");
  const auto silent = open("text/javascript");
  deliver(silent, End::kSourceClosed);
  AdvanceSockets(10 * kSecond - 1);
  Check(!transfers.at(silent.artifact)->ended, "The end of its request may still come");
  AdvanceSockets(1);
  check(silent, "unobserved", "completion_unobserved", "A script whose request never ended");
  // A session without the Network category sees the same ends.
  sink.SetEmitter(Emit, kSession, reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kArtifact),
                  kResponseExpiry);
  network.SetEmitter(Emit, kSession,
                     reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kArtifact),
                     kResponseExpiry, false);
  const auto alone = open("text/javascript");
  deliver(alone, End::kSourceClosed);
  complete(alone, -354);
  check(alone, "aborted", "aborted", "A script of a session that records no requests");
  // A stop by hand keeps every script with what arrived of it, whatever it still
  // waits for: the end of its request, its last bytes, or its first.
  using Completion = reb::NativeArtifactBodyCompletion;
  const auto last = open("text/javascript");
  deliver(last, End::kSourceClosed);
  const auto arriving = open("application/wasm");
  NativeArtifactBodyTee::Deliver(arriving.pipe, half);
  // Its request ended, but bytes of it are still on their way.
  const auto behind = open("text/javascript");
  NativeArtifactBodyTee::Deliver(behind.pipe, half);
  complete(behind, 0);
  const auto failed = open("text/javascript");
  NativeArtifactBodyTee::Deliver(failed.pipe, half);
  complete(failed, -354);
  const auto started = open("text/javascript");
  const auto from = events.size();
  sink.SetEmitter(nullptr, 0, 0, 0);
  for (const auto& [cut, completion, size] :
       {std::tuple{last, Completion::kUnobserved, half.size()},
        std::tuple{arriving, Completion::kUnobserved, half.size()},
        std::tuple{behind, Completion::kUnobserved, half.size()},
        std::tuple{failed, Completion::kAborted, half.size()},
        std::tuple{started, Completion::kUnobserved, std::size_t{0}}}) {
    const auto& transfer = transfers.at(cut.artifact);
    Check(transfer->ended && transfer->completion == completion && transfer->content.size() == size,
          "A script that is still open is kept when the session stops");
    Check(std::ranges::count_if(events.begin() + static_cast<std::ptrdiff_t>(from), events.end(),
                                [&, id = cut.artifact](const NativeProbeEvent& event) {
                                  return event.header.artifact_id == id &&
                                         Payload(event) == "capture_ended_before_acknowledgment";
                                }) == 1,
          "Its record says that nobody waited for the receiver");
  }
  const auto stopped_at = events.size();
  deliver(arriving, End::kSourceClosed);
  Check(
      events.size() == stopped_at && transfers.at(arriving.artifact)->content.size() == half.size(),
      "What arrives after that is not recorded");
  transfers.clear();
  // The store reads its own marks again.
  Check(receiver.Stats().accepted == stored && receiver.Stats().invalid == 0,
        "The receiver took every one");
  events.clear();
  Configure();
  std::cout << "PASS a script or a module cut short is stored with how it ended: " << stored
            << " artifacts through the production receiver\n";
}
