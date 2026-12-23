// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/browser/native_websocket_pump.h"

#include <algorithm>

namespace reb {
namespace {

constexpr std::size_t kChunkBytes = 64U * 1024U;
// The UI thread's other work waits no longer than this many bytes take, and an
// item without bytes counts as some.
constexpr std::size_t kTurnBytes = 1024U * 1024U;
constexpr std::size_t kItemBytes = 256;

}  // namespace

NativeWebSocketPump::Step NativeWebSocketPump::Run() {
  std::size_t moved = 0;
  while (!queue_.empty()) {
    if (moved >= kTurnBytes) {
      return Step::kYield;
    }
    if (queue_.front().kind != Kind::kData) {
      const Item event = std::move(queue_.front());
      queue_.pop_front();
      moved += kItemBytes;
      ends_->Forward(event);
      continue;
    }
    Item& frame = queue_.front();
    if (!announced_ && !discard_) {
      ends_->Forward(frame);
    }
    announced_ = true;
    std::size_t size = 0;
    if (frame.left != 0) {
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
      const std::size_t wanted = static_cast<std::size_t>(
          std::min<std::uint64_t>(frame.left, std::min(room, kChunkBytes)));
      const State source = ends_->Peek(std::span(chunk_).first(wanted), size);
      if (source == State::kWait) {
        return Step::kWaitSource;
      }
      if (source == State::kClosed) {
        ends_->CloseTarget();
        discard_ = true;
        announced_ = false;
        queue_.pop_front();
        continue;
      }
    }
    const std::span<const std::uint8_t> bytes = std::span(chunk_).first(size);
    if (!ends_->Record(frame, frame.last && size == frame.left, bytes)) {
      return Step::kWaitRecord;
    }
    if (size != 0) {
      ends_->Take(size);
      if (!discard_) {
        ends_->Put(bytes);
      }
      frame.left -= size;
    }
    moved += size + kItemBytes;
    if (frame.left == 0) {
      announced_ = false;
      queue_.pop_front();
    }
  }
  return Step::kIdle;
}

}  // namespace reb
