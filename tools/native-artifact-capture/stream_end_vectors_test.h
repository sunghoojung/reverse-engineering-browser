// The overlay's capture_stream_end encoder against the contract's fixed bytes
// (protocol/capture-stream-end-v1.vectors.json, owned by the core): every valid
// vector must come out of MakeNativeCaptureStreamEndEvent byte for byte, and
// every refused one must be refused by the core validator when it is wrapped in
// the overlay's own envelope, so a writer and a reader that disagree on an
// offset fail here. Also the browser stream's counts, which the browser's
// session and the transport harness's stub share. Included by main.cc after
// the helpers it uses.
#pragma once

// The value after `"key": "` or `"key": ` in one line of the vector file, the
// one-vector-per-line form the core's own test reads.
std::string VectorField(const std::string& line, const std::string& key) {
  const std::string needle = "\"" + key + "\": ";
  const std::size_t at = line.find(needle);
  if (at == std::string::npos)
    return {};
  std::size_t begin = at + needle.size();
  const bool quoted = begin < line.size() && line[begin] == '"';
  if (quoted)
    ++begin;
  std::size_t end = begin;
  while (end < line.size() && (quoted ? line[end] != '"' : (line[end] != ',' && line[end] != '}')))
    ++end;
  return line.substr(begin, end - begin);
}

void StreamEndMatchesContractVectors() {
  record_corpus = false;
  std::ifstream file("protocol/capture-stream-end-v1.vectors.json");
  Check(static_cast<bool>(file),
        "protocol/capture-stream-end-v1.vectors.json is readable (run from the repository root)");
  std::string line;
  int reproduced = 0;
  int refused = 0;
  while (std::getline(file, line)) {
    const std::string hex = VectorField(line, "hex");
    if (hex.size() != 128)
      continue;
    std::array<std::byte, 64> bytes{};
    for (std::size_t index = 0; index < bytes.size(); ++index)
      bytes[index] = static_cast<std::byte>(std::stoul(hex.substr(index * 2, 2), nullptr, 16));
    const std::string name = VectorField(line, "name");
    if (VectorField(line, "valid") == "true") {
      const auto number = [&line](const char* key) {
        return static_cast<std::uint64_t>(std::stoull(VectorField(line, key)));
      };
      reb::NativeStreamEndCounts counts;
      counts.first_sequence = number("first_sequence");
      counts.last_sequence = number("last_sequence");
      counts.queue_drops = number("queue_drops");
      counts.burned_sequences = number("burned_sequences");
      counts.refused_events = number("refused_events");
      counts.excluded_events = static_cast<std::uint32_t>(number("excluded_events"));
      counts.unpublished_events = number("unpublished_events");
      const NativeProbeEvent made = reb::MakeNativeCaptureStreamEndEvent(
          kSession, 9, 10, 41, 3, static_cast<std::uint32_t>(number("stream_process_id")),
          static_cast<reb::NativeStreamEndReason>(number("reason")), counts);
      Check(made.header.payload_size == 64 &&
                std::equal(bytes.begin(), bytes.end(), made.inline_payload.begin()),
            ("The overlay writes the contract's bytes for the vector: " + name).c_str());
      // The tail of the inline payload stays zero, so nothing else rides along.
      Check(std::all_of(made.inline_payload.begin() + 64, made.inline_payload.end(),
                        [](const std::byte value) { return value == std::byte{0}; }),
            "The record carries nothing beyond the 64 payload bytes");
      ++reproduced;
      continue;
    }
    // The overlay's envelope with the vector's bytes: the core must refuse it.
    NativeProbeEvent wrapped = reb::MakeNativeCaptureStreamEndEvent(
        kSession, 9, 10, 41, 3, 42, reb::NativeStreamEndReason::kCleanStop, {});
    std::copy(bytes.begin(), bytes.end(), wrapped.inline_payload.begin());
    static_assert(sizeof(NativeProbeEvent) == sizeof(reb::EventRecord));
    Check(!reb::IsValidCaptureStreamEnd(std::bit_cast<reb::EventRecord>(wrapped)),
          ("The core refuses the vector the contract says to refuse: " + name).c_str());
    ++refused;
  }
  Check(reproduced >= 11 && refused >= 8,
        "The overlay test reads every vector of the contract file");
  std::cout << "PASS the overlay's capture_stream_end encoder reproduces " << reproduced
            << " fixed vectors byte for byte and the core refuses the " << refused
            << " it must refuse\n";
}

// The browser stream's end record counts what became of every number the
// browser took (NativeProbeSession::MakeBrowserStreamEnd calls this, and the
// transport harness's stub session too).
void BrowserStreamCounts() {
  record_corpus = false;
  // Every number was a record that went out: nothing burned, nothing refused.
  auto counts = reb::BrowserStreamEndCounts(1, 11, 10, 0, 0);
  Check(counts.first_sequence == 1 && counts.last_sequence == 10 && counts.queue_drops == 0 &&
            counts.burned_sequences == 0 && counts.refused_events == 0 &&
            counts.unpublished_events == 0,
        "Ten numbers that were ten records leave nothing unexplained");
  // The transport's spill dropped three of the ten; they were sent first.
  counts = reb::BrowserStreamEndCounts(1, 11, 10, 3, 0);
  Check(counts.queue_drops == 3 && counts.burned_sequences == 0,
        "Records the transport then dropped are drops, not burned numbers");
  // Admission turned two away after they took a number and never reached Emit.
  counts = reb::BrowserStreamEndCounts(1, 11, 8, 0, 2);
  Check(counts.refused_events == 2 && counts.burned_sequences == 0,
        "Records admission turned away are refused, not burned");
  // Two numbers were taken and no record was made: those are burned.
  counts = reb::BrowserStreamEndCounts(1, 11, 8, 0, 0);
  Check(counts.burned_sequences == 2,
        "A number no record and no refusal explains is the only thing called burned");
  // A stream that issued nothing ends with last one before first.
  counts = reb::BrowserStreamEndCounts(1, 1, 0, 0, 0);
  Check(counts.first_sequence == 1 && counts.last_sequence == 0, "An empty stream is first - 1");
  // More records sent or dropped than numbers issued is cut to the numbers.
  counts = reb::BrowserStreamEndCounts(1, 4, 100, 100, 0);
  Check(counts.queue_drops == 3 && counts.burned_sequences == 0,
        "Counts beyond the numbers issued are cut to them");
  std::cout << "PASS the browser stream's end record counts sent, dropped, refused and burned "
               "numbers\n";
}
