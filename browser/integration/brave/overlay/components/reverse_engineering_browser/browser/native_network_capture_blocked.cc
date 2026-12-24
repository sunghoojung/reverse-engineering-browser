// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

// Bodies that Chromium's Opaque Response Blocking kept from a page
// (protocol/native-network-v3.md "Bodies the browser blocked"). The network
// service gives the page an empty body and strips the head, so the server's own
// answer is known only from the raw response on the DevTools pipe.

#include <optional>

#include "brave/components/reverse_engineering_browser/browser/native_network_capture_sink.h"
#include "brave/components/reverse_engineering_browser/browser/native_response_body_capture.h"
#include "brave/components/reverse_engineering_browser/common/native_network_response_body.h"
#include "services/network/public/cpp/url_loader_completion_status.h"

namespace reb {

void NativeNetworkCaptureSink::NoteRawResponse(
    TrackedHeaders& entry,
    const std::vector<network::mojom::HttpRawHeaderPairPtr>& headers) {
  RawAnswer answer;
  answer.hop = entry.raw_hop->hop;
  for (const auto& header : headers) {
    if (header && !answer.length) {
      answer.length = NativeAnnouncedBodyLength(header->key, header->value);
    }
  }
  entry.raw_answer = answer;
  if (entry.blocked_frame_id && answer.hop == entry.open.hop) {
    NativeResponseBodyCapture::Get().OnBlocked(entry.open.parent.request_id,
                                               *entry.blocked_frame_id, answer.length, false);
    entry.blocked_frame_id.reset();
  }
}

void NativeNetworkCaptureSink::NoteBlockedBody(const std::uint64_t request_id,
                                               const std::uint64_t frame_id,
                                               const network::URLLoaderCompletionStatus& status) {
  if (status.error_code != 0) {
    return;
  }
  // Chromium reports a block only for a successful status. For any other the
  // stripped head says it: no server's answer comes without one header line
  // and without a byte from the network.
  bool blocked = status.should_report_orb_blocking;
  bool due = false;
  std::optional<std::uint64_t> announced;
  {
    base::AutoLock lock(header_lock_);
    if (const auto found = tracked_headers_.find(request_id); found != tracked_headers_.end()) {
      TrackedHeaders& entry = found->second;
      blocked = blocked || (entry.stripped_head && status.encoded_data_length.InBytes() == 0);
      if (blocked && entry.no_body) {
        announced = 0;
      } else if (blocked && entry.raw_answer && entry.raw_answer->hop == entry.open.hop) {
        announced = entry.raw_answer->length;
      } else if (blocked && (entry.raw_response_due || !entry.awaiting.empty())) {
        due = true;
        entry.blocked_frame_id = frame_id;
      }
    }
  }
  if (blocked) {
    NativeResponseBodyCapture::Get().OnBlocked(request_id, frame_id, announced, due);
  }
}

}  // namespace reb
