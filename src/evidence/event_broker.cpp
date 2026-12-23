#include "reb/event_broker.hpp"

#include "reb/broker_refusal.hpp"

#include <algorithm>
#include <chrono>
#include <limits>
#include <stdexcept>

namespace reb {

namespace {

std::uint64_t MonotonicTimeNs() noexcept {
  return static_cast<std::uint64_t>(std::chrono::duration_cast<std::chrono::nanoseconds>(
                                        std::chrono::steady_clock::now().time_since_epoch())
                                        .count());
}

void SaturateAdd(std::uint64_t& total, bool& saturated, const std::uint64_t amount) noexcept {
  if (amount > std::numeric_limits<std::uint64_t>::max() - total) {
    total = std::numeric_limits<std::uint64_t>::max();
    saturated = true;
    return;
  }
  total += amount;
}

// A producer writes the reason it stopped as the payload: a lowercase letter,
// then lowercase letters, digits or underscores. The same rule as `named_gap`
// in apps/origin-trace-backend/src/event_window.rs.
bool NamesAReason(const EventRecord& event) noexcept {
  const std::span<const std::byte> payload = InlinePayload(event);
  if (payload.empty() ||
      (event.header.flags & static_cast<std::uint16_t>(EventFlag::kPayloadTruncated)) != 0) {
    return false;
  }
  const auto lowercase = [](const std::byte byte) {
    const auto character = std::to_integer<unsigned char>(byte);
    return character >= static_cast<unsigned char>('a') &&
           character <= static_cast<unsigned char>('z');
  };
  return lowercase(payload.front()) && std::ranges::all_of(payload, [&](const std::byte byte) {
           const auto character = std::to_integer<unsigned char>(byte);
           return lowercase(byte) || character == static_cast<unsigned char>('_') ||
                  (character >= static_cast<unsigned char>('0') &&
                   character <= static_cast<unsigned char>('9'));
         });
}

// The payload of any other gap is a decimal drop count. Anything else weighs one
// event, matching the research UI and the native probe queue.
std::uint64_t ReportedQueueDrops(const EventRecord& event) noexcept {
  const std::span<const std::byte> payload = InlinePayload(event);
  if (payload.empty() || payload.size() > 20) {
    return 1;
  }
  const auto first = std::to_integer<unsigned char>(payload.front());
  if (first < static_cast<unsigned char>('1') || first > static_cast<unsigned char>('9')) {
    return 1;
  }
  std::uint64_t count = 0;
  for (const std::byte byte : payload) {
    const auto digit = std::to_integer<unsigned char>(byte);
    if (digit < static_cast<unsigned char>('0') || digit > static_cast<unsigned char>('9')) {
      return 1;
    }
    const auto value = static_cast<std::uint64_t>(digit - static_cast<unsigned char>('0'));
    if (count > (std::numeric_limits<std::uint64_t>::max() - value) / 10) {
      return 1;
    }
    count = count * 10 + value;
  }
  return count;
}

}  // namespace

bool SessionPolicy::IsValid() const noexcept {
  return category_mask != 0 && (category_mask & ~kAllEventCategoryMask) == 0 &&
         expires_at_monotonic_ns != 0;
}

bool SessionPolicy::Allows(const EventCategory category) const noexcept {
  const std::uint64_t category_bit = EventCategoryMask(category);
  return category_bit != 0 && (category_mask & category_bit) != 0;
}

bool SessionPolicy::IsExpired(const std::uint64_t monotonic_now_ns) const noexcept {
  return monotonic_now_ns >= expires_at_monotonic_ns;
}

bool SessionPolicy::IsExpiredRecord(const std::uint64_t monotonic_now_ns,
                                    const std::uint64_t record_time_ns) const noexcept {
  if (!IsExpired(monotonic_now_ns)) {
    return false;
  }
  const std::uint64_t limit =
      expires_at_monotonic_ns > std::numeric_limits<std::uint64_t>::max() - kExpiryAllowanceNs
          ? std::numeric_limits<std::uint64_t>::max()
          : expires_at_monotonic_ns + kExpiryAllowanceNs;
  return record_time_ns >= limit;
}

EventBroker::EventBroker(const std::size_t capacity, const SessionPolicy policy)
    : capacity_(capacity), policy_(policy) {
  if (capacity == 0) {
    throw std::invalid_argument("EventBroker capacity must be greater than zero");
  }
  if (!policy.IsValid()) {
    throw std::invalid_argument("EventBroker session policy is invalid");
  }
  events_.reserve(capacity);
  sequence_trackers_.reserve(capacity);
}

void EventBroker::EvictSequenceTracker() {
  const auto found = sequence_trackers_.find(stream_insertion_order_.front());
  missing_interval_count_ -= found->second.missing.size();
  sequence_trackers_.erase(found);
  stream_insertion_order_.pop_front();
  ++stats_.sequence_tracking_evictions;
}
void EventBroker::TrackSequence(const StreamKey& stream, const std::uint64_t sequence) {
  auto found = sequence_trackers_.find(stream);
  if (found == sequence_trackers_.end()) {
    if (sequence_trackers_.size() == capacity_)
      EvictSequenceTracker();
    sequence_trackers_.emplace(stream, SequenceTracker{sequence, sequence, {}});
    stream_insertion_order_.push_back(stream);
    return;
  }
  auto& tracker = found->second;
  const auto previous_size = tracker.missing.size();
  if (sequence > tracker.high) {
    if (sequence - tracker.high > 1)
      tracker.missing.emplace(tracker.high + 1, sequence - 1);
    tracker.high = sequence;
  } else if (sequence < tracker.low) {
    if (tracker.low - sequence > 1)
      tracker.missing.emplace(sequence + 1, tracker.low - 1);
    tracker.low = sequence;
  } else {
    auto hole = tracker.missing.upper_bound(sequence);
    if (hole != tracker.missing.begin()) {
      --hole;
      const auto [first, last] = *hole;
      if (sequence <= last) {
        tracker.missing.erase(hole);
        if (first < sequence)
          tracker.missing.emplace(first, sequence - 1);
        if (sequence < last)
          tracker.missing.emplace(sequence + 1, last);
      }
    }
  }
  missing_interval_count_ -= previous_size;
  missing_interval_count_ += tracker.missing.size();
  // Bound all interval storage, not just process streams. Evicted uncertainty
  // is explicit, never frozen as a fabricated permanent loss.
  while (missing_interval_count_ > capacity_)
    EvictSequenceTracker();
}

void EventBroker::SetExpiry(const std::uint64_t expires_at_monotonic_ns) {
  std::scoped_lock lock(mutex_);
  policy_.expires_at_monotonic_ns = expires_at_monotonic_ns;
}

IngestStatus EventBroker::Ingest(const EventRecord& event, EventRecord* const refusal) {
  return IngestAt(event, MonotonicTimeNs(), refusal);
}

void EventBroker::Retain(const EventRecord& event) {
  if (events_.size() == capacity_) {
    events_[next_event_] = event;
    ++stats_.evicted;
  } else {
    events_.push_back(event);
  }
  if (++next_event_ == capacity_) {
    next_event_ = 0;
  }
}

IngestStatus EventBroker::IngestAt(const EventRecord& event,
                                   const std::uint64_t monotonic_now_ns,
                                   EventRecord* const refusal) {
  std::scoped_lock lock(mutex_);
  if (const EventRefusal reason = EventRefusalOf(event); reason != EventRefusal::kNone) {
    ++stats_.invalid;
    // The policy applies as it would to a valid record: nothing is stored
    // after expiry or for an excluded category. An unknown category cannot be
    // matched against the mask, so its refusal is kept.
    const EventCategory category =
        BrokerRefusalCategory(static_cast<std::uint16_t>(event.header.category));
    if (policy_.IsExpired(monotonic_now_ns) ||
        (category != EventCategory::kUnknown && !policy_.Allows(category))) {
      return IngestStatus::kInvalid;
    }
    const bool envelope = IsEnvelopeRefusal(reason);
    const EventRecord record =
        MakeBrokerRefusal(event, reason, monotonic_now_ns, envelope ? broker_sequence_ + 1 : 0);
    if (envelope) {
      ++broker_sequence_;
    }
    // The refusal takes the refused record's place, so its sequence number is
    // accounted for rather than left as an unexplained hole.
    TrackSequence({record.header.session_id, record.header.process_id},
                  record.header.sequence_number);
    Retain(record);
    ++stats_.refusals_recorded;
    if (refusal) {
      *refusal = record;
    }
    return IngestStatus::kRefused;
  }
  // A stream end accounts for what the session recorded; it observes nothing
  // the category mask or the deadline could withhold. Refusing it would turn a
  // session that expired or masked its categories into one that never reported
  // its final counts. An observation is expired by its own time, not by its
  // arrival (SessionPolicy::IsExpiredRecord).
  const bool stream_end = event.header.type == EventType::kCaptureStreamEnd;
  if (!stream_end && policy_.IsExpiredRecord(monotonic_now_ns, event.header.monotonic_time_ns)) {
    ++stats_.expired;
    return IngestStatus::kSessionExpired;
  }
  if (!stream_end && !policy_.Allows(event.header.category)) {
    ++stats_.category_rejected;
    return IngestStatus::kCategoryRejected;
  }

  TrackSequence({event.header.session_id, event.header.process_id}, event.header.sequence_number);

  if (event.header.type == EventType::kGap) {
    // An omission a producer named is no drop: nothing met a full queue.
    if (NamesAReason(event)) {
      ++stats_.named_gaps;
    } else {
      SaturateAdd(stats_.queue_drops, stats_.queue_drops_saturated, ReportedQueueDrops(event));
    }
  }

  Retain(event);
  ++stats_.accepted;
  if (stream_end) {
    ++stats_.stream_ends;
  }
  return IngestStatus::kAccepted;
}

std::vector<EventRecord> EventBroker::Snapshot(const std::size_t limit) const {
  std::scoped_lock lock(mutex_);
  const std::size_t count = std::min(limit, events_.size());
  std::vector<EventRecord> snapshot;
  snapshot.reserve(count);
  if (count == 0) {
    return snapshot;
  }
  // This low-level ring retains the newest arrivals in chronological order. The
  // disk-backed API owns independent general/network windows; a snapshot must
  // not imply that evicted records remain in this ring.
  const std::size_t start =
      next_event_ >= count ? next_event_ - count : events_.size() - (count - next_event_);
  const std::size_t first_count = std::min(count, events_.size() - start);
  const auto begin = events_.begin() + static_cast<std::ptrdiff_t>(start);
  snapshot.insert(snapshot.end(), begin, begin + static_cast<std::ptrdiff_t>(first_count));
  snapshot.insert(snapshot.end(), events_.begin(),
                  events_.begin() + static_cast<std::ptrdiff_t>(count - first_count));
  return snapshot;
}

BrokerStats EventBroker::Stats() const {
  std::scoped_lock lock(mutex_);
  auto result = stats_;
  result.sequence_gaps = 0;
  result.sequence_gaps_saturated = false;
  for (const auto& [stream, tracker] : sequence_trackers_) {
    static_cast<void>(stream);
    for (const auto& [first, last] : tracker.missing) {
      SaturateAdd(result.sequence_gaps, result.sequence_gaps_saturated, last - first + 1);
    }
  }
  return result;
}

std::size_t EventBroker::Size() const {
  std::scoped_lock lock(mutex_);
  return events_.size();
}

}  // namespace reb
