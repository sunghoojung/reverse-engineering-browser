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
// item without bytes counts as some.
constexpr std::size_t kTurnBytes = 1024U * 1024U;
constexpr std::size_t kItemBytes = 256;
// network::mojom::WebSocketMessageType, which this class does not know.
constexpr std::uint8_t kText = 1;
constexpr std::uint8_t kBinary = 2;
constexpr std::uint8_t kMostEmpty = 64;

bool IsWholeAndEmpty(const NativeWebSocketPump::Item& item) noexcept {
  return item.kind == NativeWebSocketPump::Kind::kData && item.last && item.left == 0 &&
         (item.type == kText || item.type == kBinary);
}

}  // namespace

void NativeWebSocketPump::Push(Item item) {
  ending_ = ending_ || item.kind == Kind::kDropped || item.kind == Kind::kEnded;
  if (!IsWholeAndEmpty(item)) {
    const std::uint64_t missing = item.kind == Kind::kData ? item.left : 0;
    queue_.push_back({.item = std::move(item), .missing = missing});
    return;
  }
  if (queue_.empty() || queue_.back().empty == 0 || queue_.back().empty == kMostEmpty) {
    queue_.emplace_back();
  }
  Entry& entry = queue_.back();
  if (item.type == kBinary) {
    entry.binary |= std::uint64_t{1} << entry.empty;
  }
  ++entry.empty;
}

NativeWebSocketPump::Item NativeWebSocketPump::EmptyOf(const Entry& entry,
                                                       const std::uint8_t at) noexcept {
  return {.type = ((entry.binary >> at) & 1U) != 0 ? kBinary : kText};
}

void NativeWebSocketPump::PassEvents() {
  discard_ = true;
  for (std::size_t index = passed_; index < queue_.size(); ++index) {
    Entry& entry = queue_[index];
    if (entry.item.kind != Kind::kData && !entry.announced) {
      entry.announced = true;
      ends_->Pass(entry.item);
    }
  }
}

NativeWebSocketPump::Step NativeWebSocketPump::Run() {
  std::size_t moved = 0;
  while (!ending_ && !queue_.empty()) {
    if (moved >= kTurnBytes) {
      return Step::kYield;
    }
    Entry& entry = queue_.front();
    moved += kItemBytes;
    if (entry.item.kind == Kind::kData) {
      const std::uint64_t before = entry.missing;
      const Step step = Move(entry);
      if (step != Step::kIdle) {
        return step;
      }
      moved += static_cast<std::size_t>(before - entry.missing);
      const bool whole =
          entry.empty != 0 ? entry.empty_recorded == entry.empty : entry.missing == 0;
      if (whole) {
        queue_.pop_front();
      }
      continue;
    }
    const Entry event = std::move(entry);
    queue_.pop_front();
    ends_->Note(event.item);
    if (!event.announced) {
      ends_->Pass(event.item);
    }
  }
  return ending_ ? RunToEnd() : Step::kIdle;
}

NativeWebSocketPump::Step NativeWebSocketPump::Move(Entry& entry) {
  const bool empty = entry.empty != 0;
  const Item one = empty ? EmptyOf(entry, entry.empty_recorded) : Item();
  const Item& frame = empty ? one : entry.item;
  if (!entry.announced) {
    entry.announced = true;
    if (!discard_) {
      ends_->Pass(frame);
    }
  }
  std::size_t size = 0;
  if (entry.missing != 0) {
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
    const auto wanted = static_cast<std::size_t>(
        std::min<std::uint64_t>(entry.missing, std::min(room, kChunkBytes)));
    const State source = ends_->Peek(std::span(chunk_).first(wanted), size);
    if (source == State::kWait) {
      return Step::kWaitSource;
    }
    if (source == State::kClosed) {
      ends_->CloseTarget();
      discard_ = true;
      entry.missing = 0;
      return Step::kIdle;
    }
  }
  const std::span<const std::uint8_t> bytes = std::span(chunk_).first(size);
  if (!ends_->Record(frame, frame.last && size == entry.missing, bytes)) {
    return Step::kWaitRecord;
  }
  if (size != 0) {
    ends_->Take(size);
    if (!discard_) {
      ends_->Put(bytes);
    }
    entry.missing -= size;
  }
  if (empty) {
    ++entry.empty_recorded;
    ++entry.empty_passed;
    entry.announced = false;
  }
  return Step::kIdle;
}

NativeWebSocketPump::Step NativeWebSocketPump::RunToEnd() {
  const bool taken = TakeRest();
  const Step record = RecordRest();
  const Step pass = PassRest();
  const std::size_t done = std::min(recorded_, passed_);
  queue_.erase(queue_.begin(), queue_.begin() + static_cast<std::ptrdiff_t>(done));
  recorded_ -= done;
  passed_ -= done;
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

bool NativeWebSocketPump::TakeRest() {
  for (Entry& entry : queue_) {
    while (entry.missing != 0) {
      chunk_.resize(kChunkBytes);
      const auto wanted =
          static_cast<std::size_t>(std::min<std::uint64_t>(entry.missing, kChunkBytes));
      std::size_t size = 0;
      const State source = ends_->Peek(std::span(chunk_).first(wanted), size);
      if (source == State::kWait) {
        return false;
      }
      if (source == State::kClosed) {
        entry.cut = true;
        entry.missing = 0;
        break;
      }
      const auto bytes = std::span<const std::uint8_t>(chunk_).first(size);
      entry.bytes.insert(entry.bytes.end(), bytes.begin(), bytes.end());
      entry.missing -= size;
      ends_->Take(size);
    }
  }
  return true;
}

NativeWebSocketPump::Step NativeWebSocketPump::RecordRest() {
  std::size_t moved = 0;
  for (; recorded_ < queue_.size(); ++recorded_) {
    Entry& entry = queue_[recorded_];
    if (entry.item.kind != Kind::kData) {
      ends_->Note(entry.item);
      continue;
    }
    for (; entry.empty_recorded < entry.empty; ++entry.empty_recorded) {
      if (moved >= kTurnBytes) {
        return Step::kYield;
      }
      if (!ends_->Record(EmptyOf(entry, entry.empty_recorded), true, {})) {
        return Step::kWaitRecord;
      }
      moved += kItemBytes;
    }
    if (entry.empty != 0) {
      continue;
    }
    const auto rest = std::span<const std::uint8_t>(entry.bytes).subspan(entry.bytes_recorded);
    const bool whole = entry.missing == 0 && !entry.cut;
    // An empty frame can still be the last of its message.
    if (!rest.empty() || (whole && entry.bytes.empty())) {
      if (!ends_->Record(entry.item, entry.item.last && whole, rest)) {
        return Step::kWaitRecord;
      }
      entry.bytes_recorded = entry.bytes.size();
    }
    if (entry.missing != 0) {
      return Step::kIdle;
    }
  }
  return Step::kIdle;
}

NativeWebSocketPump::Step NativeWebSocketPump::PassRest() {
  std::size_t moved = 0;
  for (; passed_ < queue_.size(); ++passed_) {
    Entry& entry = queue_[passed_];
    if (entry.item.kind != Kind::kData) {
      if (!entry.announced) {
        entry.announced = true;
        ends_->Pass(entry.item);
      }
      continue;
    }
    for (; entry.empty_passed < entry.empty && !discard_; ++entry.empty_passed) {
      if (moved >= kTurnBytes) {
        return Step::kYield;
      }
      if (!std::exchange(entry.announced, false)) {
        ends_->Pass(EmptyOf(entry, entry.empty_passed));
      }
      moved += kItemBytes;
    }
    if (entry.empty != 0 || discard_) {
      continue;
    }
    if (!std::exchange(entry.announced, true)) {
      ends_->Pass(entry.item);
    }
    while (entry.bytes_passed < entry.bytes.size() && !discard_) {
      std::size_t room = 0;
      const State target = ends_->Room(room);
      if (target == State::kWait) {
        return Step::kWaitTarget;
      }
      discard_ = target == State::kClosed;
      if (!discard_) {
        const auto rest = std::span<const std::uint8_t>(entry.bytes).subspan(entry.bytes_passed);
        const std::size_t size = std::min(room, rest.size());
        ends_->Put(rest.first(size));
        entry.bytes_passed += size;
      }
    }
    if (entry.missing != 0 && !discard_) {
      return Step::kIdle;
    }
    if (entry.cut && !discard_) {
      ends_->CloseTarget();
      discard_ = true;
    }
  }
  return Step::kIdle;
}

}  // namespace reb
