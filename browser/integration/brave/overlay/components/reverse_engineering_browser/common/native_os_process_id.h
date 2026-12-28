// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

#ifndef BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_OS_PROCESS_ID_H_
#define BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_OS_PROCESS_ID_H_

#include <cstdint>

#include "base/process/process_handle.h"

namespace reb {

// The process ID a renderer stamps on its records: the one the browser knows
// it by and checks each record against. A sandboxed Linux renderer runs in its
// own PID namespace, where getpid() answers 1 or another small number; the
// zygote gives base the outer ID at fork. Elsewhere the two are the same.
inline std::uint32_t NativeOsProcessId() noexcept {
  return static_cast<std::uint32_t>(base::GetUniqueIdForProcess().GetUnsafeValue());
}

}  // namespace reb

#endif  // BRAVE_COMPONENTS_REVERSE_ENGINEERING_BROWSER_COMMON_NATIVE_OS_PROCESS_ID_H_
