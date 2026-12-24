// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_SCRIPT_COOKIE_SINK_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_SCRIPT_COOKIE_SINK_H_

#include <array>
#include <atomic>
#include <bit>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <string_view>

#include "base/component_export.h"
#include "base/no_destructor.h"
#include "base/synchronization/lock.h"
#include "brave/components/reverse_engineering_browser/common/native_network_cookies.h"

namespace reb {

// Read keys per configuration: a key is a frame, thread, API, script position
// and cookie name, so one script reading a jar of 100 cookies uses 101. The
// table is allocated only for a content-capture configuration.
inline constexpr std::size_t kNativeScriptCookieReadKeys = 4096;
// The most cookies one document.cookie read returns at the pinned Chromium:
// 180 per eTLD+1 (CookieMonster::kDomainMaxCookies) and 180 partitioned ones
// (kPerPartitionDomainMaxCookies). Names past it are counted, not recorded.
inline constexpr std::size_t kNativeScriptCookieReadNames = 360;

// The frame identity every renderer record carries, from a LocalFrameToken.
[[nodiscard]] constexpr std::uint64_t NativeFrameIdOf(const std::uint64_t token_high,
                                                      const std::uint64_t token_low) noexcept {
  return std::rotl(token_high, 17) ^ token_low;
}

// document.cookie and Cookie Store API calls ("Script cookie access" in
// protocol/native-network-v3.md). Enabled only for a content-capture session;
// Blink checks the static IsEnabled, one atomic load with no call, before it
// reaches Get or converts any string.
class COMPONENT_EXPORT(REB_NATIVE_PROBE_SINK) NativeScriptCookieSink final {
 public:
  // The innermost script frame of the calling thread, or false.
  using FrameProvider = bool (*)(NativeScriptFrame& frame) noexcept;

  static NativeScriptCookieSink& Get();

  NativeScriptCookieSink(const NativeScriptCookieSink&) = delete;
  NativeScriptCookieSink& operator=(const NativeScriptCookieSink&) = delete;

  // Transport sequence, after NativeProbeSink::SetEmitters: binds the content
  // gate to that configuration and, when it is on, allocates the read table.
  void Configure(bool capture_content, FrameProvider provider) noexcept;
  // Transport sequence, before the configuration's emitters change: records
  // each read key's remainder into it, then disables and frees the table. A
  // browser that ends a capture has closed the queue by then, so this keeps
  // nothing that WriteRemainders did not write before.
  void Flush() noexcept;
  // Any thread, while the queue of `generation` is open: records each read key's
  // remainder and keeps the table. Never waits for a thread that holds the
  // table. When that thread or a full ring leaves a remainder it is still held
  // (NativeProbeQueue::Held), and the caller tries again. `last` ends the
  // recording of cookie calls once no remainder is left, because a read after
  // that would be counted in no record. From then on a thread that reads writes
  // the remainders too, so one that reads without a pause ends as well.
  void WriteRemainders(std::uint64_t generation, bool last) noexcept;
  [[nodiscard]] static bool IsEnabled() noexcept {
    return generation_.load(std::memory_order_acquire) != 0;
  }

  void RecordDocumentCookieSet(std::string_view cookie_string, std::uint64_t frame_id) noexcept;
  // The string document.cookie returned: the read and each cookie name in it.
  void RecordDocumentCookieGet(std::string_view cookie_string, std::uint64_t frame_id) noexcept;
  // The calling frame is recorded.
  void RecordCookieStore(NativeScriptCookieApi api,
                         std::string_view name,
                         std::string_view value) noexcept;

 private:
  friend class base::NoDestructor<NativeScriptCookieSink>;
  NativeScriptCookieSink() noexcept;
  ~NativeScriptCookieSink();

  struct ReadKey final {
    std::uint64_t frame_id = 0;
    std::uint8_t thread = 0;
    NativeScriptCookieApi api = NativeScriptCookieApi::kDocumentCookieGet;
    // The document.cookie read itself rather than one cookie name it returned.
    bool read_record = false;
    NativeScriptFrame frame;
    std::uint32_t name_length = 0;
    std::array<std::uint8_t, kNativeScriptCookieNamePrefixBytes> name_prefix{};
    friend bool operator==(const ReadKey&, const ReadKey&) = default;
  };
  struct ReadEntry final {
    ReadKey key;
    std::uint32_t string_length = 0;
    std::uint32_t reads = 0;
    std::uint32_t unreported = 0;
    // The thread of the latest read, which a remainder names: another thread
    // can write it.
    std::uint32_t thread_id = 0;
    // The document.cookie read that last counted this key, so a name the
    // jar returns twice (other path or domain) counts once per read.
    std::uint64_t last_read = 0;
  };
  // Open addressing at most half full: a lookup is a hash and a few probes.
  static constexpr std::size_t kReadSlots = 2 * kNativeScriptCookieReadKeys;
  struct ReadTable final {
    std::array<ReadEntry, kNativeScriptCookieReadKeys> entries{};
    // Entry index + 1, or 0 for an empty slot.
    std::array<std::uint16_t, kReadSlots> slots{};
    std::size_t used = 0;
    std::uint64_t reads = 0;
  };
  static_assert(kNativeScriptCookieReadKeys <= 0xffffU);

  [[nodiscard]] NativeScriptCookieSummary Summary(NativeScriptCookieApi api,
                                                  std::string_view name) const noexcept;
  void Record(NativeScriptCookieSummary summary,
              std::uint64_t frame_id,
              std::string_view value) noexcept;
  void RecordRead(NativeScriptCookieSummary summary, std::uint64_t frame_id) noexcept;
  // The entry of `key`, inserted when new; null when the table is full.
  // Called with reads_lock_ held.
  [[nodiscard]] ReadEntry* FindOrInsert(const ReadKey& key) noexcept;
  // Counts one read of `entry`; true when its count is due as a record.
  [[nodiscard]] bool CountRead(ReadEntry& entry,
                               std::uint32_t string_length,
                               std::uint32_t thread_id) noexcept;
  // The reads of `entry` that no record counts, which one now does.
  std::uint32_t TakeUnreported(ReadEntry& entry) noexcept;
  // Keeps the queue's word of what is held: runs after the reads that no record
  // counts changed.
  void SayReadsHeld() const noexcept;
  // The next three with reads_lock_ held. Writes remainders from entry `next` on,
  // which it moves; false when the ring is full.
  bool WriteSomeRemainders(std::uint64_t generation, std::size_t& next) noexcept;
  // False when a read is still in no record.
  bool EndRecording(std::uint64_t generation) noexcept;
  // Runs last in each recorded read.
  void EndRead(std::uint64_t generation) noexcept;
  bool EmitRemainder(const ReadEntry& entry, std::uint64_t generation) noexcept;
  // The frame a record names: a worker's context ID on a worker, else
  // `frame_id` when Blink passed one, else the calling document's.
  [[nodiscard]] static std::uint64_t CallingFrameId(std::uint64_t frame_id) noexcept;
  bool Emit(const NativeScriptCookieSummary& summary,
            std::uint64_t frame_id,
            std::uint64_t generation,
            std::uint32_t thread_id,
            std::uint64_t sequence = 0) noexcept;

  // The NativeProbeSink generation the gate belongs to, or 0 when disabled.
  // A static member, so IsEnabled needs neither Get nor a guard load.
  static std::atomic<std::uint64_t> generation_;
  std::atomic<FrameProvider> provider_{nullptr};
  // Read aggregation of the current configuration, null unless content
  // capture configured it. Blink calls arrive from the main thread and
  // service workers.
  base::Lock reads_lock_;
  std::unique_ptr<ReadTable> reads_;
  // The sum of every entry's `unreported`, changed under the lock and read
  // without it.
  std::atomic<std::uint64_t> unreported_reads_{0};
  // The configuration that ends once no remainder is left.
  std::atomic<std::uint64_t> last_look_generation_{0};
};

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_RENDERER_NATIVE_SCRIPT_COOKIE_SINK_H_
