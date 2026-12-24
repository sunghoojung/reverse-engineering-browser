// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#include "brave/components/reverse_engineering_browser/browser/native_console_exchange.h"

#include <chrono>
#include <span>
#include <utility>

#include "brave/components/reverse_engineering_browser/common/native_console_io.h"
#include "brave/components/reverse_engineering_browser/common/native_console_turn.h"

namespace reb {

NativeConsoleReply::NativeConsoleReply(std::uint64_t request_id) {
  header_.request_id = request_id;
}
NativeConsoleReply::~NativeConsoleReply() = default;

void NativeConsoleReply::Finish(NativeConsoleAnswer answer) {
  if (finished_)
    return;
  finished_ = true;
  if (before_answer_)
    std::move(before_answer_).Run();
  if (answer.payload.size() > kNativeConsoleRecordLimit) {
    answer = {.status = NativeConsoleStatus::kMalformed,
              .payload = "Result is larger than the 4 GiB a Console record can name"};
  }
  header_.status = answer.status;
  header_.type = answer.type;
  header_.flags = answer.flags;
  header_.item_count = answer.item_count;
  header_.payload_bytes = static_cast<std::uint32_t>(answer.payload.size());
  payload_ = std::move(answer.payload);
  ready_.Signal();
}

void NativeConsoleReply::Fail(NativeConsoleStatus status, const char* message) {
  Finish({.status = status, .payload = message});
}

void NativeConsoleReply::BeforeAnswer(base::OnceClosure closure) {
  before_answer_ = std::move(closure);
}

bool NativeConsoleReply::WriteTo(int socket) const {
  constexpr std::chrono::milliseconds stall(kNativeConsoleTransferMillis);
  return NativeConsoleWrite(socket, NativeConsoleBytes(header_), stall) &&
         NativeConsoleWrite(socket, std::as_bytes(std::span(payload_)), stall);
}

std::shared_ptr<NativeConsoleCommandTurn> NativeConsoleCommandTurn::Create() {
  auto region = base::UnsafeSharedMemoryRegion::Create(sizeof(NativeConsoleTurnWord));
  if (!region.IsValid())
    return nullptr;
  auto mapping = region.Map();
  if (!mapping.GetMemoryAs<NativeConsoleTurnWord>())
    return nullptr;
  return std::make_shared<NativeConsoleCommandTurn>(std::move(region), std::move(mapping));
}

NativeConsoleCommandTurn::NativeConsoleCommandTurn(base::UnsafeSharedMemoryRegion region,
                                                   base::WritableSharedMemoryMapping mapping)
    : region_(std::move(region)), mapping_(std::move(mapping)) {}
NativeConsoleCommandTurn::~NativeConsoleCommandTurn() = default;

base::UnsafeSharedMemoryRegion NativeConsoleCommandTurn::Share() const {
  return region_.Duplicate();
}

bool NativeConsoleCommandTurn::Begin() {
  base::AutoLock lock(lock_);
  return BeginNativeConsoleTurn(*mapping_.GetMemoryAs<NativeConsoleTurnWord>());
}

// The browser remembers for itself what it withdrew, since the page's renderer
// can write any value. The lock is for the thread that comes second: it finds
// both the word and what the browser remembers, or neither.
bool NativeConsoleCommandTurn::Withdraw() {
  base::AutoLock lock(lock_);
  if (withdrawn_)
    return false;
  withdrawn_ = WithdrawNativeConsoleTurn(*mapping_.GetMemoryAs<NativeConsoleTurnWord>());
  return withdrawn_;
}

bool NativeConsoleCommandTurn::withdrawn() const {
  base::AutoLock lock(lock_);
  return withdrawn_;
}

bool NativeConsoleCommandTurn::begun() const {
  base::AutoLock lock(lock_);
  return !withdrawn_ &&
         IsNativeConsoleTurnTaken(*mapping_.GetMemoryAs<const NativeConsoleTurnWord>());
}

NativeConsoleLastEvaluation::NativeConsoleLastEvaluation() = default;
NativeConsoleLastEvaluation::~NativeConsoleLastEvaluation() = default;

void NativeConsoleLastEvaluation::HandedOver(const std::uint64_t request_id,
                                             std::shared_ptr<NativeConsoleCommandTurn> turn) {
  // The one before it may have begun since anybody asked.
  static_cast<void>(this->request_id());
  handed_over_ = request_id;
  turn_ = std::move(turn);
}

std::uint64_t NativeConsoleLastEvaluation::request_id() {
  if (turn_ && turn_->begun()) {
    begun_ = handed_over_;
    turn_.reset();
  }
  return begun_;
}

}  // namespace reb
