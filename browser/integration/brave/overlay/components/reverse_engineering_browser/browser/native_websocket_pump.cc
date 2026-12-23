// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/browser/native_websocket_pump.h"

#include <algorithm>
#include <utility>

namespace reb {
namespace {

constexpr std::size_t kChunkBytes = 64U * 1024U;
// The UI thread's other work waits no longer than this many bytes take, and an
// item counts as some besides its own.
constexpr std::size_t kTurnBytes = 1024U * 1024U;
constexpr std::size_t kItemBytes = 256;
// network::mojom::WebSocketMessageType, which this class does not know.
constexpr std::uint8_t kText = 1;
constexpr std::uint8_t kBinary = 2;

bool IsWholeAndEmpty(const NativeWebSocketPump::Item& item) noexcept {
  return item.kind == NativeWebSocketPump::Kind::kData && item.last && item.left == 0 &&
         (item.type == kText || item.type == kBinary);
}

}  // namespace

NativeWebSocketPump::NativeWebSocketPump(Ends& ends) : ends_(ends) {}
NativeWebSocketPump::~NativeWebSocketPump() = default;

void NativeWebSocketPump::Push(Item item) {
  if (!rest_ && (item.kind == Kind::kDropped || item.kind == Kind::kEnded)) {
    rest_.emplace();
    rest_->taken = front_.done;
    rest_->recorded = front_;
    rest_->passed = front_;
  }
  if (item.kind != Kind::kData) {
    queue_.push_back({.size = events_.size(), .kind = item.kind});
    events_.push_back(std::move(item));
    return;
  }
  const bool run = IsWholeAndEmpty(item);
  if (run && !rest_ && !queue_.empty() && queue_.back().run && queue_.back().type == item.type) {
    ++queue_.back().size;
    return;
  }
  queue_.push_back({.size = run ? 1 : item.left, .type = item.type, .last = item.last, .run = run});
}

NativeWebSocketPump::Item NativeWebSocketPump::FrameOf(const Entry& entry) {
  return {.type = entry.type, .last = entry.last, .left = entry.run ? 0 : entry.size};
}

void NativeWebSocketPump::Clear() {
  queue_.clear();
  events_.clear();
  front_ = {};
}

NativeWebSocketPump::Step NativeWebSocketPump::Run() {
  std::size_t moved = 0;
  while (!rest_ && !queue_.empty()) {
    if (moved >= kTurnBytes) {
      return Step::kYield;
    }
    moved += kItemBytes;
    const Entry entry = queue_.front();
    if (entry.kind == Kind::kData) {
      const std::uint64_t before = front_.done;
      const Step step = Move(entry);
      if (step != Step::kIdle) {
        return step;
      }
      moved += static_cast<std::size_t>(front_.done - before);
      if (front_.done < entry.size) {
        continue;
      }
    } else {
      const Item& event = events_[static_cast<std::size_t>(entry.size)];
      ends_->Note(event);
      ends_->Pass(event);
    }
    queue_.pop_front();
    front_ = {};
  }
  return rest_ ? RunToEnd() : Step::kIdle;
}

NativeWebSocketPump::Step NativeWebSocketPump::Move(const Entry& entry) {
  const Item frame = FrameOf(entry);
  if (!front_.announced) {
    front_.announced = true;
    if (!discard_) {
      ends_->Pass(frame);
    }
  }
  const std::uint64_t left = entry.run ? 0 : entry.size - front_.done;
  std::size_t size = 0;
  if (left != 0) {
    std::size_t room = kChunkBytes;
    if (!discard_) {
      const State target = ends_->Room(room);
      if (target == State::kWait) {
        return Step::kWaitTarget;
      }
      if (target == State::kClosed) {
        discard_ = true;
        room = kChunkBytes;
      }
    }
    chunk_.resize(kChunkBytes);
    const auto wanted =
        static_cast<std::size_t>(std::min<std::uint64_t>(left, std::min(room, kChunkBytes)));
    const State source = ends_->Peek(std::span(chunk_).first(wanted), size);
    if (source == State::kWait) {
      return Step::kWaitSource;
    }
    if (source == State::kClosed) {
      ends_->CloseTarget();
      discard_ = true;
      front_.done = entry.size;
      return Step::kIdle;
    }
  }
  const std::span<const std::uint8_t> bytes = std::span(chunk_).first(size);
  if (!ends_->Record(frame, frame.last && size == left, bytes)) {
    return Step::kWaitRecord;
  }
  if (size != 0) {
    ends_->Take(size);
    if (!discard_) {
      ends_->Put(bytes);
    }
    front_.done += size;
  }
  if (entry.run) {
    ++front_.done;
    front_.announced = false;
  }
  return Step::kIdle;
}

NativeWebSocketPump::Step NativeWebSocketPump::RunToEnd() {
  const bool taken = TakeRest();
  const Step record = RecordRest(/*all=*/false);
  Step pass = PassRest();
  if ((at_once_ || rest_->cut) && (pass == Step::kWaitTarget || pass == Step::kWaitSource)) {
    // The events are left, and nothing they would wait for.
    discard_ = true;
    pass = PassRest();
  }
  if (record == Step::kYield || pass == Step::kYield) {
    return Step::kYield;
  }
  if (!taken) {
    return Step::kWaitSource;
  }
  // The recorder says itself when it has room, so the reader is the one to wait
  // for when both have none.
  return pass == Step::kIdle ? record : pass;
}

void NativeWebSocketPump::HandOver() {
  if (rest_) {
    // Whether the source still has some makes no difference any more.
    static_cast<void>(TakeRest());
    static_cast<void>(RecordRest(/*all=*/true));
  }
}

bool NativeWebSocketPump::TakeRest() {
  for (; rest_->entry < queue_.size(); ++rest_->entry, rest_->taken = 0) {
    const Entry& entry = queue_[rest_->entry];
    if (entry.kind != Kind::kData || entry.run) {
      continue;
    }
    while (!rest_->cut && rest_->taken < entry.size) {
      chunk_.resize(kChunkBytes);
      const auto wanted =
          static_cast<std::size_t>(std::min<std::uint64_t>(entry.size - rest_->taken, kChunkBytes));
      std::size_t size = 0;
      const State source = ends_->Peek(std::span(chunk_).first(wanted), size);
      if (source == State::kWait) {
        return false;
      }
      if (source == State::kClosed) {
        rest_->cut = true;
        break;
      }
      const auto bytes = std::span<const std::uint8_t>(chunk_).first(size);
      rest_->bytes.insert(rest_->bytes.end(), bytes.begin(), bytes.end());
      rest_->taken += size;
      ends_->Take(size);
    }
  }
  return true;
}

std::span<const std::uint8_t> NativeWebSocketPump::Held(const Place& place) const {
  const Entry& entry = queue_[place.entry];
  const auto held = std::span<const std::uint8_t>(rest_->bytes).subspan(place.at);
  return entry.run ? held.first(0)
                   : held.first(static_cast<std::size_t>(
                         std::min<std::uint64_t>(held.size(), entry.size - place.done)));
}

NativeWebSocketPump::Step NativeWebSocketPump::RecordRest(const bool all) {
  Place& place = rest_->recorded;
  std::size_t moved = 0;
  for (; place.entry < queue_.size(); ++place.entry, place.done = 0) {
    const Entry& entry = queue_[place.entry];
    if (entry.kind != Kind::kData) {
      ends_->Note(events_[static_cast<std::size_t>(entry.size)]);
      continue;
    }
    const Item frame = FrameOf(entry);
    do {
      if (moved >= kTurnBytes && !all) {
        return Step::kYield;
      }
      const std::span<const std::uint8_t> bytes = Held(place);
      const std::uint64_t left = entry.run ? 0 : entry.size - place.done;
      if (bytes.empty() && left != 0) {
        if (rest_->cut || all) {
          break;
        }
        return Step::kIdle;
      }
      if (!ends_->Record(frame, frame.last && bytes.size() == left, bytes)) {
        return Step::kWaitRecord;
      }
      moved += kItemBytes + bytes.size();
      place.at += bytes.size();
      place.done += entry.run ? 1 : bytes.size();
    } while (place.done < entry.size);
  }
  return Step::kIdle;
}

NativeWebSocketPump::Step NativeWebSocketPump::PassRest() {
  Place& place = rest_->passed;
  std::size_t moved = 0;
  for (; place.entry < queue_.size(); ++place.entry, place.done = 0, place.announced = false) {
    const Entry& entry = queue_[place.entry];
    if (entry.kind != Kind::kData) {
      ends_->Pass(events_[static_cast<std::size_t>(entry.size)]);
      continue;
    }
    const Item frame = FrameOf(entry);
    while (!discard_) {
      if (moved >= kTurnBytes) {
        return Step::kYield;
      }
      moved += kItemBytes;
      if (!place.announced) {
        place.announced = true;
        ends_->Pass(frame);
      }
      if (entry.run) {
        place.announced = false;
        if (++place.done == entry.size) {
          break;
        }
        continue;
      }
      if (place.done == entry.size) {
        break;
      }
      const std::span<const std::uint8_t> bytes = Held(place);
      if (bytes.empty() && !rest_->cut) {
        return Step::kWaitSource;
      }
      std::size_t room = 0;
      const State target = bytes.empty() ? State::kClosed : ends_->Room(room);
      if (target == State::kWait) {
        return Step::kWaitTarget;
      }
      if (target == State::kClosed) {
        if (bytes.empty()) {
          ends_->CloseTarget();
        }
        discard_ = true;
        break;
      }
      const std::size_t size = std::min(room, bytes.size());
      ends_->Put(bytes.first(size));
      place.at += size;
      place.done += size;
      moved += size;
    }
  }
  return Step::kIdle;
}

}  // namespace reb
