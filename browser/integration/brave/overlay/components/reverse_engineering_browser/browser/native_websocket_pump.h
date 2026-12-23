// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_WEBSOCKET_PUMP_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_WEBSOCKET_PUMP_H_

#include <cstddef>
#include <cstdint>
#include <deque>
#include <optional>
#include <span>
#include <string>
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
//
// The reader gets all of it before the end, as it does without a recorder, with
// two exceptions, in which Chromium throws it away and tells the reader at once:
// one that asked to close, and a connection whose loss a write found. The sign
// of the second is a frame the source ends inside. A read that finds the loss
// has handed over every byte before.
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

  explicit NativeWebSocketPump(Ends& ends);
  NativeWebSocketPump(const NativeWebSocketPump&) = delete;
  NativeWebSocketPump& operator=(const NativeWebSocketPump&) = delete;
  ~NativeWebSocketPump();

  void Push(Item item);
  [[nodiscard]] Step Run();
  // From here on bytes are recorded and passed to nobody.
  void Discard() noexcept { discard_ = true; }
  // The reader asked to close: the end no longer waits until it has read what
  // came before.
  void EndAtOnce() noexcept { at_once_ = true; }
  // After the end, with a recorder that refuses nothing: records everything that
  // is still here in one turn, and waits for no byte that is still on its way.
  void HandOver();
  // Before the end: forgets what waits.
  void Clear();
  // The end of the connection was pushed.
  [[nodiscard]] bool ending() const noexcept { return rest_.has_value(); }
  // The recorder has everything that was pushed.
  [[nodiscard]] bool recorded() const noexcept {
    return queue_.size() == (rest_ ? rest_->recorded.entry : 0);
  }
  // And so has the reader, as far as it gets it.
  [[nodiscard]] bool idle() const noexcept {
    return recorded() && queue_.size() == (rest_ ? rest_->passed.entry : 0);
  }
  // The entries that wait, for tests/.
  [[nodiscard]] std::size_t waiting() const noexcept { return queue_.size(); }

 private:
  // One for each frame, so for each byte that waits at worst: small.
  struct Entry final {
    // A frame's bytes, or how many messages a run has, or the event's place in
    // `events_`.
    std::uint64_t size = 0;
    Kind kind = Kind::kData;
    std::uint8_t type = 0;
    bool last = true;
    // Whole messages of `type` without a byte. They take no room in the pipe of
    // bytes, so that pipe does not bound how many wait here, and holding the
    // Mojo receiver back would not either: its messages would wait in this
    // process all the same.
    bool run = false;
  };
  static_assert(sizeof(Entry) == 16);

  // How far the recorder or the reader is.
  struct Place final {
    std::size_t entry = 0;
    // What of the entry it has: bytes of a frame, messages of a run.
    std::uint64_t done = 0;
    // The frame, or the next message of the run, was announced.
    bool announced = false;
    // Its next byte in Rest::bytes.
    std::size_t at = 0;
  };

  // From the end of the connection on.
  struct Rest final {
    // All the source still had.
    std::vector<std::uint8_t> bytes;
    // How far TakeRest() is.
    std::size_t entry = 0;
    std::uint64_t taken = 0;
    // The source ended inside the frame TakeRest() was at.
    bool cut = false;
    Place recorded;
    Place passed;
  };

  static Item FrameOf(const Entry& entry);
  // One step of the frame or run in front, to the recorder and then to the
  // reader.
  [[nodiscard]] Step Move(const Entry& entry);
  // The end is in the queue: all three until each has nothing left to do.
  [[nodiscard]] Step RunToEnd();
  // False while the source may still have more.
  [[nodiscard]] bool TakeRest();
  // `all`: see HandOver().
  [[nodiscard]] Step RecordRest(bool all);
  [[nodiscard]] Step PassRest();
  // The bytes of the entry at `place` that are here and that it does not have.
  [[nodiscard]] std::span<const std::uint8_t> Held(const Place& place) const;

  const raw_ref<Ends> ends_;
  std::deque<Entry> queue_;
  // At most a close of each side, the drop and the end of the pipe.
  std::vector<Item> events_;
  // Before the end: of the entry in front. Both sides are at the same place.
  Place front_;
  std::optional<Rest> rest_;
  std::vector<std::uint8_t> chunk_;
  bool discard_ = false;
  bool at_once_ = false;
};

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_BROWSER_NATIVE_WEBSOCKET_PUMP_H_
