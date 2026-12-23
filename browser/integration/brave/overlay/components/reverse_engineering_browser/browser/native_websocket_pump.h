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
// (native_websocket_connection.h): announcements and events arrive on one pipe
// and the bytes of the messages on another, and both leave in the order they
// came. Each part is recorded before it is passed on, from a copy the page
// cannot change. Knows neither Mojo nor the recorder, so tests/ can run it.
//
// Once the end of the connection is in the queue nothing comes after it, and
// what is left is no more than the pipe of bytes holds. The pump then takes that
// into its own memory, and the recorder and the reader each go through it at
// their own pace: neither waits for the other any more.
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
    virtual void Pass(const Item& item) = 0;
    // Records an event, which always has room, before or after it is passed on.
    // Never destroys the pump.
    virtual void Note(const Item& event) = 0;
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

  void Push(Item item);
  [[nodiscard]] Step Run();
  // From here on bytes are recorded and passed to nobody.
  void Discard() noexcept { discard_ = true; }
  // Discard(), and the events that wait go to the reader now, in their order.
  void PassEvents();
  void Clear() noexcept {
    queue_.clear();
    recorded_ = 0;
    passed_ = 0;
  }
  // The end of the connection was pushed.
  [[nodiscard]] bool ending() const noexcept { return ending_; }
  // The recorder has everything that was pushed.
  [[nodiscard]] bool recorded() const noexcept { return recorded_ == queue_.size(); }
  // And so has the reader, as far as it gets it.
  [[nodiscard]] bool idle() const noexcept { return queue_.empty(); }
  // The entries that wait, for tests/.
  [[nodiscard]] std::size_t waiting() const noexcept { return queue_.size(); }

 private:
  struct Entry final {
    Item item;
    // kData: what of `item.left` is still on the source.
    std::uint64_t missing = 0;
    // The frame was announced, or the event passed on.
    bool announced = false;
    // Whole messages without a byte take no room in the pipe of bytes, so that
    // pipe does not bound how many wait here, and holding the Mojo receiver back
    // would not either: its messages would wait in this process all the same.
    // 64 of them share an entry: how many it stands for, which of them are
    // binary, the first in the lowest bit, and how many each side has.
    std::uint8_t empty = 0;
    std::uint64_t binary = 0;
    std::uint8_t empty_recorded = 0;
    std::uint8_t empty_passed = 0;
    // From the end of the connection on: what the source still had of the frame,
    // how much of that each side has, and whether the source ended before it had
    // the whole frame.
    std::vector<std::uint8_t> bytes{};
    std::size_t bytes_recorded = 0;
    std::size_t bytes_passed = 0;
    bool cut = false;
  };

  // One step of the frame in front, to the recorder and then to the reader.
  [[nodiscard]] Step Move(Entry& entry);
  // The next of the messages an entry of empty ones stands for: `at` is how many
  // came before it.
  static Item EmptyOf(const Entry& entry, std::uint8_t at) noexcept;
  // The end is in the queue: all three until each has nothing left to do.
  [[nodiscard]] Step RunToEnd();
  // False while the source may still have more.
  [[nodiscard]] bool TakeRest();
  [[nodiscard]] Step RecordRest();
  [[nodiscard]] Step PassRest();

  const raw_ref<Ends> ends_;
  std::deque<Entry> queue_;
  // How many entries, from the front, the recorder and the reader have. One that
  // both have is gone.
  std::size_t recorded_ = 0;
  std::size_t passed_ = 0;
  std::vector<std::uint8_t> chunk_;
  bool ending_ = false;
  bool discard_ = false;
};

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_WEBSOCKET_PUMP_H_
