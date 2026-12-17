#include <atomic>
#include <charconv>
#include <chrono>
#include <cstddef>
#include <cstdint>
#include <iostream>
#include <limits>
#include <string>
#include <string_view>
#include <system_error>
#include <thread>

#include "native_checks.hpp"
#include "reb/broker_refusal.hpp"
#include "reb/event.hpp"
#include "reb/spsc_ring.hpp"

namespace {

using event_demo::CheckNativeConsoleMessages;
using event_demo::CheckNativeQueueClose;
using event_demo::CheckNativeQueueLimits;
using event_demo::CheckNativeQueueNotifications;
using event_demo::CheckNativeQueueProducers;
using event_demo::CheckNativeQueueSequences;
using event_demo::CheckNativeWorkerAuthority;
using event_demo::CheckNativeWorkerMessageTags;
using event_demo::CheckNativeWorkerObservationConcurrency;
using event_demo::CheckNativeWorkerObservations;
using event_demo::CheckNativeWorkerSourceConcurrency;
using event_demo::CheckNativeWorkerSources;
using event_demo::CheckNativeWorkerSourceUrls;
using event_demo::CheckNativeWorkerTransfer;
using event_demo::CheckNativeWorkerTransferControls;
using event_demo::CheckNativeWorkerTransferLifetime;
using event_demo::CheckNativeWorkerTransferPressure;
using event_demo::CheckNativeWorkerTransferRejection;
using event_demo::CheckNativeWorkerTransferRetirement;
using event_demo::MeasureNativeQueueReuse;

constexpr std::uint64_t kSessionId = 1;
constexpr std::uint64_t kEventCount = 100'000;
constexpr std::uint64_t kDefaultQueueIterations = 500'000;

std::uint64_t MonotonicTimeNs() {
  return static_cast<std::uint64_t>(std::chrono::duration_cast<std::chrono::nanoseconds>(
                                        std::chrono::steady_clock::now().time_since_epoch())
                                        .count());
}

bool RunEventDemo() {
  reb::SpscRing<reb::EventRecord, 1024> ring;
  std::atomic<bool> producer_done{false};
  std::uint64_t consumed = 0;

  std::thread producer([&ring, &producer_done] {
    for (std::uint64_t sequence = 1; sequence <= kEventCount; ++sequence) {
      const reb::EventRecord event =
          reb::MakeEvent(reb::EventCategory::kCanvas, reb::EventType::kApiCall, sequence,
                         MonotonicTimeNs(), kSessionId);
      static_cast<void>(ring.TryPush(event));
    }
    producer_done.store(true, std::memory_order_release);
  });

  reb::EventRecord event{};
  while (!producer_done.load(std::memory_order_acquire) || ring.SizeApprox() != 0) {
    if (ring.TryPop(event)) {
      ++consumed;
    } else {
      std::this_thread::yield();
    }
  }

  producer.join();

  std::cout << "Reverse Engineering Browser event demo\n"
            << "Produced: " << kEventCount << '\n'
            << "Consumed: " << consumed << '\n'
            << "Dropped:  " << ring.DroppedCount() << '\n'
            << "Category: " << reb::EventCategoryName(event.header.category) << '\n'
            << "Type:     " << reb::EventTypeName(event.header.type) << '\n';

  if (consumed + ring.DroppedCount() != kEventCount) {
    std::cerr << "Event accounting mismatch\n";
    return false;
  }

  return true;
}

bool CheckEventJson() {
  reb::EventRecord event = reb::MakeEvent(reb::EventCategory::kRuntime, reb::EventType::kApiCall,
                                          std::numeric_limits<std::uint64_t>::max(),
                                          std::numeric_limits<std::uint64_t>::max(),
                                          std::numeric_limits<std::uint64_t>::max());
  // The widest producer process ID; the next is the broker's own.
  event.header.process_id = reb::kBrokerProcessId - 1;
  event.header.thread_id = std::numeric_limits<std::uint32_t>::max();
  event.header.tab_id = std::numeric_limits<std::uint32_t>::max();
  event.header.navigation_id = std::numeric_limits<std::uint64_t>::max();
  event.header.frame_id = std::numeric_limits<std::uint64_t>::max();
  event.header.artifact_id = std::numeric_limits<std::uint64_t>::max();
  event.header.parent_event_id = std::numeric_limits<std::uint64_t>::max();
  event.header.request_id = std::numeric_limits<std::uint64_t>::max();
  event.header.browser_context_id_high = std::numeric_limits<std::uint64_t>::max();
  event.header.browser_context_id_low = std::numeric_limits<std::uint64_t>::max();
  event.header.encoded_data_length = std::numeric_limits<std::int64_t>::min();
  event.header.decoded_body_length = std::numeric_limits<std::int64_t>::max();
  event.header.status_code = std::numeric_limits<std::int32_t>::max();
  event.header.error_code = std::numeric_limits<std::int32_t>::min();
  event.header.resource_type = std::numeric_limits<std::uint16_t>::max();
  event.header.flags = 7;
  event.header.initiator_request_id = std::numeric_limits<std::uint32_t>::max();
  event.header.initiator_process_id = std::numeric_limits<std::uint32_t>::max();
  constexpr std::string_view kPrefix =
      "{\"protocol_version\":3,\"session_id\":\"18446744073709551615\","
      "\"sequence_number\":\"18446744073709551615\",\"monotonic_time_ns\":\"18446744073709551615\","
      "\"process_id\":4294967294,\"thread_id\":4294967295,\"tab_id\":4294967295,"
      "\"navigation_id\":\"18446744073709551615\",\"frame_id\":\"18446744073709551615\","
      "\"artifact_id\":\"18446744073709551615\",\"parent_event_id\":\"18446744073709551615\","
      "\"request_id\":\"18446744073709551615\",\"browser_context_id_high\":"
      "\"18446744073709551615\","
      "\"browser_context_id_low\":\"18446744073709551615\","
      "\"encoded_data_length\":\"-9223372036854775808\",\"decoded_body_length\":"
      "\"9223372036854775807\","
      "\"status_code\":2147483647,\"error_code\":-2147483648,\"resource_type\":65535,\"flags\":7,"
      "\"initiator_request_id\":4294967295,\"initiator_process_id\":4294967295,"
      "\"payload_truncated\":true,\"category\":\"runtime\",\"type\":\"api_call\",\"payload_size\":";
  constexpr std::string_view kHex = "0123456789abcdef";
  std::size_t checked = 0;
  for (unsigned offset = 0; offset < 256; ++offset) {
    for (std::size_t index = 0; index < event.inline_payload.size(); ++index) {
      event.inline_payload[index] = static_cast<std::byte>((offset + index) % 256);
    }
    std::string expected_payload;
    for (std::size_t size = 0; size <= event.inline_payload.size(); ++size) {
      event.header.payload_size = static_cast<std::uint32_t>(size);
      const auto matches_json = [&] {
        const std::string expected =
            std::string(kPrefix) + std::to_string(event.header.payload_size) +
            ",\"payload_encoding\":\"hex\",\"payload\":\"" + expected_payload + "\"}";
        return reb::EventToJson(event) == expected;
      };
      if (!reb::IsValidEvent(event) || !matches_json()) {
        return false;
      }
      ++checked;
      if (size == event.inline_payload.size()) {
        // Invalid lengths remain rejected, and direct callers still encode only
        // the bounded inline bytes without overflowing the output size.
        for (const std::uint32_t invalid_size :
             {static_cast<std::uint32_t>(reb::kInlinePayloadSize + 1),
              std::numeric_limits<std::uint32_t>::max()}) {
          event.header.payload_size = invalid_size;
          if (reb::IsValidEvent(event) || !matches_json()) {
            return false;
          }
          ++checked;
        }
        break;
      }
      const unsigned value = std::to_integer<unsigned>(event.inline_payload[size]);
      expected_payload.push_back(kHex[value / 16]);
      expected_payload.push_back(kHex[value % 16]);
    }
  }
  std::cout << "Event JSON: checked=" << checked
            << " all_payload_sizes=passed all_byte_values=passed oversized=passed\n";
  return true;
}

bool ParseIterations(const int argc, char* argv[], std::uint64_t& iterations) {
  if (argc == 1) {
    return true;
  }
  if (argc != 3 || std::string_view(argv[1]) != "--queue-iterations") {
    return false;
  }
  const std::string_view value(argv[2]);
  const auto result = std::from_chars(value.data(), value.data() + value.size(), iterations);
  return result.ec == std::errc{} && result.ptr == value.data() + value.size() && iterations != 0;
}

}  // namespace

int main(const int argc, char* argv[]) {
  std::uint64_t iterations = kDefaultQueueIterations;
  if (!ParseIterations(argc, argv, iterations)) {
    std::cerr << "Usage: " << argv[0] << " [--queue-iterations COUNT]\n";
    return 2;
  }
  if (!RunEventDemo() || !CheckEventJson() || !CheckNativeConsoleMessages() ||
      !CheckNativeQueueLimits() || !CheckNativeQueueClose() || !CheckNativeQueueSequences() ||
      !CheckNativeWorkerTransferLifetime() || !CheckNativeWorkerAuthority() ||
      !CheckNativeWorkerTransfer() || !CheckNativeWorkerTransferPressure() ||
      !CheckNativeWorkerTransferRejection() || !CheckNativeWorkerTransferRetirement() ||
      !CheckNativeWorkerTransferControls() || !CheckNativeWorkerObservations() ||
      !CheckNativeWorkerMessageTags() || !CheckNativeWorkerObservationConcurrency() ||
      !CheckNativeWorkerSources() || !CheckNativeWorkerSourceUrls() ||
      !CheckNativeWorkerSourceConcurrency() || !CheckNativeQueueProducers() ||
      !MeasureNativeQueueReuse(iterations) || !CheckNativeQueueNotifications(iterations)) {
    std::cerr << "Native event/console/worker queue validation failed\n";
    return 1;
  }
  return 0;
}
