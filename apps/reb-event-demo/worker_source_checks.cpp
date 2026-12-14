#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <iostream>
#include <memory>
#include <span>
#include <string>
#include <string_view>
#include <thread>

#include "components/reverse_engineering_browser/common/native_worker_source.h"
#include "native_checks.hpp"

namespace event_demo {

bool CheckNativeWorkerSources() {
  using Status = reb::NativeWorkerCaptureStatus;
  using Kind = reb::NativeWorkerKind;
  using Source = reb::NativeWorkerSourceKind;
  reb::NativeWorkerSourceQueue queue;
  const reb::NativeWorkerToken worker{0x1234, 0x5678};
  const reb::NativeWorkerToken parent{0x1122, 0x3344};
  reb::NativeWorkerCaptureTicket ticket;
  reb::NativeWorkerSourcePolicy policy{17, 1, 100, {11, 12}, {13, 14}, worker, false};
  const auto latin = [](const std::string_view value) {
    return reb::NativeWorkerText{
        std::span(reinterpret_cast<const std::uint8_t*>(value.data()), value.size()), {}};
  };
  const auto capture = [&](const reb::NativeWorkerText source,
                           const std::string_view url =
                               "https://user:secret@fixture.invalid/a.js?q=secret#secret") {
    return queue.Capture(ticket, parent, Source::kClassic, source, latin(url), 2);
  };
  const auto output = std::make_unique<std::uint8_t[]>(reb::kNativeWorkerSourceMaxBytes);
  const std::span<std::uint8_t> output_span(output.get(), reb::kNativeWorkerSourceMaxBytes);
  std::array<char, reb::kNativeWorkerSourceMaxUrlBytes> url{};
  reb::NativeWorkerSourceHeader header;
  if (queue.IsEnabled() || queue.Begin(Kind::kDedicated, worker, 1, ticket) != Status::kDisabled ||
      capture(latin("disabled")) != Status::kDisabled || queue.Stats().attempted != 0 ||
      queue.Configure(policy, 1) != Status::kInvalid || queue.IsEnabled()) {
    return false;
  }
  policy.sensitive_source_approved = true;
  if (queue.Configure(policy, 1) != Status::kAccepted ||
      queue.Begin(Kind::kShared, worker, 1, ticket) != Status::kUnsupportedWorker ||
      queue.Begin(Kind::kService, worker, 1, ticket) != Status::kUnsupportedWorker ||
      queue.Begin(Kind::kDedicated, {worker.high + 1, worker.low}, 1, ticket) !=
          Status::kWrongWorker ||
      queue.Begin(Kind::kDedicated, worker, 100, ticket) != Status::kExpired ||
      queue.Begin(Kind::kDedicated, worker, 1, ticket) != Status::kAccepted ||
      capture(latin("a\xe9")) != Status::kAccepted ||
      queue.Take(header, {}, url, 3) != Status::kOutputTooSmall ||
      queue.Take(header, output_span, url, 3) != Status::kAccepted || header.worker != worker ||
      header.parent_context != parent || header.browser_context != policy.browser_context ||
      header.renderer_instance != policy.renderer_instance || header.session_id != 17 ||
      header.generation != 1 || header.sequence != 1 || header.sensitive != 1 ||
      header.source_size != 3 || header.source_code_units != 2 ||
      std::string_view(reinterpret_cast<const char*>(output.get()), header.source_size) !=
          "a\xc3\xa9" ||
      std::string_view(url.data(), header.url_size) != "https://fixture.invalid/a.js" ||
      header.url_status != reb::NativeWorkerUrlStatus::kSanitized) {
    return false;
  }
  const std::u16string utf16 = u"\u00e9\U0001f642";
  if (capture({{}, utf16}, "blob:https://fixture.invalid/private-id") != Status::kAccepted ||
      queue.Take(header, output_span, url, 3) != Status::kAccepted || header.source_size != 6 ||
      header.source_code_units != 3 || header.url_size != 0 ||
      header.url_status != reb::NativeWorkerUrlStatus::kOpaqueOmitted ||
      std::string_view(reinterpret_cast<const char*>(output.get()), header.source_size) !=
          "\xc3\xa9\xf0\x9f\x99\x82") {
    return false;
  }
  const std::array<char16_t, 1> malformed{0xd800};
  const std::string too_large(reb::kNativeWorkerSourceMaxBytes + 1, 'x');
  if (capture({{}, malformed}) != Status::kInvalid ||
      capture(latin(too_large)) != Status::kTooLarge ||
      capture({{}, {}, true}) != Status::kSourceUnavailable || capture({}) != Status::kAccepted ||
      queue.Take(header, output_span, url, 3) != Status::kAccepted || header.source_size != 0 ||
      header.dropped_before != 3 || header.sequence != 6) {
    return false;
  }
  for (std::size_t index = 0; index < reb::kNativeWorkerSourceCapacity; ++index) {
    if (capture(latin("queued")) != Status::kAccepted) {
      return false;
    }
  }
  if (capture(latin("dropped")) != Status::kFull || queue.Stats().pending_gap != 1 ||
      queue.Take(header, output_span, url, 3) != Status::kAccepted ||
      capture(latin("after gap")) != Status::kAccepted) {
    return false;
  }
  for (std::size_t index = 0; index < reb::kNativeWorkerSourceCapacity; ++index) {
    if (queue.Take(header, output_span, url, 3) != Status::kAccepted) {
      return false;
    }
  }
  if (header.dropped_before != 1 || queue.Stats().dropped != 4 ||
      queue.Take(header, output_span, url, 3) != Status::kEmpty) {
    return false;
  }
  const auto stale_ticket = ticket;
  policy.generation = 2;
  policy.session_id = 18;
  if (capture(latin("retire on reconfigure")) != Status::kAccepted ||
      queue.Configure(policy, 1) != Status::kAccepted || queue.Stats().retired != 1 ||
      queue.Capture(stale_ticket, parent, Source::kClassic, latin("stale"), {}, 2) !=
          Status::kStaleGeneration ||
      queue.Stats().stale != 1 ||
      queue.Begin(Kind::kDedicated, worker, 1, ticket) != Status::kAccepted ||
      capture(latin("must disappear on teardown")) != Status::kAccepted) {
    return false;
  }
  queue.RetireWorker({worker.high + 1, worker.low});
  if (!queue.IsEnabled()) {
    return false;
  }
  queue.RetireWorker(worker);
  if (queue.IsEnabled() || queue.Take(header, output_span, url, 3) != Status::kDisabled ||
      queue.Stats().retired != 2 || queue.Configure(policy, 1) != Status::kInvalid) {
    return false;
  }
  policy.generation = 3;
  if (queue.Configure(policy, 1) != Status::kAccepted ||
      queue.Begin(Kind::kDedicated, worker, 1, ticket) != Status::kAccepted ||
      capture(latin(std::string_view(too_large).substr(0, reb::kNativeWorkerSourceMaxBytes))) !=
          Status::kAccepted ||
      queue.Take(header, output_span, url, 100) != Status::kExpired || queue.Stats().queued != 0 ||
      queue.Stats().retired != 3) {
    return false;
  }
  queue.Disable();
  std::cout << "Native worker source foundation: disabled=passed exact_worker=passed "
               "shared_service=unsupported utf8=passed redaction=passed limits=passed "
               "gaps=passed stale=passed teardown=passed expiration=passed\n";
  return true;
}

bool CheckNativeWorkerSourceUrls() {
  using Status = reb::NativeWorkerCaptureStatus;
  using UrlStatus = reb::NativeWorkerUrlStatus;
  struct UrlCase final {
    std::string_view input;
    std::string_view expected;
    UrlStatus status;
  };
  const std::string max_label(63, 'a');
  const std::string max_label_url = "https://" + max_label + ".invalid/a.js";
  const std::string over_label_url = "https://a" + max_label + ".invalid/a.js";
  const std::string max_host =
      max_label + "." + max_label + "." + max_label + "." + std::string(61, 'b');
  const std::string max_host_url = "https://" + max_host + "./a.js";
  const std::string over_host_url = "https://" + max_host + "b/a.js";
  const std::array cases{
      UrlCase{max_label_url, max_label_url, UrlStatus::kSanitized},
      UrlCase{over_label_url, "", UrlStatus::kUnsupportedAuthorityOmitted},
      UrlCase{max_host_url, max_host_url, UrlStatus::kSanitized},
      UrlCase{over_host_url, "", UrlStatus::kUnsupportedAuthorityOmitted},
      UrlCase{"https://fixture.invalid/private.js", "https://fixture.invalid/private.js",
              UrlStatus::kSanitized},
      UrlCase{"https://fixture.invalid", "https://fixture.invalid", UrlStatus::kSanitized},
      UrlCase{"http://localhost:0/worker.js", "http://localhost:0/worker.js",
              UrlStatus::kSanitized},
      UrlCase{"http://127.0.0.1:65535/a.js?q=secret#secret", "http://127.0.0.1:65535/a.js",
              UrlStatus::kSanitized},
      UrlCase{"https://fixture.invalid:00065535/a.js", "https://fixture.invalid:00065535/a.js",
              UrlStatus::kSanitized},
      UrlCase{"https://user:secret@fixture.invalid:443/a.js?q=secret#secret",
              "https://fixture.invalid:443/a.js", UrlStatus::kSanitized},
      UrlCase{"https://UPPER.fixture.invalid./a.js", "https://UPPER.fixture.invalid./a.js",
              UrlStatus::kSanitized},
      // Redaction is deliberately not a full numeric-address/URL validator.
      UrlCase{"https://999.999.999.999/a.js", "https://999.999.999.999/a.js",
              UrlStatus::kSanitized},
      UrlCase{"https://:443/private.js", "", UrlStatus::kInvalidOmitted},
      UrlCase{"https://[::1/private.js", "", UrlStatus::kInvalidOmitted},
      UrlCase{"https://fixture.invalid:65536/private.js", "", UrlStatus::kInvalidOmitted},
      UrlCase{"https://fixture.invalid:999999999999999999999/a.js", "", UrlStatus::kInvalidOmitted},
      UrlCase{"https://fixture.invalid:-1/a.js", "", UrlStatus::kInvalidOmitted},
      UrlCase{"https://fixture.invalid:+1/a.js", "", UrlStatus::kInvalidOmitted},
      UrlCase{"https://fixture.invalid:port/a.js", "", UrlStatus::kInvalidOmitted},
      UrlCase{"https://fixture.invalid:/a.js", "", UrlStatus::kInvalidOmitted},
      UrlCase{"https:///a.js", "", UrlStatus::kInvalidOmitted},
      UrlCase{"https://user:secret@/a.js", "", UrlStatus::kInvalidOmitted},
      UrlCase{"https://[]/a.js", "", UrlStatus::kInvalidOmitted},
      UrlCase{"https://[[::1]]/a.js", "", UrlStatus::kInvalidOmitted},
      UrlCase{"https://fixture.invalid]/a.js", "", UrlStatus::kInvalidOmitted},
      UrlCase{"https://[::1]extra/a.js", "", UrlStatus::kInvalidOmitted},
      UrlCase{"https://::1/a.js", "", UrlStatus::kInvalidOmitted},
      UrlCase{"https://[::1]:65536/a.js", "", UrlStatus::kInvalidOmitted},
      UrlCase{"https://fixture.invalid\\private/a.js", "", UrlStatus::kInvalidOmitted},
      UrlCase{"https://fixture.invalid/\na.js", "", UrlStatus::kInvalidOmitted},
      UrlCase{"https://[::1]:443/a.js", "", UrlStatus::kUnsupportedAuthorityOmitted},
      UrlCase{"https://[not-an-ip]/a.js", "", UrlStatus::kUnsupportedAuthorityOmitted},
      UrlCase{"https://user:secret@[::1]/a.js?q=secret#secret", "",
              UrlStatus::kUnsupportedAuthorityOmitted},
      UrlCase{"https://name_with_underscore/a.js", "", UrlStatus::kUnsupportedAuthorityOmitted},
      UrlCase{"https://-fixture.invalid/a.js", "", UrlStatus::kUnsupportedAuthorityOmitted},
      UrlCase{"https://fixture-.invalid/a.js", "", UrlStatus::kUnsupportedAuthorityOmitted},
      UrlCase{"https://fixture..invalid/a.js", "", UrlStatus::kUnsupportedAuthorityOmitted},
      UrlCase{"https://fixture.invalid../a.js", "", UrlStatus::kUnsupportedAuthorityOmitted},
      UrlCase{"https://%66ixture.invalid/a.js", "", UrlStatus::kUnsupportedAuthorityOmitted},
      UrlCase{"https://m\xfcnich.invalid/a.js", "", UrlStatus::kUnsupportedAuthorityOmitted},
      UrlCase{"data:text/javascript,secret", "", UrlStatus::kOpaqueOmitted},
      UrlCase{"blob:https://fixture.invalid/private-id", "", UrlStatus::kOpaqueOmitted},
      UrlCase{"", "", UrlStatus::kAbsent},
  };
  reb::NativeWorkerSourceQueue queue;
  const reb::NativeWorkerToken worker{101, 102};
  const reb::NativeWorkerSourcePolicy policy{103, 1, 100, {104, 105}, {106, 107}, worker, true};
  reb::NativeWorkerCaptureTicket ticket;
  if (queue.Configure(policy, 1) != Status::kAccepted ||
      queue.Begin(reb::NativeWorkerKind::kDedicated, worker, 1, ticket) != Status::kAccepted) {
    return false;
  }
  constexpr std::array<std::uint8_t, 1> kSource{'x'};
  std::array<std::uint8_t, 1> output{};
  std::array<char, reb::kNativeWorkerSourceMaxUrlBytes> url{};
  for (const auto& test : cases) {
    const reb::NativeWorkerText input{
        std::span(reinterpret_cast<const std::uint8_t*>(test.input.data()), test.input.size()), {}};
    reb::NativeWorkerSourceHeader header;
    if (queue.Capture(ticket, {}, reb::NativeWorkerSourceKind::kClassic, {kSource, {}}, input, 2) !=
            Status::kAccepted ||
        queue.Take(header, output, url, 3) != Status::kAccepted ||
        header.url_status != test.status ||
        std::string_view(url.data(), header.url_size) != test.expected ||
        header.source_size != kSource.size() || output != kSource || header.sensitive != 1) {
      return false;
    }
  }
  if (queue.Stats().dropped != 0) {
    return false;
  }
  std::cout << "Native worker URL metadata: vectors=" << cases.size()
            << " authority_subset=passed redaction=passed omissions=passed "
               "full_url_validation=not_claimed\n";
  return true;
}

bool CheckNativeWorkerSourceConcurrency() {
  using Status = reb::NativeWorkerCaptureStatus;
  reb::NativeWorkerSourceQueue queue;
  const reb::NativeWorkerToken worker{71, 72};
  const reb::NativeWorkerSourcePolicy policy{81, 1, 100, {91, 92}, {93, 94}, worker, true};
  reb::NativeWorkerCaptureTicket ticket;
  if (queue.Configure(policy, 1) != Status::kAccepted ||
      queue.Begin(reb::NativeWorkerKind::kDedicated, worker, 1, ticket) != Status::kAccepted) {
    return false;
  }
  constexpr std::uint64_t kAttempts = 20'000;
  std::atomic<bool> done{false};
  std::atomic<bool> valid{true};
  std::thread producer([&] {
    constexpr std::array<std::uint8_t, 3> kText{'a', 'b', 'c'};
    for (std::uint64_t index = 0; index < kAttempts; ++index) {
      const auto status =
          queue.Capture(ticket, {}, reb::NativeWorkerSourceKind::kModule, {kText, {}}, {}, 2);
      if (status != Status::kAccepted && status != Status::kFull && status != Status::kBusy) {
        valid.store(false);
      }
    }
    done.store(true, std::memory_order_release);
  });
  std::uint64_t taken = 0;
  std::uint64_t last = 0;
  std::array<std::uint8_t, 3> source{};
  while (!done.load(std::memory_order_acquire) || queue.Stats().queued != 0) {
    reb::NativeWorkerSourceHeader header;
    const auto status = queue.Take(header, source, {}, 3);
    if (status == Status::kAccepted) {
      ++taken;
      if (header.sequence <= last || source != std::array<std::uint8_t, 3>{'a', 'b', 'c'}) {
        valid.store(false);
      }
      last = header.sequence;
    } else if (status != Status::kBusy && status != Status::kEmpty) {
      valid.store(false);
    }
  }
  producer.join();
  const auto stats = queue.Stats();
  std::cout << "Native worker source concurrency: attempts=" << kAttempts << " taken=" << taken
            << " dropped=" << stats.dropped << " contended=" << stats.contended << '\n';
  return valid.load() && stats.attempted + stats.contended == kAttempts &&
         taken + stats.dropped == stats.attempted && stats.queued == 0;
}

}  // namespace event_demo
