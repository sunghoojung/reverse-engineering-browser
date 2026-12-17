// What the browser session does with a record it is asked to emit
// (protocol/native-stream-end-v1.md): a stream end passes the category mask
// and the expiry because it accounts for the session instead of observing it,
// and every other record it turns away is counted for its own stream.
// Compiles the production decision and ledger the session calls. Included by
// main.cc after the helpers it uses.
#pragma once

void EmitAdmissionAndRefusals() {
  record_corpus = false;
  const auto make = [](reb::NativeProbeCategory category, NativeProbeType type, std::uint32_t pid) {
    NativeProbeEvent record;
    record.header.category = category;
    record.header.type = type;
    record.header.session_id = kSession;
    record.header.process_id = pid;
    return record;
  };
  const std::uint64_t vm_only = reb::NativeProbeCategoryMask(reb::NativeProbeCategory::kVm);
  const auto vm = make(reb::NativeProbeCategory::kVm, NativeProbeType::kApiCall, 5);
  const auto network = make(reb::NativeProbeCategory::kNetwork, NativeProbeType::kApiCall, 5);
  const auto end = make(reb::NativeProbeCategory::kRuntime, NativeProbeType::kCaptureStreamEnd, 5);

  using Admission = reb::NativeEmitAdmission;
  Check(reb::AdmitNativeEvent(vm, true, vm_only, false) == Admission::kForward,
        "A record in the mask and before the deadline is forwarded");
  Check(reb::AdmitNativeEvent(network, true, vm_only, false) == Admission::kRefused,
        "A record outside the category mask is refused");
  Check(reb::AdmitNativeEvent(vm, true, vm_only, true) == Admission::kRefused,
        "A record past the deadline is refused");
  Check(reb::AdmitNativeEvent(vm, false, vm_only, false) == Admission::kOtherSession,
        "A record of another session is counted for no stream");
  Check(reb::AdmitNativeEvent(end, true, vm_only, false) == Admission::kForward &&
            reb::AdmitNativeEvent(end, true, 0, true) == Admission::kForward,
        "A stream end passes outside the mask and past the deadline");
  Check(reb::AdmitNativeEvent(end, false, vm_only, false) == Admission::kOtherSession,
        "A stream end of another session is still another session's");

  reb::NativeRefusalLedger ledger;
  Check(ledger.Take(5) == 0, "A stream that was refused nothing reports nothing");
  ledger.Add(5);
  ledger.Add(5);
  ledger.Add(6);
  Check(ledger.Take(5) == 2 && ledger.Take(5) == 0, "A stream's refusals are reported once");
  Check(ledger.Take(6) == 1, "Another stream's refusals stay until its own end record");
  ledger.Add(7);
  ledger.Clear();
  Check(ledger.Take(7) == 0, "A new session starts with no refusals");

  // Bounded: past the table's size the newest stream is forgotten, and the
  // streams already counted keep counting.
  for (std::uint32_t pid = 1; pid <= reb::NativeRefusalLedger::kMaxStreams; ++pid) {
    ledger.Add(pid);
  }
  ledger.Add(static_cast<std::uint32_t>(reb::NativeRefusalLedger::kMaxStreams + 1));
  ledger.Add(1);
  Check(ledger.Take(static_cast<std::uint32_t>(reb::NativeRefusalLedger::kMaxStreams + 1)) == 0 &&
            ledger.Take(1) == 2,
        "A full table forgets the newest stream and keeps counting the others");
  std::cout << "PASS the session counts what it turns away for its stream, and a stream end "
               "passes the mask and the deadline\n";
}
