// What a renderer sent before its process ended. Included by
// probe_host_test.h after RecordingProbeClient.
#pragma once

void NativeProbeHostAfterExit(reb::ArtifactReceiver& receiver) {
  record_corpus = false;
  auto& transfers = NativeArtifactSocketClient::Get().transfers;
  transfers.clear();
  auto& session = reb::NativeProbeSession::Get();
  session.active = true;
  session.id = kSession;
  session.mask = kMask;
  session.expires = 200;
  session.adapter_json.clear();
  session.emitted = [](const NativeProbeEvent& event) { Emit(event); };
  Configure(kSession, kMask);
  events.clear();

  auto& process = content::RenderProcessHost::Instance();
  const std::uint64_t frame_id = std::rotl(std::uint64_t{3}, 17) ^ std::uint64_t{5};
  std::vector<std::uint8_t> dispatch_module{0, 97, 115, 109, 1, 0, 0, 0, 0x0e, 1, 0, 0};
  std::vector<std::uint8_t> indirect_module{0, 97, 115, 109, 1, 0, 0, 0, 0x11, 0, 0, 0};
  RecordingProbeClient client;
  std::unique_ptr<content::RenderFrameHost> frame;
  std::shared_ptr<mojo::TestPipe> pipe;
  const auto start = [&] {
    process.present = true;
    process.process_.pid = 123;
    frame = std::make_unique<content::RenderFrameHost>();
    frame->frame = {3, 5};
    frame->document = {11, 12};
    frame->tree_node = 6;
    process.frames = {frame.get()};
    auto host = std::make_unique<reb::NativeProbeHost>(session, 1);
    host->BindClient({&client});
    mojo::PendingReceiver<reb::mojom::NativeProbeHost> pending;
    pipe = pending.pipe;
    host->BindReceiver(std::move(pending));
    return host;
  };
  // A closing page's frames and its process go in one browser task.
  const auto close_page = [&] {
    process.frames.clear();
    frame.reset();
    process.process_.pid = 0;
  };
  const auto dispatch = [&](reb::NativeProbeHost& host, std::uint64_t sequence,
                            const std::vector<std::uint8_t>& bytes, std::uint64_t token,
                            std::uint32_t pid = 123, std::uint64_t document = 12) {
    host.CaptureWasmDispatch(client.configured_epoch, kSession, sequence, 100, pid, 7, frame_id, 10,
                             11, document, 1, 8, 0, 1, false, 0, 0, 0, 0, 0, "fixture://host-exit",
                             token, mojo_base::BigBuffer(bytes), bytes.size());
  };
  const auto record = [](std::uint64_t sequence) {
    return std::find_if(events.begin(), events.end(), [&](const auto& event) {
      return event.header.sequence_number == sequence && event.header.process_id == 123;
    });
  };
  const auto published = [&](std::uint64_t sequence, NativeProbeType type) {
    const auto found = record(sequence);
    return found != events.end() && found->header.type == type && found->header.tab_id == 6;
  };

  const auto receive_module = [&] {
    Check(transfers.size() == 1, "One module waits for the receiver");
    Receive(receiver, transfers.begin()->first);
  };

  auto started = start();
  auto& host = *started;
  dispatch(host, 900, dispatch_module, 0);
  receive_module();
  host.CaptureWasmIndirect(client.configured_epoch, kSession, 901, 100, 123, 7, frame_id, 10, 11,
                           12, 9, 8, 0, 4, 2, 0, 0, 0, 0, "fixture://host-exit", 0,
                           mojo_base::BigBuffer(indirect_module), indirect_module.size());
  receive_module();
  Check(published(900, NativeProbeType::kWasmDispatchObservation) &&
            published(901, NativeProbeType::kWasmIndirectObservation),
        "A live page's records are published in its tab");
  // One record waits on its module when the page closes, and one is queued.
  auto second_module = dispatch_module;
  second_module.push_back(1);
  dispatch(host, 902, second_module, 0);
  Check(transfers.size() == 1, "The second module is still being written");
  NativeProbeEvent queued;
  queued.header.category = reb::NativeProbeCategory::kVm;
  queued.header.type = NativeProbeType::kWasmDispatchOverflow;
  queued.header.session_id = kSession;
  queued.header.process_id = 123;
  queued.header.sequence_number = 903;
  auto mapping = client.region.Map();
  Check(static_cast<reb::NativeProbeQueue*>(mapping.memory())->TryPush(queued),
        "The renderer queues a record before it ends");
  close_page();
  reb::NativeProbeHost::FinishAfterExit(std::move(started));
  Check(record(903) != events.end(), "What an exited renderer queued is published at once");
  Check(session.hosts == 1, "Its host stays while its pipe can still hold records");

  // Records the renderer sent before it ended arrive after the exit, first
  // while its process host remains and then without it.
  dispatch(host, 904, {}, 900);
  process.present = false;
  host.CaptureWasmIndirect(client.configured_epoch, kSession, 905, 100, 123, 7, frame_id, 10, 11,
                           12, 9, 8, 0, 4, 2, 0, 0, 0, 0, "fixture://host-exit", 901,
                           mojo_base::BigBuffer(std::span<const std::uint8_t>{}), 0);
  host.CaptureWasmExecution(client.configured_epoch, kSession, 906, 100, 123, 7, frame_id, 10, 11,
                            12, 4, 9, 8, 0, 0, 1, 0, 3, 2, 0, 0, "fixture://host-exit", 901,
                            mojo_base::BigBuffer(std::span<const std::uint8_t>{}), 0);
  Check(published(904, NativeProbeType::kWasmDispatchObservation) &&
            published(905, NativeProbeType::kWasmIndirectObservation) &&
            published(906, NativeProbeType::kWasmExecutionOutcome),
        "Records sent before the exit are published in the closed page's tab");
  dispatch(host, 907, dispatch_module, 0, 123, 99);
  Check(record(907) != events.end() && record(907)->header.type == NativeProbeType::kGap &&
            Payload(*record(907)) == "native_wasm_dispatch_document_unavailable",
        "A document the host never took a record from is still refused, by name");
  const auto before_foreign = events.size();
  dispatch(host, 908, {}, 900, 999);
  Check(events.size() == before_foreign, "Another process's identity is never this renderer's");
  NativeProbeEvent guest;
  guest.header.session_id = kSession;
  guest.header.sequence_number = 909;
  guest.header.monotonic_time_ns = 100;
  guest.header.process_id = 123;
  std::vector<std::uint8_t> guest_record(sizeof(guest));
  std::memcpy(guest_record.data(), &guest, sizeof(guest));
  host.CaptureNativeGuest(client.configured_epoch, guest_record, guest_record, 10, 11, 12,
                          "fixture://host-exit", "{}", mojo_base::BigBuffer(dispatch_module),
                          mojo_base::BigBuffer(dispatch_module), dispatch_module.size());
  Check(record(909) != events.end() && Payload(*record(909)) == "native_guest_adapter_mismatch",
        "A guest capture from an exited renderer is refused by name, not dropped");

  // Mojo closes the pipe once every message was handled. The host goes then,
  // and the record still waiting on its module keeps its place.
  pipe->Disconnect();
  Check(session.hosts == 0, "The host goes once its pipe closes");
  Check(record(902) == events.end(), "The record waiting on its module is still waiting");
  receive_module();
  Check(published(902, NativeProbeType::kWasmDispatchObservation),
        "A module written after its page closed still publishes the record that sent it");

  // With nothing left to arrive, the host goes at the exit itself.
  auto closed = start();
  pipe->Disconnect();
  close_page();
  reb::NativeProbeHost::FinishAfterExit(std::move(closed));
  Check(session.hosts == 0, "A pipe that closed before the exit holds nothing");
  auto unbound = std::make_unique<reb::NativeProbeHost>(session, 1);
  unbound->BindClient({&client});
  reb::NativeProbeHost::FinishAfterExit(std::move(unbound));
  Check(session.hosts == 0, "A renderer that never connected sent nothing");

  // Ending the session retires an exited renderer's configuration too.
  auto retired = start();
  auto& retired_host = *retired;
  auto third_module = dispatch_module;
  third_module.push_back(2);
  dispatch(retired_host, 920, third_module, 0);
  close_page();
  reb::NativeProbeHost::FinishAfterExit(std::move(retired));
  retired_host.Disable();
  Configure(kSession, kMask);
  receive_module();
  dispatch(retired_host, 921, {}, 920);
  Check(record(920) != events.end() && record(920)->header.type == NativeProbeType::kGap &&
            record(921) == events.end(),
        "A session that ended names what waited and takes no later record");
  pipe->Disconnect();
  Check(session.hosts == 0, "Its host still goes once its pipe closes");

  process.present = true;
  process.process_.pid = 123;
  process.frames.clear();
  Configure(kSession, kMask);
  session.active = false;
  session.emitted = {};
  std::cout << "PASS production NativeProbeHost keeps what a renderer sent before its process "
               "ended, until its pipe closes\n";
}
