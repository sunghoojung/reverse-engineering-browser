// What a capture's end does to artifacts the receiver has not acknowledged
// (docs: protocol/README.md, "Capture stream end"). Each one gets its failure
// result while the session can still record it; a later acknowledgment
// settles nothing twice. Included by main.cc after the helpers it uses.
#pragma once

void ArtifactsInFlightAtCaptureEnd() {
  record_corpus = false;
  auto& sink = NativeArtifactCaptureSink::Get();
  auto& client = NativeArtifactSocketClient::Get();
  const auto failures_since = [&](const std::size_t from) {
    std::vector<NativeProbeEvent> failed;
    for (std::size_t index = from; index < events.size(); ++index) {
      if (events[index].header.type == NativeProbeType::kArtifactCaptureFailed) {
        failed.push_back(events[index]);
      }
    }
    return failed;
  };
  const auto queue_three = [&]() {
    client.transfers.clear();
    const auto acknowledged = Start(901);
    const auto acknowledged_id = Finish(Begin(acknowledged));
    const auto waiting = Start(902);
    const auto waiting_id = Finish(Begin(waiting));
    const auto generated_id = sink.CaptureGeneratedArtifact(
        reb::NativeArtifactKind::kJavaScript, reb::NativeArtifactCaptureOrigin::kDynamicJavaScript,
        waiting.response, 71, kFrame, "https://fixture.test/in-flight.js",
        mojo_base::BigBuffer(source));
    Check(acknowledged_id != 0 && waiting_id != 0 && generated_id != 0,
          "Three artifacts are queued for the receiver");
    // One is acknowledged before the end; the other two are not.
    NativeArtifactCaptureSink::TransferCompleted(acknowledged_id,
                                                 reb::NativeArtifactReceiveStatus::kAccepted);
    return std::array<std::uint64_t, 3>{acknowledged_id, waiting_id, generated_id};
  };

  // A reconfiguration ends the old configuration: every artifact still
  // waiting for a verdict gets a failure that names why.
  Configure();
  events.clear();
  auto ids = queue_three();
  Check(events.back().header.type == NativeProbeType::kArtifactCaptured &&
            events.back().header.artifact_id == ids[0],
        "The acknowledged artifact is captured before the end");
  auto from = events.size();
  Configure();
  auto failed = failures_since(from);
  Check(failed.size() == 2, "Each artifact waiting at the end gets one failure");
  const auto named = [&](const std::uint64_t id) {
    return std::ranges::any_of(failed, [&](const NativeProbeEvent& event) {
      return event.header.artifact_id == id &&
             Payload(event) == "capture_ended_before_acknowledgment";
    });
  };
  Check(named(ids[1]) && named(ids[2]) && !named(ids[0]),
        "The failures name the waiting artifacts and why, not the acknowledged one");
  Check(std::ranges::all_of(
            failed,
            [](const NativeProbeEvent& event) { return event.header.session_id == kSession; }),
        "The failures belong to the session that ended");
  const auto waiting_failure = std::ranges::find_if(
      failed, [&](const NativeProbeEvent& event) { return event.header.artifact_id == ids[1]; });
  Check(waiting_failure->header.request_id == 902,
        "A response artifact's failure keeps its request");

  // The receiver's verdict arrives after the end: nothing is settled twice,
  // and the next configuration is not touched by the old one's artifacts.
  from = events.size();
  NativeArtifactCaptureSink::TransferCompleted(ids[1], reb::NativeArtifactReceiveStatus::kAccepted);
  NativeArtifactCaptureSink::TransferCompleted(ids[2], reb::NativeArtifactReceiveStatus::kIoError);
  Check(events.size() == from, "A verdict after the end settles nothing twice");

  // A capture that stops (no new emitter) names them just the same.
  Configure();
  events.clear();
  ids = queue_three();
  from = events.size();
  sink.SetEmitter(nullptr, 0, 0, 0);
  failed = failures_since(from);
  Check(failed.size() == 2 && named(ids[1]) && named(ids[2]),
        "A capture that stops names what was still waiting");
  from = events.size();
  NativeArtifactCaptureSink::TransferCompleted(ids[1], reb::NativeArtifactReceiveStatus::kAccepted);
  Check(events.size() == from, "A verdict after the stop emits nothing");

  // Disabled and idle states: no emitter means nothing to name, and a
  // configuration with nothing waiting adds no record.
  from = events.size();
  sink.SetEmitter(nullptr, 0, 0, 0);
  Check(events.size() == from, "Stopping a capture that is already stopped emits nothing");
  Configure();
  client.transfers.clear();
  from = events.size();
  Configure();
  Check(failures_since(from).empty(), "A configuration with nothing waiting adds no failure");
  std::cout << "PASS artifacts in flight at capture end: each unacknowledged artifact is named "
               "while the session can record it, a late verdict settles nothing twice, a stopped "
               "or idle capture adds nothing\n";
}
