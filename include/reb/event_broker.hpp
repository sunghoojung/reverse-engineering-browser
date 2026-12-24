#ifndef REB_EVENT_BROKER_HPP_
#define REB_EVENT_BROKER_HPP_

#include <cstddef>
#include <cstdint>
#include <deque>
#include <functional>
#include <limits>
#include <map>
#include <mutex>
#include <unordered_map>
#include <vector>

#include "reb/event.hpp"

namespace reb {

enum class IngestStatus {
  kAccepted,
  // Refused at validation; a broker_refusal record stands in its place
  // (protocol/broker-refusal-v1.md).
  kRefused,
  // Refused at validation and nothing is stored: the session excludes the
  // record's category or has expired, so a valid record would leave nothing.
  kInvalid,
  kCategoryRejected,
  kSessionExpired,
};

inline constexpr std::uint64_t kAllEventCategoryMask =
    (std::uint64_t{1} << static_cast<std::uint16_t>(EventCategory::kRuntime)) - 1;

[[nodiscard]] constexpr std::uint64_t EventCategoryMask(const EventCategory category) noexcept {
  const auto value = static_cast<std::uint16_t>(category);
  return value == 0 || value > static_cast<std::uint16_t>(EventCategory::kRuntime)
             ? 0
             : std::uint64_t{1} << (value - 1U);
}

struct SessionPolicy final {
  std::uint64_t category_mask = kAllEventCategoryMask;
  std::uint64_t expires_at_monotonic_ns = std::numeric_limits<std::uint64_t>::max();

  [[nodiscard]] bool IsValid() const noexcept;
  [[nodiscard]] bool Allows(EventCategory category) const noexcept;
  [[nodiscard]] bool IsExpired(std::uint64_t monotonic_now_ns) const noexcept;
  // How far past the deadline a record's own time may lie and still be kept.
  // The producer and the broker read the same monotonic clock on one machine;
  // this covers the few reads and the batching between them.
  static constexpr std::uint64_t kExpiryAllowanceNs = 5'000'000'000ULL;
  // An observation is judged by when it was made, not by when it reached the
  // broker: after a stop or the deadline the broker keeps reading a connected
  // browser until it closes, and what the browser made before the deadline
  // and flushed afterwards is evidence of the session, not a late record. It
  // is expired only when the deadline has passed and its own time lies at
  // least kExpiryAllowanceNs beyond it.
  [[nodiscard]] bool IsExpiredRecord(std::uint64_t monotonic_now_ns,
                                     std::uint64_t record_time_ns) const noexcept;
};

struct BrokerStats final {
  std::uint64_t accepted = 0;
  // Every record refused at validation; refusals_recorded of them left a
  // broker_refusal record, the rest a category or session the policy excludes.
  std::uint64_t invalid = 0;
  std::uint64_t refusals_recorded = 0;
  std::uint64_t category_rejected = 0;
  std::uint64_t expired = 0;
  // Currently absent IDs within observed bounds; late arrivals retract holes.
  // Explicit tracking eviction makes this an incomplete lower bound.
  std::uint64_t sequence_gaps = 0;
  bool sequence_gaps_saturated = false;
  // Events a full queue refused: the sum of the counts that accepted gap records
  // carry. This survives ring eviction, so a capped snapshot can still report
  // drops whose records are no longer retained.
  std::uint64_t queue_drops = 0;
  bool queue_drops_saturated = false;
  // Accepted gap records that name a producer's reason, such as a filled
  // sampling budget. A declared omission, never part of `queue_drops`.
  std::uint64_t named_gaps = 0;
  std::uint64_t sequence_tracking_evictions = 0;
  std::uint64_t evicted = 0;
  // capture_stream_end records accepted. They are part of `accepted`: this says
  // how many producers reported their final counts.
  std::uint64_t stream_ends = 0;
};

class EventBroker final {
 public:
  explicit EventBroker(std::size_t capacity, SessionPolicy policy = {});

  EventBroker(const EventBroker&) = delete;
  EventBroker& operator=(const EventBroker&) = delete;

  // On kRefused, `refusal` (when given) receives the broker_refusal record
  // the store keeps in the refused record's place.
  [[nodiscard]] IngestStatus Ingest(const EventRecord& event, EventRecord* refusal = nullptr);
  [[nodiscard]] IngestStatus IngestAt(const EventRecord& event,
                                      std::uint64_t monotonic_now_ns,
                                      EventRecord* refusal = nullptr);
  // Moves the session's deadline: its time runs from the browser's connection,
  // which the broker does not know when it is made.
  void SetExpiry(std::uint64_t expires_at_monotonic_ns);
  [[nodiscard]] std::vector<EventRecord> Snapshot(std::size_t limit) const;
  [[nodiscard]] BrokerStats Stats() const;
  [[nodiscard]] std::size_t Size() const;

 private:
  struct StreamKey final {
    std::uint64_t session_id = 0;
    std::uint32_t process_id = 0;

    bool operator==(const StreamKey&) const = default;
  };

  struct StreamKeyHash final {
    [[nodiscard]] std::size_t operator()(const StreamKey& key) const noexcept {
      return std::hash<std::uint64_t>{}(key.session_id) ^
             (std::hash<std::uint32_t>{}(key.process_id) << 1U);
    }
  };

  struct SequenceTracker final {
    std::uint64_t low = 0, high = 0;
    std::map<std::uint64_t, std::uint64_t> missing;
  };
  void EvictSequenceTracker();
  void TrackSequence(const StreamKey& stream, std::uint64_t sequence);
  void Retain(const EventRecord& event);

  const std::size_t capacity_;
  mutable std::mutex mutex_;
  SessionPolicy policy_;
  // Slots grow into reserved storage, then overwrite the oldest retained event.
  std::vector<EventRecord> events_;
  std::size_t next_event_ = 0;
  BrokerStats stats_;
  // The broker's own stream: refusals whose header could not be read.
  std::uint64_t broker_sequence_ = 0;
  std::unordered_map<StreamKey, SequenceTracker, StreamKeyHash> sequence_trackers_;
  std::size_t missing_interval_count_ = 0;
  std::deque<StreamKey> stream_insertion_order_;
};

}  // namespace reb

#endif  // REB_EVENT_BROKER_HPP_
