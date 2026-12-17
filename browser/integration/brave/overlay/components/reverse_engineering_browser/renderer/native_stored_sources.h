// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_STORED_SOURCES_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_STORED_SOURCES_H_

#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>

namespace reb {

// Which script and module texts the browser has said it stored.
//
// A compiled-script record may say `duplicate` only for a text the evidence
// store holds. Sending a text is not enough: the browser or the receiver can
// still refuse it, and a refusal reaches the renderer only as an answer to the
// text. So a text goes in `Sent` under the sequence number of the record that
// carries it, the browser's answer arrives as `Stored` or `Forget`, and only a
// stored text makes later records `duplicate`. Until the answer, a repeat of
// the text is sent again.
//
// The compile thread that sends and the sequence that gets the answer are
// different threads, so both tables are lock-free. Each slot is a sequence
// lock: a writer takes it by moving its version to odd, a reader accepts what
// it read only if the version was even and did not move. A reader that loses
// the race, or a writer that finds its slot busy, does nothing, which costs a
// repeated text and never a false `duplicate`: the one thing that is never
// done is to accept a digest from a slot without comparing all 32 bytes.
//
// Both tables are direct-mapped, and a collision evicts the older entry.
// Entries carry the configuration generation, so a new capture sees none of an
// old one's.
class NativeStoredSources final {
 public:
  using Digest = std::array<std::uint8_t, 32>;

  // The text with this digest was sent as the artifact of the record with this
  // sequence number. Call before sending: the answer can arrive first.
  void Sent(std::uint64_t generation, std::uint64_t sequence, const Digest& digest) noexcept {
    Slot& slot = pending_[sequence % pending_.size()];
    Write(slot, [&](Slot& s) {
      s.generation.store(generation + 1, std::memory_order_relaxed);
      s.key.store(sequence, std::memory_order_relaxed);
      Put(s, digest);
    });
  }

  // The text was not sent after all, or the browser refused or lost it.
  void Forget(std::uint64_t generation, std::uint64_t sequence) noexcept {
    Slot& slot = pending_[sequence % pending_.size()];
    Digest unused{};
    Take(slot, generation, sequence, unused);
  }

  // The browser stored the text sent with this sequence number.
  void Stored(std::uint64_t generation, std::uint64_t sequence) noexcept {
    Slot& slot = pending_[sequence % pending_.size()];
    Digest digest{};
    if (!Take(slot, generation, sequence, digest)) {
      return;
    }
    Slot& home = stored_[Word(digest, 0) % stored_.size()];
    Write(home, [&](Slot& s) {
      s.generation.store(generation + 1, std::memory_order_relaxed);
      s.key.store(1, std::memory_order_relaxed);
      Put(s, digest);
    });
  }

  // True only for a digest the browser said it stored in this configuration.
  [[nodiscard]] bool IsStored(std::uint64_t generation, const Digest& digest) const noexcept {
    const Slot& slot = stored_[Word(digest, 0) % stored_.size()];
    bool match = false;
    const bool consistent = Snapshot(slot, [&](const Slot& s) {
      match = s.generation.load(std::memory_order_relaxed) == generation + 1 &&
              s.key.load(std::memory_order_relaxed) == 1;
      for (std::size_t i = 0; match && i < 4; ++i) {
        match = s.digest[i].load(std::memory_order_relaxed) == Word(digest, i);
      }
    });
    return consistent && match;
  }

 private:
  struct Slot final {
    std::atomic<std::uint32_t> version{0};
    std::atomic<std::uint64_t> generation{0};
    std::atomic<std::uint64_t> key{0};
    std::array<std::atomic<std::uint64_t>, 4> digest{};
  };

  static std::uint64_t Word(const Digest& digest, std::size_t index) noexcept {
    std::uint64_t word = 0;
    for (std::size_t i = 0; i < 8; ++i) {
      word |= static_cast<std::uint64_t>(digest[index * 8 + i]) << (8 * i);
    }
    return word;
  }
  static void Put(Slot& slot, const Digest& digest) noexcept {
    for (std::size_t i = 0; i < 4; ++i) {
      slot.digest[i].store(Word(digest, i), std::memory_order_relaxed);
    }
  }

  // Takes the slot when no other writer has it, runs `fill`, and frees it.
  template <typename Fill>
  static bool Write(Slot& slot, Fill fill) noexcept {
    std::uint32_t version = slot.version.load(std::memory_order_relaxed);
    if ((version & 1U) != 0 ||
        !slot.version.compare_exchange_strong(version, version + 1, std::memory_order_relaxed)) {
      return false;
    }
    // The odd version is visible before any field changes.
    std::atomic_thread_fence(std::memory_order_release);
    fill(slot);
    slot.version.store(version + 2, std::memory_order_release);
    return true;
  }

  // Runs `read` and reports whether no writer touched the slot meanwhile.
  template <typename Read>
  static bool Snapshot(const Slot& slot, Read read) noexcept {
    const std::uint32_t before = slot.version.load(std::memory_order_acquire);
    if ((before & 1U) != 0) {
      return false;
    }
    read(slot);
    std::atomic_thread_fence(std::memory_order_acquire);
    return slot.version.load(std::memory_order_relaxed) == before;
  }

  // Empties the slot when it holds this sequence number, and returns the digest.
  static bool Take(Slot& slot,
                   std::uint64_t generation,
                   std::uint64_t sequence,
                   Digest& digest) noexcept {
    std::array<std::uint64_t, 4> words{};
    bool match = false;
    if (!Snapshot(slot,
                  [&](const Slot& s) {
                    match = s.generation.load(std::memory_order_relaxed) == generation + 1 &&
                            s.key.load(std::memory_order_relaxed) == sequence;
                    for (std::size_t i = 0; i < 4; ++i) {
                      words[i] = s.digest[i].load(std::memory_order_relaxed);
                    }
                  }) ||
        !match) {
      return false;
    }
    // Emptied only if it still holds this entry: a writer that came between
    // the read and now has put another entry there, and keeps it.
    bool emptied = false;
    Write(slot, [&](Slot& s) {
      if (s.generation.load(std::memory_order_relaxed) == generation + 1 &&
          s.key.load(std::memory_order_relaxed) == sequence) {
        s.generation.store(0, std::memory_order_relaxed);
        s.key.store(0, std::memory_order_relaxed);
        emptied = true;
      }
    });
    if (!emptied) {
      return false;
    }
    for (std::size_t i = 0; i < 4; ++i) {
      for (std::size_t b = 0; b < 8; ++b) {
        digest[i * 8 + b] = static_cast<std::uint8_t>(words[i] >> (8 * b));
      }
    }
    return true;
  }

  // Texts sent and not yet answered, by the sequence number of their record.
  std::array<Slot, 256> pending_{};
  // Texts the browser confirmed, by the first word of their digest.
  std::array<Slot, 1024> stored_{};
};

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_STORED_SOURCES_H_
