// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_WEBSOCKET_PUMP_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_WEBSOCKET_PUMP_H_

#include <cstddef>
#include <cstdint>
#include <deque>
#include <span>
#include <string>
#include <utility>
#include <vector>

#include "base/memory/raw_ref.h"

namespace reb {

// Moves one direction of a WebSocket through the browser process
// (native_websocket_relay.h): announcements and events arrive on one pipe and
// the bytes of the messages on another, and both leave in the order they came.
// Each part is recorded before it is passed on, from a copy the page cannot
// change. Knows neither Mojo nor the recorder, so tests/ can run it.
class NativeWebSocketPump final {
 public:
  enum class Kind : std::uint8_t { kData, kPageClose, kServerClose, kDropped, kEnded };

  // One message on the pipe of announcements, in what of it the kind needs.
  struct Item final {
    Kind kind = Kind::kData;
    // kData: the wire's type of the frame, whether it ends its message, and how
    // many bytes follow on the pipe of bytes.
    std::uint8_t type = 0;
    bool last = true;
    std::uint64_t left = 0;
    // The others: close code or disconnect reason, and its text.
    std::uint32_t code = 0;
    bool clean = false;
    std::string reason{};
  };

  enum class State : std::uint8_t { kReady, kWait, kClosed };

  // The two pipes of bytes, the other side and the recorder.
  class Ends {
   public:
    // Copies up to `into` from the front of the source and takes nothing.
    virtual State Peek(std::span<std::uint8_t> into, std::size_t& size) = 0;
    virtual void Take(std::size_t size) = 0;
    // The bytes Put() takes now, and at least one when ready.
    virtual State Room(std::size_t& size) = 0;
    virtual void Put(std::span<const std::uint8_t> bytes) = 0;
    // The source ended inside a message, so its reader has to see that too.
    virtual void CloseTarget() = 0;
    // Announces a frame, or passes an event on. Never destroys the pump.
    virtual void Forward(const Item& item) = 0;
    // False when the recorder has no room: nothing was recorded.
    virtual bool Record(const Item& item, bool last, std::span<const std::uint8_t> bytes) = 0;

   protected:
    ~Ends() = default;
  };

  // Why Run() stopped. kYield: it did enough for one turn and wants another.
  enum class Step : std::uint8_t { kIdle, kWaitSource, kWaitTarget, kWaitRecord, kYield };

  explicit NativeWebSocketPump(Ends& ends) : ends_(ends) {}
  NativeWebSocketPump(const NativeWebSocketPump&) = delete;
  NativeWebSocketPump& operator=(const NativeWebSocketPump&) = delete;

  void Push(Item item) { queue_.push_back(std::move(item)); }
  [[nodiscard]] Step Run();
  // From here on bytes are recorded and passed to nobody.
  void Discard() noexcept { discard_ = true; }
  void Clear() noexcept {
    queue_.clear();
    announced_ = false;
  }
  [[nodiscard]] bool idle() const noexcept { return queue_.empty(); }

 private:
  const raw_ref<Ends> ends_;
  std::deque<Item> queue_;
  std::vector<std::uint8_t> chunk_;
  // The front item, a frame, has been announced.
  bool announced_ = false;
  bool discard_ = false;
};

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_WEBSOCKET_PUMP_H_
